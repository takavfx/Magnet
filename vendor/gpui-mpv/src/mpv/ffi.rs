//! The part of libmpv's C API that this crate uses, loaded at runtime.
//!
//! Loading instead of linking means that a missing or too old libmpv gives a
//! clear message. A linked one would stop the process before `main`.
//! Definitions follow `mpv/client.h`, `mpv/render.h` and `mpv/render_gl.h`.

use crate::Error;
use anyhow::{Result, anyhow, bail};
use std::{
    ffi::{CStr, c_char, c_double, c_int, c_ulong, c_void},
    path::{Path, PathBuf},
};

/// mpv 0.40. On Windows 0.42, the first with `d3d11-output-mode`.
const MINIMUM_API: (c_ulong, c_ulong) = (2, if cfg!(target_os = "windows") { 6 } else { 5 });

pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_COMMAND_REPLY: c_int = 5;
pub const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
pub const EVENT_IDLE: c_int = 11;
pub const EVENT_VIDEO_RECONFIG: c_int = 17;
pub const EVENT_SEEK: c_int = 20;
pub const EVENT_QUEUE_OVERFLOW: c_int = 24;

pub const END_FILE_REASON_EOF: c_int = 0;
pub const END_FILE_REASON_ERROR: c_int = 4;
pub const END_FILE_REASON_REDIRECT: c_int = 5;

pub const ERROR_LOADING_FAILED: c_int = -13;
pub const ERROR_NOTHING_TO_PLAY: c_int = -16;
pub const ERROR_UNKNOWN_FORMAT: c_int = -17;

pub const RENDER_PARAM_INVALID: c_int = 0;
pub const RENDER_PARAM_API_TYPE: c_int = 1;
pub const RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const RENDER_PARAM_FLIP_Y: c_int = 4;
pub const RENDER_PARAM_DEPTH: c_int = 5;
#[cfg(target_os = "linux")]
pub const RENDER_PARAM_WL_DISPLAY: c_int = 9;
pub const RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const RENDER_PARAM_SKIP_RENDERING: c_int = 13;

pub const RENDER_UPDATE_FRAME: u64 = 1;

/// An opaque `mpv_handle`.
#[repr(C)]
pub struct Handle {
    _opaque: [u8; 0],
}

/// An opaque `mpv_render_context`.
#[repr(C)]
pub struct RenderContext {
    _opaque: [u8; 0],
}

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

/// `mpv_event_end_file`. Only ever read through a pointer.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct EventStartFile {
    pub playlist_entry_id: i64,
}

pub const FORMAT_NONE: c_int = 0;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_NODE_MAP: c_int = 8;

/// `mpv_node`, a value of any type.
#[repr(C)]
pub struct Node {
    pub value: NodeValue,
    pub format: c_int,
}

/// The fields of the union that are used here. All others fit into these.
#[repr(C)]
pub union NodeValue {
    pub int64: i64,
    pub list: *mut NodeList,
}

/// For a map, each value has the key at the same index.
#[repr(C)]
pub struct NodeList {
    pub num: c_int,
    pub values: *mut Node,
    pub keys: *mut *mut c_char,
}

#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

impl RenderParam {
    pub const END: Self = Self {
        kind: RENDER_PARAM_INVALID,
        data: std::ptr::null_mut(),
    };

    pub fn new<T>(kind: c_int, data: &mut T) -> Self {
        Self {
            kind,
            data: std::ptr::from_mut(data).cast(),
        }
    }
}

#[repr(C)]
pub struct OpenGlInitParams {
    pub get_proc_address: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct OpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

/// Declares the function table and the loader that fills it.
macro_rules! api {
    ($($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// libmpv's functions. The library stays loaded for as long as this lives.
        pub struct Api {
            $(pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
            _library: libloading::Library,
        }

        impl Api {
            fn from_library(library: libloading::Library) -> Result<Self> {
                Ok(Self {
                    $($field: {
                        // SAFETY: The signature matches the declaration in
                        // libmpv's headers, and `_library` keeps it loaded.
                        let symbol = unsafe { library.get(concat!($symbol, "\0").as_bytes()) };
                        *symbol.map_err(|_| Error::LibmpvUnsupported {
                            found: format!("missing symbol {}", $symbol),
                        })?
                    },)*
                    _library: library,
                })
            }
        }
    };
}

api! {
    client_api_version = "mpv_client_api_version": fn() -> c_ulong;
    error_string = "mpv_error_string": fn(c_int) -> *const c_char;
    free = "mpv_free": fn(*mut c_void);
    create = "mpv_create": fn() -> *mut Handle;
    initialize = "mpv_initialize": fn(*mut Handle) -> c_int;
    terminate_destroy = "mpv_terminate_destroy": fn(*mut Handle);
    set_option_string = "mpv_set_option_string":
        fn(*mut Handle, *const c_char, *const c_char) -> c_int;
    command = "mpv_command": fn(*mut Handle, *mut *const c_char) -> c_int;
    command_ret = "mpv_command_ret":
        fn(*mut Handle, *mut *const c_char, *mut Node) -> c_int;
    free_node_contents = "mpv_free_node_contents": fn(*mut Node);
    command_async = "mpv_command_async":
        fn(*mut Handle, u64, *mut *const c_char) -> c_int;
    get_property_string = "mpv_get_property_string":
        fn(*mut Handle, *const c_char) -> *mut c_char;
    wait_event = "mpv_wait_event": fn(*mut Handle, c_double) -> *mut Event;
    wakeup = "mpv_wakeup": fn(*mut Handle);
    render_context_create = "mpv_render_context_create":
        fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int;
    render_context_set_update_callback = "mpv_render_context_set_update_callback":
        fn(*mut RenderContext, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_context_update = "mpv_render_context_update": fn(*mut RenderContext) -> u64;
    render_context_render = "mpv_render_context_render":
        fn(*mut RenderContext, *mut RenderParam) -> c_int;
    render_context_report_swap = "mpv_render_context_report_swap": fn(*mut RenderContext);
    render_context_free = "mpv_render_context_free": fn(*mut RenderContext);
}

impl Api {
    /// Loads libmpv from `GPUI_MPV_LIBMPV`, or else from `path`, or else from the
    /// usual places.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let candidates = match std::env::var_os("GPUI_MPV_LIBMPV") {
            Some(path) => vec![path.into()],
            None => path.map_or_else(default_paths, |path| vec![path.into()]),
        };
        let library = candidates.iter().find_map(|path| {
            // SAFETY: libmpv and its dependencies have no load-time code that
            // needs anything from this process.
            unsafe { libloading::Library::new(path) }
                .map_err(anyhow::Error::from)
                // It can be there and still lack a library that it needs.
                .inspect_err(|error| log::debug!("can't load {}: {error:#}", path.display()))
                .ok()
        });
        let library = library.ok_or_else(|| Error::LibmpvNotFound {
            tried: candidates
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        })?;
        let api = Self::from_library(library)?;

        // SAFETY: The function takes no arguments and is always safe to call.
        let version = unsafe { (api.client_api_version)() };
        let found = (version >> 16, version & 0xffff);
        if found.0 != MINIMUM_API.0 || found.1 < MINIMUM_API.1 {
            bail!(Error::LibmpvUnsupported {
                found: format!("client API {}.{}", found.0, found.1),
            });
        }
        Ok(api)
    }

    /// Turns a libmpv status code into a result. The text never holds a URL.
    pub fn check(&self, status: c_int) -> Result<()> {
        if status >= 0 {
            return Ok(());
        }
        // SAFETY: libmpv returns a static string for every code, known or not.
        let text = unsafe { CStr::from_ptr((self.error_string)(status)) };
        Err(anyhow!("{}", text.to_string_lossy()))
    }
}

/// The app's own folder comes first, for apps that bring their own libmpv.
fn default_paths() -> Vec<PathBuf> {
    let (name, bundled, installed): (_, &[_], &[_]) = if cfg!(target_os = "macos") {
        (
            "libmpv.2.dylib",
            &["../Frameworks", "."],
            &["/opt/homebrew/lib", "/opt/homebrew/opt/mpv/lib", "/usr/local/lib", "/usr/local/opt/mpv/lib"],
        )
    } else if cfg!(target_os = "windows") {
        ("libmpv-2.dll", &["."], &[])
    } else {
        ("libmpv.so.2", &["lib", "../lib"], &[])
    };
    let program = std::env::current_exe().ok();
    let folder = program.as_deref().and_then(Path::parent);
    let bundled = bundled
        .iter()
        .filter_map(|place| Some(folder?.join(place).join(name)));
    let installed = installed.iter().map(|place| Path::new(place).join(name));
    bundled.chain([name.into()]).chain(installed).collect()
}
