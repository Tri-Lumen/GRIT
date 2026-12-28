//! GRIT dithering as an OpenFX image effect.
//!
//! Every exported function and every callback the host holds is wrapped in
//! [`guard`], so a panic becomes a status code instead of unwinding into C.

mod ffi;
mod host;
mod params;
mod render;

use ffi::*;
use host::{Props, Suites};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::panic::{catch_unwind, AssertUnwindSafe};

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        // dropping the payload could itself panic
        std::mem::forget(payload);
        fallback
    })
}

struct Plugin(OfxPlugin);
// SAFETY: immutable after initialisation; the pointers are to static strings.
unsafe impl Sync for Plugin {}

static PLUGIN: Plugin = Plugin(OfxPlugin {
    plugin_api: PLUGIN_API.as_ptr(),
    api_version: 1,
    plugin_identifier: c"app.grit.Dither".as_ptr(),
    plugin_version_major: 1,
    plugin_version_minor: 0,
    set_host,
    main_entry,
});

#[no_mangle]
pub extern "C" fn OfxGetNumberOfPlugins() -> c_int {
    1
}

#[no_mangle]
pub extern "C" fn OfxGetPlugin(nth: c_int) -> *const OfxPlugin {
    if nth == 0 {
        &PLUGIN.0
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn set_host(host: *mut OfxHost) {
    guard((), || host::set_host(host));
}

unsafe extern "C" fn main_entry(
    action: *const c_char,
    handle: *const c_void,
    in_args: OfxPropertySetHandle,
    out_args: OfxPropertySetHandle,
) -> OfxStatus {
    guard(STAT_FAILED, || {
        if action.is_null() {
            return STAT_ERR_BAD_HANDLE;
        }
        // SAFETY: the host passes a NUL-terminated action name.
        let action = unsafe { CStr::from_ptr(action) };
        dispatch(action, handle.cast_mut(), in_args, out_args).unwrap_or_else(|e| e)
    })
}

fn dispatch(
    action: &CStr,
    effect: OfxImageEffectHandle,
    in_args: OfxPropertySetHandle,
    out_args: OfxPropertySetHandle,
) -> Result<OfxStatus, OfxStatus> {
    if action == ACTION_LOAD {
        pin_module();
        host::suites()?;
    } else if action == ACTION_UNLOAD
        || action == ACTION_CREATE_INSTANCE
        || action == ACTION_DESTROY_INSTANCE
    {
        // no global or per-instance state
    } else if action == ACTION_DESCRIBE {
        describe(&host::suites()?, effect)?;
    } else if action == ACTION_DESCRIBE_IN_CONTEXT {
        describe_in_context(&host::suites()?, effect)?;
    } else if action == ACTION_GET_CLIP_PREFERENCES {
        let s = host::suites()?;
        // animation can be switched on at any time, so never let the host
        // assume one frame stands for all
        s.props(out_args).set_int(PROP_FRAME_VARYING, 0, 1)?;
    } else if action == ACTION_GET_ROI {
        regions_of_interest(&host::suites()?, effect, in_args, out_args)?;
    } else if action == ACTION_RENDER {
        let s = host::suites()?;
        let args = s.props(in_args);
        render::render(&s, effect, args)?;
    } else {
        return Ok(STAT_REPLY_DEFAULT);
    }
    Ok(STAT_OK)
}

fn set_strings(p: &Props, name: &CStr, values: &[&CStr]) -> Result<(), OfxStatus> {
    for (i, v) in values.iter().enumerate() {
        p.set_str(name, i, v)?;
    }
    Ok(())
}

fn describe(s: &Suites, effect: OfxImageEffectHandle) -> Result<(), OfxStatus> {
    let p = s.effect_props(effect)?;
    p.set_str(PROP_LABEL, 0, c"GRIT Dither")?;
    p.set_str(PROP_GROUPING, 0, c"GRIT")?;
    p.set_str(
        PROP_DESCRIPTION,
        0,
        c"Dithering with 1-bit, retro and halftone looks",
    )?;
    set_strings(
        &p,
        PROP_SUPPORTED_CONTEXTS,
        &[CONTEXT_FILTER, CONTEXT_GENERAL],
    )?;
    set_strings(
        &p,
        PROP_SUPPORTED_DEPTHS,
        &[DEPTH_BYTE, DEPTH_SHORT, DEPTH_FLOAT],
    )?;
    p.set_str(PROP_THREAD_SAFETY, 0, RENDER_FULLY_SAFE)?;
    // the frame is processed whole and grit-core does its own threading
    p.set_int(PROP_HOST_FRAME_THREADING, 0, 0)?;
    p.set_int(PROP_SUPPORTS_TILES, 0, 0)?;
    p.set_int(PROP_MULTI_RESOLUTION, 0, 1)?;
    p.set_int(PROP_TEMPORAL_ACCESS, 0, 0)?;
    p.set_int(PROP_MULTIPLE_DEPTHS, 0, 0)?;
    p.set_int(PROP_MULTIPLE_PARS, 0, 0)?;
    Ok(())
}

fn describe_in_context(s: &Suites, effect: OfxImageEffectHandle) -> Result<(), OfxStatus> {
    for name in [CLIP_SOURCE, CLIP_OUTPUT] {
        let clip = s.define_clip(effect, name)?;
        clip.set_str(PROP_SUPPORTED_COMPONENTS, 0, COMPONENT_RGBA)?;
        clip.set_int(PROP_SUPPORTS_TILES, 0, 0)?;
    }
    params::define(s, s.param_set(effect)?)
}

/// Ask for the whole source whatever part of the output is wanted.
fn regions_of_interest(
    s: &Suites,
    effect: OfxImageEffectHandle,
    in_args: OfxPropertySetHandle,
    out_args: OfxPropertySetHandle,
) -> Result<(), OfxStatus> {
    let time = s.props(in_args).double(PROP_TIME, 0)?;
    let rod = s.clip_rod(s.clip(effect, CLIP_SOURCE)?, time)?;
    let out = s.props(out_args);
    for (i, v) in [rod.x1, rod.y1, rod.x2, rod.y2].into_iter().enumerate() {
        out.set_double(PROP_ROI_SOURCE, i, v)?;
    }
    Ok(())
}

/// Keep the library mapped for the life of the process: rayon's workers would
/// otherwise be left running unmapped code. Linux does this at link time
/// (`build.rs`); macOS does not unload images that use thread-locals.
fn pin_module() {
    #[cfg(windows)]
    {
        extern "system" {
            fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
        }
        // GET_MODULE_HANDLE_EX_FLAG_PIN | ..._FROM_ADDRESS
        const PIN_FROM_ADDRESS: u32 = 0x1 | 0x4;
        let mut module = std::ptr::null_mut();
        // SAFETY: with FROM_ADDRESS the name is any address inside this module.
        unsafe {
            GetModuleHandleExW(
                PIN_FROM_ADDRESS,
                (&PLUGIN as *const Plugin).cast(),
                &mut module,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_contains_panics() {
        assert_eq!(guard(STAT_FAILED, || panic!("boom")), STAT_FAILED);
    }

    #[test]
    fn actions_before_set_host_fail_cleanly() {
        // no host has been given to this test binary
        let st = unsafe {
            main_entry(
                ACTION_LOAD.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(st, STAT_ERR_MISSING_HOST_FEATURE);
        assert!(OfxGetPlugin(1).is_null());
    }
}
