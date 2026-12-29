//! A Spout sender: a D3D11 shared texture announced through Spout's
//! shared-memory registry.
//!
//! The protocol follows the Spout2 SDK source (commit 2bd42d2):
//! `SpoutSharedMemory.cpp` (mapping plus `<map>_mutex`, 67 ms waits),
//! `SpoutSenderNames.cpp` (`SpoutSenderNames`, `ActiveSenderName`, per-sender
//! info), `SpoutFrameCount.cpp` (`<name>_SpoutAccessMutex`,
//! `<name>_Count_Semaphore`), `SpoutDirectX.cpp` (texture description) and
//! `SpoutDX.cpp` (order of an update).
//!
//! Spout2 is Copyright (c) 2014-2026 Lynn Jarvis and contributors, BSD
//! 2-Clause. No SDK code is compiled or linked here.

use crate::spout_registry as reg;
use crate::{pixels, Backend, Error, Protocol, Result, Support};
use grit_types::Image;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIResource;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Registry::{RegGetValueA, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Threading::*;

const WAIT_MS: u32 = 67;

fn fail(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Backend(format!("{what}: {e}"))
}

fn cstr(bytes: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = bytes.iter().copied().take_while(|&b| b != 0).collect();
    v.push(0);
    v
}

/// An owned kernel handle.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn mutex(name: &[u8]) -> Result<Handle> {
    let name = cstr(name);
    // SAFETY: `name` is NUL-terminated and outlives the call.
    unsafe { CreateMutexA(None, false, PCSTR(name.as_ptr())) }.map(Handle).map_err(|e| fail("CreateMutex", e))
}

/// Holds a mutex for its lifetime.
struct Held<'a>(&'a Handle);

impl<'a> Held<'a> {
    fn lock(m: &'a Handle) -> Option<Held<'a>> {
        // SAFETY: the handle is a live mutex. An abandoned mutex is still ours.
        let r = unsafe { WaitForSingleObject(m.0, WAIT_MS) };
        (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then(|| Held(m))
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        // SAFETY: this thread acquired the mutex in `lock`.
        unsafe {
            let _ = ReleaseMutex(self.0 .0);
        }
    }
}

/// A named mapping with its companion `_mutex`, as `SpoutSharedMemory` makes.
struct Shm {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
    mutex: Handle,
    _map: Handle,
    existed: bool,
}

impl Shm {
    fn create(name: &[u8], size: usize) -> Result<Shm> {
        let cname = cstr(name);
        // SAFETY: pagefile-backed mapping with a NUL-terminated name.
        let (map, existed) = unsafe {
            let map =
                CreateFileMappingA(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size as u32, PCSTR(cname.as_ptr()))
                    .map_err(|e| fail("CreateFileMapping", e))?;
            (Handle(map), GetLastError() == ERROR_ALREADY_EXISTS)
        };
        let mutex = mutex(&[name, b"_mutex"].concat())?;
        // SAFETY: mapping the whole of a mapping we hold.
        let view = unsafe { MapViewOfFile(map.0, FILE_MAP_ALL_ACCESS, 0, 0, 0) };
        if view.Value.is_null() {
            return Err(fail("MapViewOfFile", windows::core::Error::from_thread()));
        }
        // An existing mapping keeps its creator's size, so ask how big it is.
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: `view` is mapped; `region` is a correctly sized out-parameter.
        let got = unsafe { VirtualQuery(Some(view.Value), &mut region, size_of::<MEMORY_BASIC_INFORMATION>()) };
        let len = if got == 0 { 0 } else { region.RegionSize };
        Ok(Shm { view, len, mutex, _map: map, existed })
    }

    /// Whether somebody still holds a mapping of this name.
    fn exists(name: &[u8]) -> bool {
        let name = cstr(name);
        // SAFETY: NUL-terminated name; the handle is closed straight away.
        match unsafe { OpenFileMappingA(FILE_MAP_READ.0, false, PCSTR(name.as_ptr())) } {
            Ok(h) => {
                drop(Handle(h));
                true
            }
            // Only "no such object" proves it is gone (access may be denied).
            // SAFETY: reads this thread's last error.
            Err(_) => unsafe { GetLastError() != ERROR_FILE_NOT_FOUND },
        }
    }

    /// Runs `f` on the bytes while holding the mapping's mutex.
    fn with<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
        let _held = Held::lock(&self.mutex)?;
        // SAFETY: `len` bytes are mapped read/write for as long as `self`, and
        // the Spout mutex keeps cooperating processes out meanwhile.
        let bytes = unsafe { std::slice::from_raw_parts_mut(self.view.Value.cast::<u8>(), self.len) };
        Some(f(bytes))
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        // SAFETY: unmaps the view made in `create`, once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

fn registry_dword(value: PCSTR) -> Option<u32> {
    let mut out = 0u32;
    let mut size = 4u32;
    // SAFETY: `out` has room for the DWORD the flags restrict the value to.
    let r = unsafe {
        RegGetValueA(
            HKEY_CURRENT_USER,
            s!("Software\\Leading Edge\\Spout"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut out).cast()),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(out)
}

/// Our entry in the registry; withdrawn on drop.
struct Registration {
    name: String,
    max: usize,
    names: Shm,
    active: Shm,
    info: Shm,
    access: Handle,
    frames: Option<Handle>,
}

fn set_active(active: &Shm, name: &[u8]) {
    active.with(|buf| {
        let n = name.len().min(reg::SLOT - 1).min(buf.len().saturating_sub(1));
        if let Some(dst) = buf.get_mut(..n + 1) {
            dst[..n].copy_from_slice(&name[..n]);
            dst[n] = 0;
        }
    });
}

impl Registration {
    fn new(wanted: &str, first_info: impl FnOnce() -> [u8; reg::INFO_LEN]) -> Result<Self> {
        let max = registry_dword(s!("MaxSenders")).unwrap_or(reg::DEFAULT_MAX).clamp(1, 4096) as usize;
        let names = Shm::create(b"SpoutSenderNames", max * reg::SLOT)?;
        let active = Shm::create(b"ActiveSenderName", reg::SLOT)?;
        let (name, info, access, frames) = names
            .with(|buf| {
                let slots = max.min(buf.len() / reg::SLOT);
                let mut list = reg::read_names(&buf[..slots * reg::SLOT]);
                // entries left behind by senders that crashed
                list.retain(|n| Shm::exists(n));
                if list.len() >= slots {
                    return Err(Error::Backend("the Spout sender list is full".into()));
                }
                for n in 0..1000 {
                    let name = reg::candidate(wanted, n);
                    if list.iter().any(|l| l == name.as_bytes()) {
                        continue;
                    }
                    let info = Shm::create(name.as_bytes(), reg::INFO_LEN)?;
                    if info.existed || info.len < reg::INFO_LEN {
                        continue;
                    }
                    let access = mutex(format!("{name}_SpoutAccessMutex").as_bytes())?;
                    // Only when the user has frame counting on, as the SDK does.
                    let frames = (registry_dword(s!("Framecount")) == Some(1))
                        .then(|| {
                            let sem = cstr(format!("{name}_Count_Semaphore").as_bytes());
                            // SAFETY: NUL-terminated name.
                            unsafe { CreateSemaphoreA(None, 1, i32::MAX, PCSTR(sem.as_ptr())) }.ok().map(Handle)
                        })
                        .flatten();
                    let bytes = first_info();
                    info.with(|b| b[..reg::INFO_LEN].copy_from_slice(&bytes));
                    list.push(name.clone().into_bytes());
                    list.sort();
                    reg::write_names(&mut buf[..slots * reg::SLOT], &list);
                    set_active(&active, name.as_bytes());
                    return Ok((name, info, access, frames));
                }
                Err(Error::Backend("no free Spout sender name".into()))
            })
            .ok_or_else(|| Error::Backend("the Spout sender list is locked".into()))??;
        Ok(Registration { name, max, names, active, info, access, frames })
    }

    fn signal_frame(&self) {
        let Some(sem) = &self.frames else { return };
        // SAFETY: live semaphore. Take one and give two, so the count rises by one.
        unsafe {
            if WaitForSingleObject(sem.0, 0) == WAIT_OBJECT_0 {
                let _ = ReleaseSemaphore(sem.0, 2, None);
            }
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let ours = self.name.as_bytes();
        self.names.with(|buf| {
            let slots = self.max.min(buf.len() / reg::SLOT);
            let buf = &mut buf[..slots * reg::SLOT];
            let mut list = reg::read_names(buf);
            list.retain(|n| n != ours);
            reg::write_names(buf, &list);
            let was_active = self
                .active
                .with(|a| a.iter().position(|&b| b == 0).is_some_and(|end| &a[..end] == ours))
                .unwrap_or(false);
            if let Some(first) = list.first() {
                if was_active || list.len() == 1 {
                    set_active(&self.active, first);
                }
            }
        });
    }
}

struct Texture {
    texture: ID3D11Texture2D,
    handle: u32,
    width: u32,
    height: u32,
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: standard device creation with valid out-pointers.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|e| Error::Unsupported(format!("no Direct3D 11 device: {e}")))?;
    device.zip(context).ok_or_else(|| Error::Unsupported("no Direct3D 11 device".into()))
}

pub struct Spout {
    // Field order is drop order: withdraw the name before releasing the texture.
    registration: Option<Registration>,
    texture: Option<Texture>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    wanted: String,
    path: Vec<u8>,
    scratch: Vec<u8>,
}

impl Spout {
    fn new_texture(&self, width: u32, height: u32) -> Result<Texture> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let mut texture = None;
        // SAFETY: a complete description and a valid out-pointer.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(|e| fail("CreateTexture2D", e))?;
        let texture = texture.ok_or_else(|| Error::Backend("CreateTexture2D gave nothing".into()))?;
        let resource: IDXGIResource = texture.cast().map_err(|e| fail("IDXGIResource", e))?;
        // SAFETY: the texture was created with the SHARED flag.
        let handle = unsafe { resource.GetSharedHandle() }.map_err(|e| fail("GetSharedHandle", e))?;
        // Legacy shared handles are 32-bit values by design (PtrToUint in Spout).
        Ok(Texture { texture, handle: handle.0 as usize as u32, width, height })
    }

    /// `scratch` holds the frame as BGRA, top row first as Direct3D wants it.
    fn upload(&self, t: &Texture) {
        // SAFETY: `scratch` is width * height * 4 bytes, matching the texture.
        unsafe {
            self.context.UpdateSubresource(&t.texture, 0, None, self.scratch.as_ptr().cast(), t.width * 4, 0);
            self.context.Flush();
        }
    }
}

impl Backend for Spout {
    fn publish(&mut self, frame: &Image) -> Result<()> {
        pixels::bgra(frame, false, pixels::refill(&mut self.scratch, frame.data.len())?);
        let (w, h) = (frame.width, frame.height);
        let resized = !self.texture.as_ref().is_some_and(|t| (t.width, t.height) == (w, h));
        let fresh = if resized { Some(self.new_texture(w, h)?) } else { None };
        // a new texture is filled before receivers learn of it
        if let Some(t) = &fresh {
            self.upload(t);
        }
        let Some(t) = fresh.as_ref().or(self.texture.as_ref()) else { return Ok(()) };
        let info = reg::info(t.handle, w, h, &self.path);
        if self.registration.is_none() {
            self.registration = Some(Registration::new(&self.wanted, || info)?);
        }
        let Some(r) = &self.registration else { return Ok(()) };
        if resized {
            r.info
                .with(|b| b[..reg::INFO_LEN].copy_from_slice(&info))
                .ok_or_else(|| Error::Backend("Spout sender info is locked".into()))?;
        }
        // A receiver holding the texture for over 4 frames costs us this frame.
        if let Some(_held) = Held::lock(&r.access) {
            if !resized {
                self.upload(t);
            }
            r.signal_frame();
        }
        if let Some(t) = fresh {
            self.texture = Some(t);
        }
        Ok(())
    }

    fn name(&self) -> String {
        self.registration.as_ref().map_or_else(|| self.wanted.clone(), |r| r.name.clone())
    }
}

pub fn support() -> Support {
    let (available, detail) = match device() {
        Ok(_) => (true, "Spout sender over a Direct3D 11 shared texture".to_owned()),
        Err(e) => (false, e.to_string()),
    };
    Support { available, protocol: Protocol::Spout, detail }
}

pub fn open(name: &str) -> Result<Spout> {
    let (device, context) = device()?;
    Ok(Spout {
        registration: None,
        texture: None,
        device,
        context,
        wanted: reg::clean_name(name),
        path: std::env::current_exe().map(|p| p.to_string_lossy().into_owned().into_bytes()).unwrap_or_default(),
        scratch: Vec::new(),
    })
}
