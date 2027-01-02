//! What mpv says about playback, as plain values.

use crate::{PlaybackError, SourceId};
use std::{collections::BTreeMap, fmt};

/// A snapshot of the playback state.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct PlaybackState {
    /// The current source. `None` before the first load and after
    /// [`Player::stop`](crate::Player::stop).
    ///
    /// Immediately after [`Player::load`](crate::Player::load), this may still
    /// identify the previous source.
    pub source: Option<SourceId>,
    /// The playback position in seconds. After an error, the last known
    /// position.
    pub position: Option<f64>,
    /// The duration in seconds. `None` for live streams and before the source
    /// has loaded.
    pub duration: Option<f64>,
    /// The position in seconds up to which the source is buffered.
    pub buffered_to: Option<f64>,
    /// Whether playback is paused. Loading another source does not change this.
    pub paused: bool,
    /// Whether a source or playlist entry is loading. Its tracks are not
    /// available yet.
    pub loading: bool,
    /// Whether playback is waiting for more data.
    pub buffering: bool,
    /// Whether playback has reached the end of the source or the final playlist
    /// entry. The last frame remains visible unless mpv's `keep-open` option is
    /// disabled.
    pub ended: bool,
    /// The volume in percent. 100 is the source's original volume.
    pub volume_percent: f64,
    /// Whether the audio is muted.
    pub muted: bool,
    /// The playback speed. 1 is the normal speed.
    pub speed: f64,
    /// The tracks of the source. Empty until it has loaded.
    pub tracks: Vec<Track>,
    /// The error that stopped playback.
    pub error: Option<PlaybackError>,
    /// Technical details, for example for a statistics overlay.
    pub diagnostics: Diagnostics,
    pub(crate) watched: Watched,
    /// The address of mpv's swapchain.
    #[cfg(target_os = "windows")]
    pub(crate) swapchain: Option<usize>,
}

/// What [`Player::watch`](crate::Player::watch) was asked for, by mpv's names.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Watched(pub BTreeMap<String, Option<String>>);

/// Without the values, as one can be the source.
impl fmt::Debug for Watched {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Default for PlaybackState {
    fn default() -> Self {
        Self {
            source: None,
            position: None,
            duration: None,
            buffered_to: None,
            paused: false,
            loading: false,
            buffering: false,
            ended: false,
            volume_percent: 100.,
            muted: false,
            speed: 1.,
            tracks: Vec::new(),
            error: None,
            diagnostics: Diagnostics::default(),
            watched: Watched::default(),
            #[cfg(target_os = "windows")]
            swapchain: None,
        }
    }
}

impl PlaybackState {
    /// The position as a fraction of the duration, from 0 to 1. `None` when
    /// either is unknown.
    pub fn progress(&self) -> Option<f64> {
        let duration = self.duration.filter(|&duration| duration > 0.)?;
        Some((self.position? / duration).clamp(0., 1.))
    }

    /// The picture is moving, or would be if it weren't waiting for the network.
    pub(crate) fn shows_motion(&self) -> bool {
        self.diagnostics.width.is_some() && !self.paused && !self.ended
    }

    /// Returns the tracks of the specified kind.
    pub fn tracks_of(&self, kind: TrackKind) -> impl Iterator<Item = &Track> + Clone {
        self.tracks.iter().filter(move |track| track.kind == kind)
    }

    /// Returns the selected track of the specified kind, if any.
    pub fn selected_track(&self, kind: TrackKind) -> Option<&Track> {
        self.tracks_of(kind).find(|track| track.selected)
    }
}

/// A video, audio or subtitle track of the source.
///
/// The title is omitted from `Debug` output, because it can contain a file
/// name.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Track {
    /// Unique among the tracks of the same kind.
    pub id: i64,
    /// The kind of track.
    pub kind: TrackKind,
    /// The language reported by the source, typically a code such as `eng`.
    pub language: Option<String>,
    /// The title reported by the source.
    pub title: Option<String>,
    /// Whether this track is selected.
    pub selected: bool,
}

impl fmt::Debug for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Track")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("language", &self.language)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// Formats a readable name, such as `Commentary (eng)`.
impl fmt::Display for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.title, &self.language) {
            (Some(title), Some(language)) => write!(f, "{title} ({language})"),
            (Some(text), None) | (None, Some(text)) => f.write_str(text),
            (None, None) => write!(f, "Track {}", self.id),
        }
    }
}

/// The kind of a [`Track`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TrackKind {
    /// A video track.
    Video,
    /// An audio track.
    Audio,
    /// A subtitle track.
    Subtitle,
}

/// Technical details about the source and mpv. Unavailable values are `None`.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Diagnostics {
    /// The version of the libmpv in use.
    pub mpv_version: Option<String>,
    /// The video's codec, such as `hevc`.
    pub codec: Option<String>,
    /// The width of the video in pixels.
    pub width: Option<u32>,
    /// The height of the video in pixels.
    pub height: Option<u32>,
    /// The frame rate reported by the source.
    pub fps: Option<f64>,
    /// The hardware decoder in use, or `no`.
    pub hwdec: Option<String>,
    /// Frames dropped by mpv after decoding.
    pub vo_drops: u64,
    /// Frames dropped by the decoder.
    pub decoder_drops: u64,
    /// The audio/video offset in seconds. Negative when the video is ahead.
    pub av_offset: Option<f64>,
    /// Whether the video is shown in HDR. An HDR video on any other display is
    /// converted to SDR.
    pub hdr: bool,
}

/// Frame presentation statistics.
///
/// Not available on Windows, where all values are zero.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct PresentationStats {
    /// New frames drawn.
    pub drawn: u64,
    /// New frames skipped because the system did not request a redraw.
    pub skipped: u64,
    /// The longest time between two new frames, including pauses and seeks.
    pub longest_gap: std::time::Duration,
    /// The number of the frame that ended the longest gap, counted from 1.
    pub longest_gap_frame: u64,
    /// The longest time spent drawing and presenting a single frame.
    pub slowest_frame: std::time::Duration,
    /// New frames confirmed as displayed by the compositor. Zero when
    /// presentation feedback is unavailable.
    pub shown: u64,
    /// New frames discarded by the compositor.
    pub discarded: u64,
    /// The longest time on screen between two new frames.
    pub longest_shown_gap: std::time::Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_needs_a_position_and_a_duration() {
        let state = |position, duration| PlaybackState {
            position,
            duration,
            ..Default::default()
        };
        assert_eq!(state(Some(5.), Some(20.)).progress(), Some(0.25));
        assert_eq!(state(Some(21.), Some(20.)).progress(), Some(1.));
        assert_eq!(state(Some(5.), Some(0.)).progress(), None);
        assert_eq!(state(Some(5.), None).progress(), None);
        assert_eq!(state(None, Some(20.)).progress(), None);
    }

    #[test]
    fn tracks_have_a_readable_name() {
        let name = |title: Option<&str>, language: Option<&str>| {
            Track {
                id: 3,
                kind: TrackKind::Audio,
                language: language.map(Into::into),
                title: title.map(Into::into),
                selected: false,
            }
            .to_string()
        };
        assert_eq!(name(Some("Commentary"), Some("eng")), "Commentary (eng)");
        assert_eq!(name(Some("Commentary"), None), "Commentary");
        assert_eq!(name(None, Some("eng")), "eng");
        assert_eq!(name(None, None), "Track 3");
    }
}
