use crate::{
    Error, Result,
    settings::{Setting, Value},
};
use std::{
    ffi::{CString, OsStr, OsString},
    fmt,
    sync::atomic::{AtomicU64, Ordering},
};

/// Identifies a specific source load.
///
/// Each call to [`Player::load`](crate::Player::load) returns a unique ID, even
/// when loading the same address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceId(pub(crate) u64);

impl SourceId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// A media source and its playback options.
///
/// ```
/// # use gpui_mpv::{Source, settings::AUDIO_DELAY};
/// # let (url, token) = ("", "");
/// Source::new(url)
///     .start(754.)
///     .header("Authorization", format!("Bearer {token}"))
///     .with(AUDIO_DELAY, 0.2);
/// ```
///
/// gpui-mpv never logs the address and headers, and omits them from `Debug`
/// output. mpv writes them to its `log-file`, if you set that.
#[derive(Clone, PartialEq)]
pub struct Source {
    pub(crate) address: OsString,
    pub(crate) headers: Vec<(String, String)>,
    settings: Vec<(String, String)>,
}

impl Source {
    /// Creates a source from a file path or URL.
    pub fn new(address: impl Into<OsString>) -> Self {
        Self {
            address: address.into(),
            headers: Vec::new(),
            settings: Vec::new(),
        }
    }

    /// Sets the start position in seconds.
    pub fn start(mut self, position: f64) -> Self {
        self.settings
            .push(("start".into(), format!("{position:.3}")));
        self
    }

    /// Adds an HTTP header to every request for this source.
    ///
    /// **HTTP headers are also forwarded to redirect destinations.** Send
    /// credentials only when you trust the server and its redirect
    /// destinations.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Applies a setting to this source only. The previous value is restored
    /// after playback.
    ///
    /// If mpv rejects the value, playback continues without the setting.
    pub fn with<T: Value>(mut self, setting: Setting<T>, value: impl Into<T>) -> Self {
        self.settings.push(setting.assign(value));
        self
    }

    /// The options in the form that mpv's `loadfile` takes.
    pub(crate) fn options(&self) -> Result<String> {
        let mut headers = Vec::new();
        for (name, value) in &self.headers {
            // A line break would add a header of its own. mpv can't take a
            // backslash at the end, as it would join this header to the next.
            let is_valid = !name.is_empty()
                && !name.contains([':', ',', '\\'])
                && !value.ends_with('\\')
                && !(name.chars().chain(value.chars())).any(|c| c.is_control());
            if !is_valid {
                return Err(Error::InvalidHeader);
            }
            headers.push(format!("{name}: {value}").replace(',', "\\,"));
        }
        let mut options = self.settings.clone();
        if !headers.is_empty() {
            options.push(("http-header-fields".into(), headers.join(",")));
        }
        // `%length%` keeps mpv from looking for a separator in the value.
        let options = options
            .iter()
            .map(|(name, value)| format!("{name}=%{}%{value}", value.len()));
        Ok(options.collect::<Vec<_>>().join(","))
    }
}

/// A path or URL as mpv takes it.
pub(crate) fn address(address: &OsStr) -> Result<CString> {
    #[cfg(unix)]
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(address);
    #[cfg(not(unix))]
    let bytes = address.to_str().ok_or(Error::InvalidText)?;
    Ok(CString::new(bytes)?)
}

impl<T: Into<OsString>> From<T> for Source {
    fn from(address: T) -> Self {
        Self::new(address)
    }
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Source").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AUDIO_DELAY;

    #[test]
    fn options_are_quoted() {
        let source = Source::new("secret")
            .with(AUDIO_DELAY, 0.2)
            .header("Accept", "a, b");
        assert_eq!(
            source.options().unwrap(),
            r"audio-delay=%3%0.2,http-header-fields=%13%Accept: a\, b"
        );
        assert!(!format!("{source:?}").contains("secret"));
    }

    #[test]
    fn headers_cannot_smuggle_in_others() {
        for (name, value) in [
            ("A", "b\r\nC: d"),
            ("A: b\nC", "d"),
            ("", "b"),
            ("A", "b\\"),
        ] {
            let source = Source::new("").header(name, value);
            assert!(matches!(source.options(), Err(Error::InvalidHeader)));
        }
    }
}
