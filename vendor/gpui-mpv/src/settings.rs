//! mpv's options with their types.
//!
//! A [`Setting`] can be applied at startup, to an individual source, or during
//! playback:
//!
//! ```no_run
//! # use gpui_mpv::{Player, PlayerOptions, Source, settings::*, gpui::*};
//! # fn example(window: &mut Window, cx: &mut App) -> gpui_mpv::Result<()> {
//! // At startup.
//! let options = PlayerOptions::new().with(HWDEC, HardwareDecoding::Off);
//! let player = Player::open_with(options, window, cx)?;
//! // For this source only.
//! let source = Source::new("film.mkv").with(DEINTERLACE, Deinterlace::Auto);
//! player.read(cx).load(source)?;
//! # Ok(())
//! # }
//! // During playback, such as when a button is clicked.
//! fn show_subtitles_earlier(player: &Player) {
//!     player.adjust(SUBTITLE_DELAY, -0.1);
//! }
//! ```
//!
//! Common options are predefined. Declare others from [mpv's
//! manual](https://mpv.io/manual/stable/#options):
//!
//! ```
//! use gpui_mpv::settings::Setting;
//! const GAMMA: Setting<f64> = Setting::new("gamma");
//! ```

use std::{borrow::Cow, marker::PhantomData};

/// An mpv option that can be read and changed.
///
/// For custom settings, choose a Rust type that is compatible with the mpv
/// option. A value rejected during playback leaves the setting unchanged
/// and is reported through
/// [`PlayerEvent::CommandFailed`](crate::PlayerEvent::CommandFailed).
///
/// See [`Player::set`](crate::Player::set), [`watch`](crate::Player::watch),
/// [`adjust`](crate::Player::adjust) and [`toggle`](crate::Player::toggle).
#[derive(Clone, Debug)]
pub struct Setting<T> {
    name: Cow<'static, str>,
    value: PhantomData<fn() -> T>,
}

/// A read-only mpv property, observable through
/// [`Player::watch`](crate::Player::watch).
#[derive(Clone, Debug)]
pub struct Property<T> {
    name: Cow<'static, str>,
    value: PhantomData<fn() -> T>,
}

impl<T: Value> Setting<T> {
    /// Declares a setting by its name in mpv's manual.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            value: PhantomData,
        }
    }

    /// Its name in mpv.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn assign(&self, value: impl Into<T>) -> (String, String) {
        (self.name.to_string(), value.into().to_mpv())
    }
}

impl<T: Value> Property<T> {
    /// Declares a property by its name in [mpv's manual](https://mpv.io/manual/stable/#property-list).
    pub const fn new(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            value: PhantomData,
        }
    }

    /// Declares a property whose name is computed, such as
    /// `chapter-list/2/title`.
    pub fn from_name(name: String) -> Self {
        Self {
            name: Cow::Owned(name),
            value: PhantomData,
        }
    }

    /// Its name in mpv.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<T> From<Setting<T>> for Property<T> {
    fn from(setting: Setting<T>) -> Self {
        Self {
            name: setting.name,
            value: PhantomData,
        }
    }
}

/// A type that converts to and from mpv's text values.
pub trait Value: Sized {
    /// Formats the value for mpv.
    fn to_mpv(&self) -> String;
    /// Parses an mpv value. Returns `None` if the text cannot be converted to
    /// this type.
    fn from_mpv(text: &str) -> Option<Self>;
}

/// A numeric [`Value`], supported by [`Player::adjust`](crate::Player::adjust).
pub trait Number: Value {}

macro_rules! number {
    ($($number:ty)*) => {$(
        impl Number for $number {}

        impl Value for $number {
            fn to_mpv(&self) -> String {
                self.to_string()
            }

            fn from_mpv(text: &str) -> Option<Self> {
                text.parse().ok()
            }
        }
    )*};
}
number!(f64 i64);

impl Value for String {
    fn to_mpv(&self) -> String {
        self.clone()
    }

    fn from_mpv(text: &str) -> Option<Self> {
        Some(text.into())
    }
}

/// Declares an enum whose variants each stand for one text of mpv's.
macro_rules! choices {
    ($($(#[$doc:meta])* $name:ident { $($(#[$variant_doc:meta])* $variant:ident = $text:expr,)* })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($(#[$variant_doc])* $variant,)*
        }

        impl Value for $name {
            fn to_mpv(&self) -> String {
                match self {
                    $(Self::$variant => $text.into(),)*
                }
            }

            fn from_mpv(text: &str) -> Option<Self> {
                [$(Self::$variant),*]
                    .into_iter()
                    .find(|choice| choice.to_mpv() == text)
            }
        }
    )*};
}

/// Hardware decoders without copy-back.
pub(crate) const HARDWARE_DECODERS: &str = if cfg!(target_os = "macos") {
    "videotoolbox"
} else if cfg!(target_os = "windows") {
    "d3d11va"
} else {
    "nvdec,vaapi"
};

choices! {
    /// See [`HWDEC`].
    HardwareDecoding {
        /// Hardware decoding when available, with software fallback.
        On = HARDWARE_DECODERS,
        /// Software decoding only.
        Off = "no",
    }

    /// See [`DEINTERLACE`].
    Deinterlace {
        /// Never.
        Off = "no",
        /// For every frame.
        On = "yes",
        /// Only for frames that are marked as interlaced.
        Auto = "auto",
    }
    /// See [`REPEAT`].
    Repeat {
        /// Stops at the end.
        Off = "no",
        /// Repeats indefinitely, without a
        /// [`PlayerEvent::Ended`](crate::PlayerEvent::Ended).
        Forever = "inf",
    }
    /// See [`AUDIO_CHANNELS`].
    AudioChannels {
        /// All of the source's channels, if the device reports support for
        /// them.
        Auto = "auto",
        /// Conservative channel layouts only, which may result in stereo.
        AutoSafe = "auto-safe",
        /// Two channels, downmixed if necessary.
        Stereo = "stereo",
    }
    /// See [`SUBTITLE_STYLE`].
    SubtitleStyle {
        /// The source's styling. [`SUBTITLE_SCALE`] has no effect.
        Original = "no",
        /// The source's styling, scaled by [`SUBTITLE_SCALE`].
        Scaled = "scale",
        /// The player's styling, overriding the source's.
        Forced = "force",
        /// Plain text.
        Stripped = "strip",
    }
}

impl Value for bool {
    fn to_mpv(&self) -> String {
        if *self { "yes" } else { "no" }.into()
    }

    fn from_mpv(text: &str) -> Option<Self> {
        match text {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }
}

/// Audio delay in seconds. Positive values delay the audio. A change during
/// playback is undone when mpv unloads the file.
pub const AUDIO_DELAY: Setting<f64> = Setting::new("audio-delay");
/// The audio channel layout.
pub const AUDIO_CHANNELS: Setting<AudioChannels> = Setting::new("audio-channels");
/// The app's name in the system's volume mixer. Set it in
/// [`PlayerOptions`](crate::PlayerOptions).
pub const MIXER_NAME: Setting<String> = Setting::new("audio-client-name");

/// Subtitle delay in seconds. Positive values delay subtitles. A change during
/// playback is undone when mpv unloads the file.
pub const SUBTITLE_DELAY: Setting<f64> = Setting::new("sub-delay");
/// Subtitle size factor. 1 is the normal size.
pub const SUBTITLE_SCALE: Setting<f64> = Setting::new("sub-scale");
/// Vertical subtitle position, from 0 (top) to 150. 100 is the default.
pub const SUBTITLE_POSITION: Setting<f64> = Setting::new("sub-pos");
/// Whether subtitles are visible. The track remains selected.
pub const SUBTITLE_VISIBLE: Setting<bool> = Setting::new("sub-visibility");
/// How the styling of ASS subtitles is applied.
pub const SUBTITLE_STYLE: Setting<SubtitleStyle> = Setting::new("sub-ass-override");

/// Whether the graphics hardware decodes the video. On by default.
pub const HWDEC: Setting<HardwareDecoding> = Setting::new("hwdec");
/// Deinterlacing, for interlaced video.
pub const DEINTERLACE: Setting<Deinterlace> = Setting::new("deinterlace");
/// How far to zoom in to crop black bars, from 0 to 1.
pub const CROP_BARS: Setting<f64> = Setting::new("panscan");
/// Brightness, from -100 to 100.
pub const BRIGHTNESS: Setting<f64> = Setting::new("brightness");
/// Contrast, from -100 to 100.
pub const CONTRAST: Setting<f64> = Setting::new("contrast");

/// Whether to repeat the source.
pub const REPEAT: Setting<Repeat> = Setting::new("loop-file");
/// The current chapter, counted from 0. Change it with
/// [`Player::seek_to_chapter`](crate::Player::seek_to_chapter).
pub const CHAPTER: Property<i64> = Property::new("chapter");
/// The number of chapters.
pub const CHAPTER_COUNT: Property<i64> = Property::new("chapters");
/// The source's title, or its file name if it has none.
pub const MEDIA_TITLE: Property<String> = Property::new("media-title");
/// Video bitrate in bits per second.
pub const VIDEO_BITRATE: Property<i64> = Property::new("video-bitrate");
/// Audio bitrate in bits per second.
pub const AUDIO_BITRATE: Property<i64> = Property::new("audio-bitrate");
/// The HTTP user agent.
pub const USER_AGENT: Setting<String> = Setting::new("user-agent");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_way_to_mpv_and_back() {
        fn check<T: Value + PartialEq + std::fmt::Debug>(value: T, text: &str) {
            assert_eq!(value.to_mpv(), text);
            assert_eq!(T::from_mpv(text), Some(value));
        }
        check(-0.25, "-0.25");
        check(true, "yes");
        check(HardwareDecoding::On, HARDWARE_DECODERS);
        check(Repeat::Forever, "inf");
        assert_eq!(bool::from_mpv("maybe"), None);
    }
}
