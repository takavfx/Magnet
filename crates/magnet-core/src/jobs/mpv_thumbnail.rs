//! Optional libmpv thumbnail backend. Uses the image video output so no GUI
//! surface or playback window is needed on the scan worker.
use crate::error::{CoreError, CoreResult};
use libloading::Library;
use std::ffi::{CString, c_char, c_double, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

type Handle = *mut c_void;
type Create = unsafe extern "C" fn() -> Handle;
type Initialize = unsafe extern "C" fn(Handle) -> c_int;
type SetOption = unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int;
type Command = unsafe extern "C" fn(Handle, *const *const c_char) -> c_int;
type WaitEvent = unsafe extern "C" fn(Handle, c_double) -> *const Event;
type GetProperty = unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int;
type Destroy = unsafe extern "C" fn(Handle);

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

struct Api {
    _library: Library,
    create: Create,
    initialize: Initialize,
    set_option: SetOption,
    command: Command,
    wait_event: WaitEvent,
    get_property: GetProperty,
    destroy: Destroy,
}

fn candidates() -> Vec<PathBuf> {
    if let Some(path) = std::env::var_os("GPUI_MPV_LIBMPV") {
        return vec![path.into()];
    }
    let (name, bundled, installed): (&str, &[&str], &[&str]) = if cfg!(target_os = "macos") {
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
    let mut paths = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_owned))
    {
        paths.extend(bundled.iter().map(|p| dir.join(p).join(name)));
    }
    paths.push(name.into());
    paths.extend(installed.iter().map(|p| Path::new(p).join(name)));
    paths
}

impl Api {
    fn load() -> Option<Self> {
        for path in candidates() {
            // SAFETY: these symbols have the signatures in mpv/client.h.
            let Ok(library) = (unsafe { Library::new(path) }) else {
                continue;
            };
            unsafe {
                let (
                    Ok(create),
                    Ok(initialize),
                    Ok(set_option),
                    Ok(command),
                    Ok(wait_event),
                    Ok(get_property),
                    Ok(destroy),
                ) = (
                    library.get::<Create>(b"mpv_create\0"),
                    library.get::<Initialize>(b"mpv_initialize\0"),
                    library.get::<SetOption>(b"mpv_set_option_string\0"),
                    library.get::<Command>(b"mpv_command\0"),
                    library.get::<WaitEvent>(b"mpv_wait_event\0"),
                    library.get::<GetProperty>(b"mpv_get_property\0"),
                    library.get::<Destroy>(b"mpv_terminate_destroy\0"),
                )
                else {
                    continue;
                };
                let api = Self {
                    create: *create,
                    initialize: *initialize,
                    set_option: *set_option,
                    command: *command,
                    wait_event: *wait_event,
                    get_property: *get_property,
                    destroy: *destroy,
                    _library: library,
                };
                return Some(api);
            }
        }
        None
    }
}

pub(super) fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| Api::load().is_some())
}

struct Session<'a> {
    api: &'a Api,
    handle: Handle,
}
impl Drop for Session<'_> {
    fn drop(&mut self) {
        // SAFETY: the handle belongs to this session and the library is still loaded.
        unsafe { (self.api.destroy)(self.handle) }
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn failure(message: &str) -> CoreError {
    CoreError::OperationBlocked(message.into())
}

/// Extract one frame near 10% of the duration, then resize it for the cache.
pub(super) fn extract(
    path: &Path,
    cache: &Path,
    stop: &AtomicBool,
    video: bool,
) -> CoreResult<(image::DynamicImage, u32, u32)> {
    let api = Api::load().ok_or_else(|| failure("libmpv is unavailable"))?;
    let temp = TempDir(cache.join(format!(".mpv-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir_all(&temp.0)?;
    let out = temp
        .0
        .to_str()
        .ok_or_else(|| failure("Invalid thumbnail cache path"))?;
    let source = path.to_str().ok_or_else(|| failure("Invalid video path"))?;
    let source = CString::new(source).map_err(|_| failure("Invalid video path"))?;
    // SAFETY: all strings and handles are valid for the duration of each call.
    unsafe {
        let handle = (api.create)();
        if handle.is_null() {
            return Err(failure("Could not create libmpv"));
        }
        let _session = Session { api: &api, handle };
        for (key, value) in [
            ("config", "no"),
            ("load-scripts", "no"),
            ("access-references", "no"),
            ("terminal", "no"),
            ("audio", "no"),
            ("sub", "no"),
            ("hwdec", "no"),
            ("vo", "image"),
            ("vo-image-format", "png"),
            ("vo-image-outdir", out),
            ("start", if video { "10%" } else { "0" }),
            ("frames", "1"),
        ] {
            let option = key;
            let key = CString::new(key).unwrap();
            let value = CString::new(value).map_err(|_| failure("Invalid libmpv option"))?;
            let result = (api.set_option)(handle, key.as_ptr(), value.as_ptr());
            if result < 0 {
                return Err(failure(&format!(
                    "libmpv rejected thumbnail option {option} ({result})"
                )));
            }
        }
        if (api.initialize)(handle) < 0 {
            return Err(failure("Could not initialize libmpv"));
        }
        let load = c"loadfile";
        let args = [load.as_ptr(), source.as_ptr(), std::ptr::null()];
        if (api.command)(handle, args.as_ptr()) < 0 {
            return Err(failure("Could not load video"));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let (mut width, mut height) = (0i64, 0i64);
        loop {
            if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
                return Err(failure("Video thumbnail extraction cancelled or timed out"));
            }
            let event = (api.wait_event)(handle, 0.1);
            if event.is_null() {
                continue;
            }
            let id = (*event).id;
            if id == 17 || id == 21 {
                // video reconfiguration or playback restart
                (api.get_property)(
                    handle,
                    c"video-params/w".as_ptr(),
                    4,
                    (&mut width as *mut i64).cast(),
                );
                (api.get_property)(
                    handle,
                    c"video-params/h".as_ptr(),
                    4,
                    (&mut height as *mut i64).cast(),
                );
            }
            if id == 7 || id == 1 {
                break;
            } // end-file or shutdown
        }
        let frame = std::fs::read_dir(&temp.0)?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|p| p.extension().is_some_and(|e| e == "png"))
            .ok_or_else(|| failure("libmpv did not produce a video frame"))?;
        let mut reader = image::ImageReader::open(frame)?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(32_768);
        limits.max_image_height = Some(32_768);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|e| failure(&e.to_string()))?;
        let w = u32::try_from(width)
            .ok()
            .filter(|&v| v > 0)
            .unwrap_or(image.width());
        let h = u32::try_from(height)
            .ok()
            .filter(|&v| v > 0)
            .unwrap_or(image.height());
        Ok((image.thumbnail(256, 256), w, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires libmpv and MAGNET_MPV_TEST_VIDEO"]
    fn extract_real_video() {
        let video =
            PathBuf::from(std::env::var_os("MAGNET_MPV_TEST_VIDEO").expect("test video path"));
        let cache =
            TempDir(std::env::temp_dir().join(format!("magnet-mpv-test-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&cache.0).unwrap();
        let (image, width, height) = extract(&video, &cache.0, &AtomicBool::new(false), true).unwrap();
        assert!(width > 0 && height > 0);
        assert!(image.width() > 0 && image.height() > 0);
        assert!(image.width() <= 256 && image.height() <= 256);
    }
}
