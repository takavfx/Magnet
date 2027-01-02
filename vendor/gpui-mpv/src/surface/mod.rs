//! The native video surface beneath gpui's content. One implementation per OS.
//!
//! Each provides `Surface` with the same functions:
//!
//! - `attach` creates the surface and starts rendering into it.
//! - `element` is the gpui element that the video shows in. The surface follows
//!   it, and hides when a frame doesn't paint it.
//! - `shows_through_window` says whether gpui must leave that area unpainted.
//! - `keep_awake` keeps the display on or lets it turn off. Called on a change.
//! - `stats` says how presentation is going.
//! - `shut_down` stops rendering and frees mpv's render context.

#[cfg(any(test, not(target_os = "macos")))]
mod placement;

/// The brightness of a white window in PQ, in nits. mpv uses the same.
const WHITE: u32 = 203;
/// PQ's own limit, in nits.
const BRIGHTEST: u32 = 10_000;

// Tests use a mock surface. The native one is still compiled.
#[cfg(test)]
mod fake;
#[cfg(test)]
pub use fake::Surface;

#[cfg(target_os = "macos")]
#[cfg_attr(test, expect(dead_code, reason = "tests use the mock surface"))]
mod macos;
#[cfg(all(target_os = "macos", not(test)))]
pub use macos::Surface;

#[cfg(target_os = "linux")]
#[cfg_attr(test, expect(dead_code, reason = "tests use the mock surface"))]
mod linux;
#[cfg(all(target_os = "linux", not(test)))]
pub use linux::Surface;

#[cfg(target_os = "windows")]
#[cfg_attr(test, expect(dead_code, reason = "tests use the mock surface"))]
mod windows;
#[cfg(all(target_os = "windows", not(test)))]
pub use windows::Surface;

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
compile_error!("gpui-mpv supports macOS, Linux and Windows");
