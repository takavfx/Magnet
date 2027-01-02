/// An error returned by a [`Player`](crate::Player) or its constructor.
///
/// Never contains the address of a source.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// libmpv was not found in any of the [search locations](crate#libmpv).
    #[error(
        "libmpv was not found (tried {}). Install mpv, \
         or set GPUI_MPV_LIBMPV to the library's path.",
        .tried.join(", ")
    )]
    LibmpvNotFound {
        /// The names and paths that were tried.
        tried: Vec<String>,
    },
    /// The installed libmpv version is unsupported.
    #[error(
        "unsupported libmpv ({found}): mpv 0.40 or later is required, or 0.42 or later on Windows"
    )]
    LibmpvUnsupported {
        /// The reason, such as its version.
        found: String,
    },
    /// The window does not support native video surfaces, for example on X11.
    #[error("the window does not support video: {0}")]
    UnsupportedWindow(&'static str),
    /// A path, URL or command contains a NUL byte, or on Windows is not valid
    /// Unicode.
    #[error("the text contains a NUL byte or is not valid Unicode")]
    InvalidText,
    /// The player's window has closed.
    #[error("the player has shut down")]
    Closed,
    /// The player encountered an unrecoverable error, also reported by
    /// [`PlayerEvent::Crashed`](crate::PlayerEvent::Crashed). Create a new
    /// player to continue.
    #[error("the player has crashed: {0}")]
    Crashed(PlaybackError),
    /// An HTTP header has an invalid name or value. Names must not be empty or
    /// contain colons, commas or backslashes. Neither names nor values may
    /// contain control characters, and values must not end with a backslash.
    #[error("an HTTP header is not valid")]
    InvalidHeader,
    /// An unexpected system or mpv error.
    #[error("{0}")]
    Other(String),
}

/// A result with this library's [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Recovers the original error without exposing `anyhow` in the public API.
    pub(crate) fn from_internal(error: anyhow::Error) -> Self {
        error
            .downcast()
            .unwrap_or_else(|error| Self::Other(format!("{error:#}")))
    }
}

/// Discards the original input, because it may contain sensitive data.
impl From<std::ffi::NulError> for Error {
    fn from(_: std::ffi::NulError) -> Self {
        Self::InvalidText
    }
}

/// The reason that playback failed.
///
/// Never contains the address of the source.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PlaybackError {
    /// The source is missing, inaccessible or unavailable from the server.
    #[error("the source could not be opened")]
    Unreadable,
    /// The media format is not recognised.
    #[error("the media format is not recognised")]
    UnknownFormat,
    /// The source contains no playable audio or video.
    #[error("the source contains no playable audio or video")]
    NothingToPlay,
    /// The native video surface failed and can no longer display video.
    #[error("the video surface failed: {0}")]
    Surface(String),
    /// Another playback error reported by mpv.
    #[error("{0}")]
    Other(String),
}
