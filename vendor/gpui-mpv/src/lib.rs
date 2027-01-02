//! A video player for [gpui](https://github.com/zed-industries/gpui) apps.
//! libmpv draws on a native surface below gpui's content, and the app puts its
//! own controls on top.
//!
//! [`Player`] manages playback. [`VideoView`] displays the video and any
//! controls or overlays you add.
//!
//! ```no_run
//! use gpui_mpv::{Player, VideoView, gpui};
//! use gpui::{Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div};
//!
//! struct Cinema {
//!     player: Entity<Player>,
//! }
//!
//! impl Cinema {
//!     fn new(window: &mut Window, cx: &mut Context<Self>) -> gpui_mpv::Result<Self> {
//!         let player = Player::open(window, cx)?;
//!         player.read(cx).load("film.mkv")?;
//!         Ok(Self { player })
//!     }
//! }
//!
//! impl Render for Cinema {
//!     fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
//!         let position = self.player.read(cx).state().position.unwrap_or(0.);
//!         VideoView::new(&self.player)
//!             .child(div().absolute().bottom_4().child(format!("{position:.0} s")))
//!     }
//! }
//! ```
//!
//! # libmpv
//!
//! gpui-mpv requires libmpv from mpv 0.40 or later, or 0.42 or later on
//! Windows. The library is loaded at runtime when a player opens, from the first of
//! these that is set:
//!
//! 1. The path in the environment variable `GPUI_MPV_LIBMPV`.
//! 2. The path given to [`PlayerOptions::libmpv`].
//!
//! Opening a player fails if there is no usable library at that path. If neither
//! is set, these places are searched in order:
//!
//! 1. A bundled copy of libmpv. On Windows, place `libmpv-2.dll` next to the
//!    executable. On macOS, place `libmpv.2.dylib` in `Contents/Frameworks`. On
//!    Linux, place `libmpv.so.2` in `lib` or `../lib` relative to the executable.
//! 2. The system library search path, followed by Homebrew's library
//!    directories on macOS.
//!
//! ## Bundling libmpv
//!
//! - Include libmpv's dependencies, including the required FFmpeg libraries. On
//!   Linux and macOS, configure a relative runtime search path using `$ORIGIN` or
//!   `@loader_path`. On Linux, you can also use the distribution's mpv package or
//!   distribute your app as a Flatpak.
//! - On macOS, sign libmpv and its dependencies along with the app. With the
//!   hardened runtime, macOS otherwise refuses to load them.
//! - **Check the licences of the libraries you distribute.** The terms of mpv and
//!   FFmpeg depend on their build configurations. Review the applicable GPL or
//!   LGPL requirements before distribution. An LGPL build of mpv requires
//!   `-Dgpl=false` and an FFmpeg build without GPL components.
//!
//! mpv's own configuration, scripts and yt-dlp support are disabled. Its log
//! can name what is played, so it isn't forwarded. To write it to a file, give
//! mpv's `log-file` option to [`PlayerOptions::with`]:
//!
//! ```
//! # use gpui_mpv::{PlayerOptions, settings::Setting};
//! # fn example(path: &str) {
//! const LOG_FILE: Setting<String> = Setting::new("log-file");
//! let options = PlayerOptions::new().with(LOG_FILE, path);
//! # }
//! ```
//!
//! **That file contains the addresses and HTTP headers of sources, including
//! any tokens and passwords in them.**
//!
//! # Examples
//!
//! Resume playback from a server that requires an authentication token:
//!
//! ```no_run
//! # use gpui_mpv::{Player, Source};
//! # fn example(player: &Player, url: &str, token: &str) -> gpui_mpv::Result<()> {
//! let source = Source::new(url)
//!     .start(754.)
//!     .header("Authorization", format!("Bearer {token}"));
//! player.load(source)?;
//! # Ok(())
//! # }
//! ```
//!
//! Load the next video when playback ends:
//!
//! ```no_run
//! # use gpui_mpv::{Player, PlayerEvent, gpui::*};
//! # fn example(player: &Entity<Player>, cx: &mut App) {
//! cx.subscribe(player, |player, event, cx| match event {
//!     PlayerEvent::Ended { .. } => {
//!         player.read(cx).load("next.mkv").ok();
//!     }
//!     PlayerEvent::Failed { error, .. } => eprintln!("Playback failed: {error}"),
//!     _ => {}
//! })
//! .detach();
//! # }
//! ```
//!
//! Populate a subtitle menu and select a track:
//!
//! ```no_run
//! # use gpui_mpv::{Player, TrackKind};
//! # fn example(player: &Player) {
//! for track in player.state().tracks_of(TrackKind::Subtitle) {
//!     println!("{track}{}", if track.selected { " ✓" } else { "" });
//! }
//! if let Some(track) = player.state().tracks_of(TrackKind::Subtitle).next() {
//!     player.select_track(track);
//! }
//! player.deselect_track(TrackKind::Subtitle);
//! # }
//! ```
//!
//! Change mpv's options during playback, with [`settings`]:
//!
//! ```no_run
//! # use gpui_mpv::{Player, settings::*};
//! # fn example(player: &Player) {
//! player.adjust(SUBTITLE_DELAY, 0.1);
//! player.set(SUBTITLE_SCALE, 1.5);
//! player.toggle(SUBTITLE_VISIBLE);
//! # }
//! ```
//!
//! Use [`Player::command`] to run mpv commands that have no dedicated method.
//!
//! # HDR
//!
//! An HDR video is shown in HDR while the display is in HDR mode, with highlights
//! adapted to the display's brightness. On any other display, it is converted to
//! SDR. [`Diagnostics::hdr`] tells which one applies, and [`Player::set_hdr`] or
//! [`PlayerOptions::hdr`] turns HDR off.
//!
//! On Linux, HDR also needs:
//!
//! - a compositor with `wp_color_manager_v1` that supports parametric image
//!   descriptions, PQ and BT.2020
//! - a graphics driver with `EGL_KHR_no_config_context` and an opaque 10-bit
//!   format, or a 16-bit float format with `EGL_EXT_present_opaque`
//!
//! # Window and overlay requirements
//!
//! - Leave the background behind the video transparent, including the window
//!   background. On Linux, an opaque background hides the video. Unpainted areas
//!   expose the desktop.
//! - Windows requires gpui-fast. Import [`gpui`](mod@crate::gpui) from this crate
//!   to use the appropriate implementation on each platform. On Windows, only
//!   deferred content appears above the video. [`VideoView`] defers its children
//!   automatically.
//! - Set `inactive_frame_interval: None` in the window's options to keep controls
//!   smooth while the window is unfocused.
//!
//! # With GPUI Kit
//!
//! [GPUI Kit](https://github.com/longbridge/gpui-kit) 1.2 uses the same gpui. It
//! needs its `gpui-fast` feature on Windows, and only there:
//!
//! ```toml
//! [target.'cfg(not(target_os = "windows"))'.dependencies]
//! gpui-kit = "1.2"
//!
//! [target.'cfg(target_os = "windows")'.dependencies]
//! gpui-kit = { version = "1.2", default-features = false, features = ["gpui-fast", "component", "assets"] }
//! ```
//!
//! Its `Root` paints a background over the whole window. Open the window with
//! `cx.open_window` instead of `gpui_kit::open_window`, and give `Root` a
//! transparent one: `Root::new(view, window, cx).bg(transparent_black())`.
//!
//! On Windows, GPUI Kit sheets appear behind the video. Omit the [`VideoView`]
//! while an overlapping sheet is open. Dialogs are unaffected.
//!
//! # Known limits
//!
//! - Linux needs a Wayland compositor with `wl_compositor` 4 or later,
//!   `wl_subcompositor`, `wp_viewporter` and `wp_presentation`. X11 is not
//!   supported. The display is kept on only if the compositor has
//!   `zwp_idle_inhibit_manager_v1`.
//! - On Windows, a scrolling parent doesn't crop the video.
//! - On macOS, the picture briefly stops while the window enters or leaves
//!   fullscreen.

#![warn(
    missing_docs,
    clippy::allow_attributes,
    clippy::missing_errors_doc,
    clippy::undocumented_unsafe_blocks
)]
#![cfg_attr(not(test), warn(clippy::unwrap_used))]

/// The gpui that this library uses, which is gpui-fast on Windows.
#[cfg(target_os = "windows")]
pub extern crate gpui_fast as gpui;
/// The gpui that this library uses, which is gpui-fast on Windows.
#[cfg(not(target_os = "windows"))]
pub use ::gpui;

mod error;
mod mpv;
mod player;
pub mod settings;
mod source;
mod state;
mod surface;
#[cfg(test)]
mod tests;
mod view;

pub use error::{Error, PlaybackError, Result};
pub use player::{Player, PlayerEvent, PlayerOptions, Watch};
pub use source::{Source, SourceId};
pub use state::{Diagnostics, PlaybackState, PresentationStats, Track, TrackKind};
pub use view::VideoView;
