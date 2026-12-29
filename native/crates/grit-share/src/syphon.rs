//! Syphon through `SyphonMetalServer`, with the framework loaded at run time so
//! that nothing is needed to build. Signatures follow `SyphonMetalServer.h`
//! (Syphon-Framework commit f13dd7e, BSD 3-Clause).

use crate::{pixels, Backend, Error, Protocol, Result, Support};
use grit_types::Image;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Bool, ProtocolObject};
use objc2::{msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_metal::*;
use std::ffi::{c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr::NonNull;

// Without CoreGraphics, `MTLCreateSystemDefaultDevice` returns nil in a
// process that does not otherwise load it.
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {}

fn candidates() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(p) = std::env::var_os("GRIT_SYPHON_FRAMEWORK") {
        dirs.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(contents) = exe.parent().and_then(|d| d.parent()) {
            dirs.push(contents.join("Frameworks/Syphon.framework"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Library/Frameworks/Syphon.framework"));
    }
    dirs.push(PathBuf::from("/Library/Frameworks/Syphon.framework"));
    dirs.into_iter().map(|d| d.join("Syphon")).collect()
}

/// Loads the framework if need be. It is never unloaded.
fn server_class() -> Result<&'static AnyClass> {
    let name = c"SyphonMetalServer";
    if AnyClass::get(name).is_none() {
        for path in candidates().into_iter().filter(|p| p.exists()) {
            let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { continue };
            // SAFETY: loading a framework binary; the path is NUL-terminated.
            let handle: *mut c_void = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
            if !handle.is_null() {
                break;
            }
        }
    }
    let class = AnyClass::get(name)
        .ok_or_else(|| Error::Unsupported("Syphon.framework (with SyphonMetalServer) was not found".into()))?;
    let publish = sel!(publishFrameTexture:onCommandBuffer:imageRegion:flipped:);
    if class.instance_method(sel!(initWithName:device:options:)).is_none()
        || class.instance_method(publish).is_none()
        || class.instance_method(sel!(stop)).is_none()
    {
        return Err(Error::Unsupported("this Syphon.framework has an incompatible SyphonMetalServer".into()));
    }
    Ok(class)
}

struct Source {
    texture: Retained<ProtocolObject<dyn MTLTexture>>,
    width: u32,
    height: u32,
}

pub struct Syphon {
    server: Retained<AnyObject>,
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    source: Option<Source>,
    scratch: Vec<u8>,
    name: String,
}

impl Syphon {
    fn new_source(&self, width: u32, height: u32) -> Result<Source> {
        // SAFETY: the sides are within Metal's limit (checked by `send`).
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        desc.setUsage(MTLTextureUsage::ShaderRead);
        let texture = self
            .device
            .newTextureWithDescriptor(&desc)
            .ok_or_else(|| Error::Backend(format!("Metal refused a {width}x{height} texture")))?;
        Ok(Source { texture, width, height })
    }
}

impl Backend for Syphon {
    fn publish(&mut self, frame: &Image) -> Result<()> {
        autoreleasepool(|_| {
            let (w, h) = (frame.width, frame.height);
            // Syphon surfaces are bottom row first, the OpenGL convention.
            pixels::bgra(frame, true, pixels::refill(&mut self.scratch, frame.data.len())?);
            let source = match self.source.take() {
                Some(s) if (s.width, s.height) == (w, h) => s,
                _ => self.new_source(w, h)?,
            };
            let size = MTLSize { width: w as usize, height: h as usize, depth: 1 };
            let region = MTLRegion { origin: MTLOrigin { x: 0, y: 0, z: 0 }, size };
            // SAFETY: `scratch` holds h rows of w * 4 bytes, and the previous
            // command buffer has completed, so the GPU is not reading.
            unsafe {
                source.texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                    region,
                    0,
                    NonNull::from(&self.scratch[..]).cast(),
                    w as usize * 4,
                );
            }
            let commands =
                self.queue.commandBuffer().ok_or_else(|| Error::Backend("no Metal command buffer".into()))?;
            let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w.into(), h.into()));
            // SAFETY: the selector was checked, and the argument types are those
            // declared in SyphonMetalServer.h.
            unsafe {
                let _: () = msg_send![
                    &*self.server,
                    publishFrameTexture: &*source.texture,
                    onCommandBuffer: &*commands,
                    imageRegion: rect,
                    flipped: Bool::NO,
                ];
            }
            commands.commit();
            commands.waitUntilCompleted();
            self.source = Some(source);
            Ok(())
        })
    }

    fn name(&self) -> String {
        self.name.clone()
    }
}

impl Drop for Syphon {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            // SAFETY: `stop` takes nothing and returns nothing.
            unsafe {
                let _: () = msg_send![&*self.server, stop];
            }
        });
    }
}

pub fn support() -> Support {
    autoreleasepool(|_| {
        let found = server_class().map(|_| ()).and_then(|()| {
            MTLCreateSystemDefaultDevice().map(|_| ()).ok_or_else(|| Error::Unsupported("no Metal device".into()))
        });
        let (available, detail) = match found {
            Ok(()) => (true, "Syphon Metal server".to_owned()),
            Err(e) => (false, e.to_string()),
        };
        Support { available, protocol: Protocol::Syphon, detail }
    })
}

pub fn open(name: &str) -> Result<Syphon> {
    autoreleasepool(|_| {
        let class = server_class()?;
        let device = MTLCreateSystemDefaultDevice().ok_or_else(|| Error::Unsupported("no Metal device".into()))?;
        let queue = device.newCommandQueue().ok_or_else(|| Error::Backend("no Metal command queue".into()))?;
        let title = NSString::from_str(name);
        // SAFETY: `initWithName:device:options:` is an initializer returning a
        // retained object or nil; its presence was checked.
        let server: Option<Retained<AnyObject>> = unsafe {
            let alloc: Allocated<AnyObject> = msg_send![class, alloc];
            msg_send![alloc, initWithName: &*title, device: &*device, options: None::<&AnyObject>]
        };
        let server = server.ok_or_else(|| Error::Backend("Syphon could not start a server".into()))?;
        Ok(Syphon { server, device, queue, source: None, scratch: Vec::new(), name: name.to_owned() })
    })
}
