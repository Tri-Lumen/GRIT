//! Thin safe-ish wrappers over the host's suites.

use crate::ffi::*;
use std::ffi::{c_int, c_void, CStr};
use std::sync::atomic::{AtomicPtr, Ordering};

static HOST: AtomicPtr<OfxHost> = AtomicPtr::new(std::ptr::null_mut());

#[derive(Clone, Copy)]
pub struct Suites {
    pub prop: &'static OfxPropertySuiteV1,
    pub effect: &'static OfxImageEffectSuiteV1,
    pub param: &'static OfxParameterSuiteV1,
}

pub fn set_host(host: *mut OfxHost) {
    HOST.store(host, Ordering::Release);
}

/// Fetch the three suites. The host keeps suites alive while the binary is
/// loaded and returns the same pointers on repeat calls, so nothing is cached.
pub fn suites() -> Result<Suites, OfxStatus> {
    let host = HOST.load(Ordering::Acquire);
    // SAFETY: the host guarantees the OfxHost given to setHost stays valid
    // while the binary is loaded.
    let host = unsafe { host.as_ref() }.ok_or(STAT_ERR_MISSING_HOST_FEATURE)?;
    let fetch = host.fetch_suite.ok_or(STAT_ERR_MISSING_HOST_FEATURE)?;
    let get = |name: &CStr| {
        // SAFETY: fetchSuite is called with the host's own property handle.
        let p = unsafe { fetch(host.host, name.as_ptr(), 1) };
        if p.is_null() {
            Err(STAT_ERR_MISSING_HOST_FEATURE)
        } else {
            Ok(p)
        }
    };
    // SAFETY: each non-null pointer is the version 1 suite that was asked for.
    unsafe {
        Ok(Suites {
            prop: &*get(PROPERTY_SUITE)?.cast(),
            effect: &*get(IMAGE_EFFECT_SUITE)?.cast(),
            param: &*get(PARAMETER_SUITE)?.cast(),
        })
    }
}

fn check(status: OfxStatus) -> Result<(), OfxStatus> {
    if status == STAT_OK {
        Ok(())
    } else {
        Err(status)
    }
}

/// A property set handle. Only constructed from handles the host supplied.
#[derive(Clone, Copy)]
pub struct Props {
    pub handle: OfxPropertySetHandle,
    pub suite: &'static OfxPropertySuiteV1,
}

// SAFETY of the calls below: `handle` came from the host and is live for the
// current action; names are NUL-terminated; out pointers are valid locals.
impl Props {
    pub fn set_str(&self, name: &CStr, index: usize, value: &CStr) -> Result<(), OfxStatus> {
        check(unsafe {
            (self.suite.prop_set_string)(self.handle, name.as_ptr(), index as c_int, value.as_ptr())
        })
    }
    pub fn set_int(&self, name: &CStr, index: usize, value: c_int) -> Result<(), OfxStatus> {
        check(unsafe {
            (self.suite.prop_set_int)(self.handle, name.as_ptr(), index as c_int, value)
        })
    }
    pub fn set_double(&self, name: &CStr, index: usize, value: f64) -> Result<(), OfxStatus> {
        check(unsafe {
            (self.suite.prop_set_double)(self.handle, name.as_ptr(), index as c_int, value)
        })
    }
    pub fn int(&self, name: &CStr, index: usize) -> Result<c_int, OfxStatus> {
        let mut v = 0;
        check(unsafe {
            (self.suite.prop_get_int)(self.handle, name.as_ptr(), index as c_int, &mut v)
        })?;
        Ok(v)
    }
    pub fn double(&self, name: &CStr, index: usize) -> Result<f64, OfxStatus> {
        let mut v = 0.0;
        check(unsafe {
            (self.suite.prop_get_double)(self.handle, name.as_ptr(), index as c_int, &mut v)
        })?;
        Ok(v)
    }
    pub fn pointer(&self, name: &CStr) -> Result<*mut c_void, OfxStatus> {
        let mut v = std::ptr::null_mut();
        check(unsafe { (self.suite.prop_get_pointer)(self.handle, name.as_ptr(), 0, &mut v) })?;
        Ok(v)
    }
    pub fn string_is(&self, name: &CStr, expected: &CStr) -> bool {
        self.string(name).is_some_and(|s| s == expected)
    }
    /// The returned string is only valid until the next property call.
    pub fn string(&self, name: &CStr) -> Option<&CStr> {
        let mut v = std::ptr::null_mut();
        check(unsafe { (self.suite.prop_get_string)(self.handle, name.as_ptr(), 0, &mut v) })
            .ok()?;
        // SAFETY: a non-null string property is NUL-terminated.
        (!v.is_null()).then(|| unsafe { CStr::from_ptr(v) })
    }
}

impl Suites {
    pub fn props(&self, handle: OfxPropertySetHandle) -> Props {
        Props {
            handle,
            suite: self.prop,
        }
    }
    pub fn effect_props(&self, effect: OfxImageEffectHandle) -> Result<Props, OfxStatus> {
        let mut h = std::ptr::null_mut();
        // SAFETY: `effect` is the handle of the current action.
        check(unsafe { (self.effect.get_property_set)(effect, &mut h) })?;
        Ok(self.props(h))
    }
    pub fn param_set(&self, effect: OfxImageEffectHandle) -> Result<OfxParamSetHandle, OfxStatus> {
        let mut h = std::ptr::null_mut();
        // SAFETY: as above.
        check(unsafe { (self.effect.get_param_set)(effect, &mut h) })?;
        Ok(h)
    }
    pub fn define_clip(
        &self,
        effect: OfxImageEffectHandle,
        name: &CStr,
    ) -> Result<Props, OfxStatus> {
        let mut h = std::ptr::null_mut();
        // SAFETY: only called from describeInContext with its descriptor.
        check(unsafe { (self.effect.clip_define)(effect, name.as_ptr(), &mut h) })?;
        Ok(self.props(h))
    }
    pub fn clip(
        &self,
        effect: OfxImageEffectHandle,
        name: &CStr,
    ) -> Result<OfxImageClipHandle, OfxStatus> {
        let mut h = std::ptr::null_mut();
        // SAFETY: `effect` is a live instance.
        check(unsafe {
            (self.effect.clip_get_handle)(effect, name.as_ptr(), &mut h, std::ptr::null_mut())
        })?;
        Ok(h)
    }
    pub fn clip_rod(&self, clip: OfxImageClipHandle, time: f64) -> Result<OfxRectD, OfxStatus> {
        let mut r = OfxRectD::default();
        // SAFETY: `clip` came from clipGetHandle in this action.
        check(unsafe { (self.effect.clip_get_region_of_definition)(clip, time, &mut r) })?;
        Ok(r)
    }
    /// The image is released when the returned guard drops.
    pub fn image(&self, clip: OfxImageClipHandle, time: f64) -> Result<ImageGuard, OfxStatus> {
        let mut h = std::ptr::null_mut();
        // SAFETY: `clip` came from clipGetHandle in this action.
        check(unsafe { (self.effect.clip_get_image)(clip, time, std::ptr::null(), &mut h) })?;
        if h.is_null() {
            return Err(STAT_FAILED);
        }
        Ok(ImageGuard {
            props: self.props(h),
            release: self.effect.clip_release_image,
        })
    }
    pub fn aborted(&self, effect: OfxImageEffectHandle) -> bool {
        // SAFETY: `effect` is a live instance.
        unsafe { (self.effect.abort)(effect) != 0 }
    }
}

pub struct ImageGuard {
    pub props: Props,
    release: unsafe extern "C" fn(OfxPropertySetHandle) -> OfxStatus,
}

impl Drop for ImageGuard {
    fn drop(&mut self) {
        // SAFETY: the handle came from clipGetImage and is released once.
        unsafe { (self.release)(self.props.handle) };
    }
}
