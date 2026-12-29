//! Hand-written subset of the OpenFX C API, transcribed from the headers in
//! `third_party/openfx/include`. Suite structs list members in header order and
//! stop after the last one this plug-in calls (the host owns the memory, so a
//! prefix is enough). `tests/mock_host.c` is compiled against the real headers.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};

// ofxCore.h
pub type OfxStatus = c_int;
pub type OfxTime = f64;
pub type OfxPropertySetHandle = *mut c_void;
pub type OfxImageEffectHandle = *mut c_void;
pub type OfxImageClipHandle = *mut c_void;
pub type OfxParamSetHandle = *mut c_void;
pub type OfxParamHandle = *mut c_void;

#[repr(C)]
pub struct OfxHost {
    pub host: OfxPropertySetHandle,
    pub fetch_suite:
        Option<unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int) -> *const c_void>,
}

pub type OfxPluginEntryPoint = unsafe extern "C" fn(
    *const c_char,
    *const c_void,
    OfxPropertySetHandle,
    OfxPropertySetHandle,
) -> OfxStatus;

#[repr(C)]
pub struct OfxPlugin {
    pub plugin_api: *const c_char,
    pub api_version: c_int,
    pub plugin_identifier: *const c_char,
    pub plugin_version_major: c_uint,
    pub plugin_version_minor: c_uint,
    pub set_host: unsafe extern "C" fn(*mut OfxHost),
    pub main_entry: OfxPluginEntryPoint,
}

pub const STAT_OK: OfxStatus = 0;
pub const STAT_FAILED: OfxStatus = 1;
pub const STAT_ERR_MISSING_HOST_FEATURE: OfxStatus = 4;
pub const STAT_ERR_MEMORY: OfxStatus = 8;
pub const STAT_ERR_BAD_HANDLE: OfxStatus = 9;
pub const STAT_REPLY_DEFAULT: OfxStatus = 14;
pub const STAT_ERR_IMAGE_FORMAT: OfxStatus = 1000; // ofxImageEffect.h

// ofxProperty.h
#[repr(C)]
pub struct OfxPropertySuiteV1 {
    pub prop_set_pointer:
        unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_void) -> OfxStatus,
    pub prop_set_string: unsafe extern "C" fn(
        OfxPropertySetHandle,
        *const c_char,
        c_int,
        *const c_char,
    ) -> OfxStatus,
    pub prop_set_double:
        unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, f64) -> OfxStatus,
    pub prop_set_int:
        unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, c_int) -> OfxStatus,
    pub prop_set_pointer_n: *const c_void,
    pub prop_set_string_n: *const c_void,
    pub prop_set_double_n: *const c_void,
    pub prop_set_int_n: *const c_void,
    pub prop_get_pointer: unsafe extern "C" fn(
        OfxPropertySetHandle,
        *const c_char,
        c_int,
        *mut *mut c_void,
    ) -> OfxStatus,
    pub prop_get_string: unsafe extern "C" fn(
        OfxPropertySetHandle,
        *const c_char,
        c_int,
        *mut *mut c_char,
    ) -> OfxStatus,
    pub prop_get_double:
        unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut f64) -> OfxStatus,
    pub prop_get_int:
        unsafe extern "C" fn(OfxPropertySetHandle, *const c_char, c_int, *mut c_int) -> OfxStatus,
}

// ofxImageEffect.h
#[repr(C)]
pub struct OfxImageEffectSuiteV1 {
    pub get_property_set:
        unsafe extern "C" fn(OfxImageEffectHandle, *mut OfxPropertySetHandle) -> OfxStatus,
    pub get_param_set:
        unsafe extern "C" fn(OfxImageEffectHandle, *mut OfxParamSetHandle) -> OfxStatus,
    pub clip_define: unsafe extern "C" fn(
        OfxImageEffectHandle,
        *const c_char,
        *mut OfxPropertySetHandle,
    ) -> OfxStatus,
    pub clip_get_handle: unsafe extern "C" fn(
        OfxImageEffectHandle,
        *const c_char,
        *mut OfxImageClipHandle,
        *mut OfxPropertySetHandle,
    ) -> OfxStatus,
    pub clip_get_property_set: *const c_void,
    pub clip_get_image: unsafe extern "C" fn(
        OfxImageClipHandle,
        OfxTime,
        *const c_void, // const OfxRectD *, always null here
        *mut OfxPropertySetHandle,
    ) -> OfxStatus,
    pub clip_release_image: unsafe extern "C" fn(OfxPropertySetHandle) -> OfxStatus,
    pub clip_get_region_of_definition:
        unsafe extern "C" fn(OfxImageClipHandle, OfxTime, *mut OfxRectD) -> OfxStatus,
    pub abort: unsafe extern "C" fn(OfxImageEffectHandle) -> c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct OfxRectD {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
}

// ofxParam.h
#[repr(C)]
pub struct OfxParameterSuiteV1 {
    pub param_define: unsafe extern "C" fn(
        OfxParamSetHandle,
        *const c_char,
        *const c_char,
        *mut OfxPropertySetHandle,
    ) -> OfxStatus,
    pub param_get_handle: unsafe extern "C" fn(
        OfxParamSetHandle,
        *const c_char,
        *mut OfxParamHandle,
        *mut OfxPropertySetHandle,
    ) -> OfxStatus,
    pub param_set_get_property_set: *const c_void,
    pub param_get_property_set: *const c_void,
    pub param_get_value: *const c_void,
    pub param_get_value_at_time: unsafe extern "C" fn(OfxParamHandle, OfxTime, ...) -> OfxStatus,
}

macro_rules! names {
    ($($n:ident = $v:literal;)+) => {
        $(pub const $n: &CStr = $v;)+
    };
}

names! {
    PROPERTY_SUITE = c"OfxPropertySuite";
    IMAGE_EFFECT_SUITE = c"OfxImageEffectSuite";
    PARAMETER_SUITE = c"OfxParameterSuite";
    PLUGIN_API = c"OfxImageEffectPluginAPI";

    ACTION_LOAD = c"OfxActionLoad";
    ACTION_UNLOAD = c"OfxActionUnload";
    ACTION_DESCRIBE = c"OfxActionDescribe";
    ACTION_DESCRIBE_IN_CONTEXT = c"OfxImageEffectActionDescribeInContext";
    ACTION_CREATE_INSTANCE = c"OfxActionCreateInstance";
    ACTION_DESTROY_INSTANCE = c"OfxActionDestroyInstance";
    ACTION_GET_ROI = c"OfxImageEffectActionGetRegionsOfInterest";
    ACTION_GET_CLIP_PREFERENCES = c"OfxImageEffectActionGetClipPreferences";
    ACTION_RENDER = c"OfxImageEffectActionRender";

    CONTEXT_FILTER = c"OfxImageEffectContextFilter";
    CONTEXT_GENERAL = c"OfxImageEffectContextGeneral";
    CLIP_SOURCE = c"Source";
    CLIP_OUTPUT = c"Output";
    COMPONENT_RGBA = c"OfxImageComponentRGBA";
    DEPTH_BYTE = c"OfxBitDepthByte";
    DEPTH_SHORT = c"OfxBitDepthShort";
    DEPTH_FLOAT = c"OfxBitDepthFloat";
    PREMULTIPLIED = c"OfxImageAlphaPremultiplied";
    RENDER_FULLY_SAFE = c"OfxImageEffectRenderFullySafe";

    PROP_TIME = c"OfxPropTime";
    PROP_LABEL = c"OfxPropLabel";
    PROP_DESCRIPTION = c"OfxPropPluginDescription";
    PROP_GROUPING = c"OfxImageEffectPluginPropGrouping";
    PROP_SUPPORTED_CONTEXTS = c"OfxImageEffectPropSupportedContexts";
    PROP_SUPPORTED_DEPTHS = c"OfxImageEffectPropSupportedPixelDepths";
    PROP_SUPPORTED_COMPONENTS = c"OfxImageEffectPropSupportedComponents";
    PROP_THREAD_SAFETY = c"OfxImageEffectPluginRenderThreadSafety";
    PROP_HOST_FRAME_THREADING = c"OfxImageEffectPluginPropHostFrameThreading";
    PROP_SUPPORTS_TILES = c"OfxImageEffectPropSupportsTiles";
    PROP_MULTI_RESOLUTION = c"OfxImageEffectPropSupportsMultiResolution";
    PROP_TEMPORAL_ACCESS = c"OfxImageEffectPropTemporalClipAccess";
    PROP_MULTIPLE_DEPTHS = c"OfxImageEffectPropMultipleClipDepths";
    PROP_MULTIPLE_PARS = c"OfxImageEffectPropSupportsMultipleClipPARs";
    PROP_PIXEL_DEPTH = c"OfxImageEffectPropPixelDepth";
    PROP_COMPONENTS = c"OfxImageEffectPropComponents";
    PROP_PREMULTIPLICATION = c"OfxImageEffectPropPreMultiplication";
    PROP_RENDER_WINDOW = c"OfxImageEffectPropRenderWindow";
    PROP_RENDER_SCALE = c"OfxImageEffectPropRenderScale";
    PROP_FRAME_VARYING = c"OfxImageEffectFrameVarying";
    PROP_ROI_SOURCE = c"OfxImageClipPropRoI_Source";
    PROP_IMAGE_DATA = c"OfxImagePropData";
    PROP_IMAGE_BOUNDS = c"OfxImagePropBounds";
    PROP_IMAGE_ROW_BYTES = c"OfxImagePropRowBytes";

    PARAM_INTEGER = c"OfxParamTypeInteger";
    PARAM_DOUBLE = c"OfxParamTypeDouble";
    PARAM_BOOLEAN = c"OfxParamTypeBoolean";
    PARAM_CHOICE = c"OfxParamTypeChoice";
    PARAM_RGB = c"OfxParamTypeRGB";
    PARAM_PAGE = c"OfxParamTypePage";
    PARAM_PROP_DEFAULT = c"OfxParamPropDefault";
    PARAM_PROP_MIN = c"OfxParamPropMin";
    PARAM_PROP_MAX = c"OfxParamPropMax";
    PARAM_PROP_DISPLAY_MIN = c"OfxParamPropDisplayMin";
    PARAM_PROP_DISPLAY_MAX = c"OfxParamPropDisplayMax";
    PARAM_PROP_HINT = c"OfxParamPropHint";
    PARAM_PROP_CHOICE_OPTION = c"OfxParamPropChoiceOption";
    PARAM_PROP_PAGE_CHILD = c"OfxParamPropPageChild";
}
