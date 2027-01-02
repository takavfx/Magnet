use crate::{
    Error, PlaybackError, PlaybackState, PresentationStats, Result, Source, SourceId, Track,
    TrackKind,
    gpui::{
        AnyElement, App, AppContext as _, Context, Entity, EntityId, EventEmitter, IntoElement,
        Subscription, Task, Window,
    },
    mpv::engine::{Engine, Link},
    settings::{Number, Property, Setting, Value},
    surface::Surface,
};
use std::{ffi::OsStr, fmt, path::PathBuf, sync::Arc, time::Duration};

pub(crate) const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

/// Plays one video at a time in a window. [`VideoView`](crate::VideoView) shows it.
///
/// Views that read the [`state`](Self::state) while rendering are rendered
/// again when it changes. Subscribe to the player to receive [`PlayerEvent`]s.
///
/// The player asks the system to keep the display on while a video plays.
///
/// Playback commands are asynchronous. Failures are reported through
/// [`PlayerEvent`]. Dropping the player or closing its window stops playback.
pub struct Player {
    pub(crate) link: Link,
    state: Arc<PlaybackState>,
    shows_through_window: bool,
    /// `None` once playback has been shut down.
    playback: Option<Playback>,
    _refresh: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// Startup options for a [`Player`].
#[derive(Clone, Default)]
pub struct PlayerOptions {
    settings: Vec<(String, String)>,
    no_hdr: bool,
    libmpv: Option<PathBuf>,
}

impl PlayerOptions {
    /// Creates options with the default playback settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Specifies a custom libmpv path outside the [default search
    /// locations](crate#libmpv). The `GPUI_MPV_LIBMPV` environment variable
    /// takes precedence.
    pub fn libmpv(mut self, path: impl Into<PathBuf>) -> Self {
        self.libmpv = Some(path.into());
        self
    }

    /// Whether HDR videos are shown in HDR on a display that is in HDR mode. On by
    /// default. See [`Player::set_hdr`].
    pub fn hdr(mut self, allowed: bool) -> Self {
        self.no_hdr = !allowed;
        self
    }

    /// Adds a startup setting. [`Player::open_with`] returns an error if mpv
    /// rejects it.
    pub fn with<T: Value>(mut self, setting: Setting<T>, value: impl Into<T>) -> Self {
        self.settings.push(setting.assign(value));
        self
    }
}

/// A discrete playback event. See [`PlaybackState`] for the current state.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayerEvent {
    /// A source has loaded. Sent for each entry of a playlist.
    ///
    /// [`Player::state`] is at least as new as the event, so it has the tracks
    /// unless playback has already moved on.
    Loaded {
        /// What [`Player::load`] returned.
        id: SourceId,
    },
    /// Playback has reached the end of the source, or of the last entry of a
    /// playlist.
    Ended {
        /// What [`Player::load`] returned.
        id: SourceId,
    },
    /// Playback failed before the source reached its end. For a playlist, sent
    /// only when playback stops at an entry that cannot be played. Earlier ones
    /// are skipped.
    Failed {
        /// What [`Player::load`] returned.
        id: SourceId,
        /// The same as in [`PlaybackState::error`].
        error: PlaybackError,
    },
    /// The player encountered an unrecoverable error. Create a new player to
    /// resume playback.
    Crashed(PlaybackError),
    /// mpv rejected a command, for example because a value was out of range or
    /// a subtitle file was missing.
    CommandFailed {
        /// The mpv command, such as `set sub-scale` or `sub-add`. Values and
        /// file names are omitted, as they may be sensitive.
        command: String,
        /// The error message returned by mpv.
        error: String,
    },
}

impl EventEmitter<PlayerEvent> for Player {}

/// A subscription to an mpv property, created by [`Player::watch`].
#[must_use = "the value is only kept up to date while this lives"]
pub struct Watch<T: Value> {
    link: Link,
    property: Property<T>,
}

impl<T: Value> Drop for Watch<T> {
    fn drop(&mut self) {
        self.link.unwatch(self.property.name());
    }
}

impl<T: Value> fmt::Debug for Watch<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Watch").field(&self.property.name()).finish()
    }
}

struct Playback {
    engine: Engine,
    surface: Surface,
}

impl Player {
    /// Opens a player with the default settings in a window.
    ///
    /// On Linux, this makes the window's background transparent, because the
    /// video is displayed below the window. Unpainted areas expose the desktop.
    ///
    /// # Errors
    ///
    /// Fails if libmpv is missing or unsupported, or if the window does not
    /// support native video surfaces.
    pub fn open(window: &mut Window, cx: &mut App) -> Result<Entity<Self>> {
        Self::open_with(PlayerOptions::new(), window, cx)
    }

    /// Opens a player with custom settings.
    ///
    /// # Errors
    ///
    /// Fails like [`open`](Self::open), and if mpv rejects a setting.
    pub fn open_with(
        options: PlayerOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Entity<Self>> {
        let engine = Engine::new(&options.settings, options.libmpv.as_deref())
            .map_err(Error::from_internal)?;
        let link = engine.link().clone();
        link.allow_hdr(!options.no_hdr);
        let surface = match Surface::attach(link.clone(), window, cx) {
            Ok(surface) => surface,
            Err(error) => {
                engine.shut_down(SHUTDOWN_TIMEOUT);
                return Err(Error::from_internal(error));
            }
        };
        let window = window.window_handle().window_id();
        let changes = link.clone();
        Ok(cx.new(|cx| Self {
            link,
            state: Arc::default(),
            shows_through_window: false,
            playback: Some(Playback { engine, surface }),
            _refresh: cx.spawn(async move |this, cx| {
                loop {
                    changes.changed().await;
                    // Each event has an update of its own. A subscriber can load
                    // another source, which makes the events after that obsolete.
                    loop {
                        match this.update(cx, Self::deliver) {
                            Ok(true) => {}
                            Ok(false) => break,
                            Err(_) => return,
                        }
                    }
                }
            }),
            _subscriptions: [
                cx.on_app_quit(|this, _| {
                    this.shut_down();
                    async {}
                }),
                // The last moment before gpui destroys the native window, which
                // the surface must not outlive. `on_app_quit` comes later.
                (**cx).on_window_closed({
                    let this = cx.weak_entity();
                    move |cx, closed| {
                        if closed == window {
                            this.update(cx, |this, _| this.shut_down()).ok();
                        }
                    }
                }),
            ],
        }))
    }

    /// Emits the next event, if any, along with a state that is at least as new.
    pub(crate) fn deliver(&mut self, cx: &mut Context<Self>) -> bool {
        // Subscribers run after this update, and before the views that the state
        // notifies.
        let event = self.link.next_event().map(|event| cx.emit(event));
        self.refresh(cx);
        event.is_some()
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.link.state();
        if let Some(playback) = &mut self.playback
            && state.shows_motion() != self.state.shows_motion()
        {
            playback.surface.keep_awake(state.shows_motion());
        }
        let shows_through_window = self
            .playback
            .as_ref()
            .is_some_and(|playback| playback.surface.shows_through_window());
        if !Arc::ptr_eq(&state, &self.state) || shows_through_window != self.shows_through_window {
            self.state = state;
            self.shows_through_window = shows_through_window;
            cx.notify();
        }
    }

    fn shut_down(&mut self) {
        let Some(Playback { engine, surface }) = self.playback.take() else {
            return;
        };
        self.shows_through_window = false;
        // mpv requires its render context to be freed before the core.
        if let Err(surface) = surface.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("the video surface did not stop in time");
            engine.shut_down_after(surface);
        } else if !engine.shut_down(SHUTDOWN_TIMEOUT) {
            log::error!("mpv did not stop in time");
        } else {
            log::debug!("mpv stopped");
        }
    }

    /// Loads a file or URL, replacing the current source. A paused player
    /// remains paused.
    ///
    /// Accepts a path, a URL, or a [`Source`] for more control. Failures that
    /// occur while loading, such as a missing file, are reported through
    /// [`PlayerEvent::Failed`] and [`PlaybackState::error`].
    ///
    /// Events for this source carry the returned [`SourceId`]. Replacing the
    /// source suppresses its remaining events.
    ///
    /// # Errors
    ///
    /// Fails if the address or a header is invalid, or if the player has closed
    /// or crashed.
    pub fn load(&self, source: impl Into<Source>) -> Result<SourceId> {
        self.check_open()?;
        self.link.load(&source.into())
    }

    /// Unloads the source, leaving the view black. Another source can be loaded
    /// afterwards.
    pub fn stop(&self) {
        self.link.stop();
    }

    /// Adds and selects a subtitle track from a file or URL. The track appears
    /// in [`PlaybackState::tracks`].
    ///
    /// Can be called immediately after [`load`](Self::load). Failures are
    /// reported through [`PlayerEvent::CommandFailed`].
    ///
    /// # Errors
    ///
    /// Fails if the address is invalid, or if the player has closed or crashed.
    pub fn add_subtitle(&self, source: impl AsRef<OsStr>) -> Result<()> {
        self.check_open()?;
        self.link.add_subtitle(source.as_ref())
    }

    fn check_open(&self) -> Result<()> {
        if self.playback.is_none() {
            return Err(Error::Closed);
        }
        self.link.crash().map_or(Ok(()), |e| Err(Error::Crashed(e)))
    }

    /// The current playback state. A view that reads this while rendering is
    /// rendered again when it changes.
    pub fn state(&self) -> &PlaybackState {
        &self.state
    }

    /// Resumes playback. New sources start automatically unless the player is
    /// paused.
    pub fn play(&self) {
        self.link.set("pause", "no");
    }

    /// Pauses playback and allows the display to turn off. The current frame
    /// remains visible.
    pub fn pause(&self) {
        self.link.set("pause", "yes");
    }

    /// Toggles between playing and paused.
    pub fn toggle_pause(&self) {
        self.command(&["cycle", "pause"]).ok();
    }

    /// Seeks to a position in seconds. Negative values seek to the start.
    pub fn seek_to(&self, position: f64) {
        // mpv would count it from the end.
        let position = if position < 0. { 0. } else { position };
        self.command(&["seek", &format!("{position:.3}"), "absolute+exact"])
            .ok();
    }

    /// Seeks relative to the current position, in seconds. Negative values seek
    /// backwards.
    pub fn seek_by(&self, offset: f64) {
        self.command(&["seek", &format!("{offset:.3}"), "relative+exact"])
            .ok();
    }

    /// Sets the playback speed. 1 is the normal speed. The audio pitch is
    /// preserved.
    pub fn set_speed(&self, speed: f64) {
        self.link.set("speed", &speed.to_string());
    }

    /// Sets the volume in percent. 100 is the source's original volume.
    pub fn set_volume_percent(&self, percent: f64) {
        self.link.set("volume", &percent.to_string());
    }

    /// Mutes or unmutes the audio without changing the volume.
    pub fn set_muted(&self, muted: bool) {
        self.link.set("mute", if muted { "yes" } else { "no" });
    }

    /// Allows or prevents HDR output. Without it, HDR videos are converted to SDR.
    ///
    /// [`Diagnostics::hdr`](crate::Diagnostics::hdr) tells whether a video is
    /// shown in HDR.
    pub fn set_hdr(&self, allowed: bool) {
        self.link.allow_hdr(allowed);
    }

    /// Seeks to a fraction of the duration, from 0 to 1. Has no effect while
    /// the duration is unknown.
    pub fn seek_to_progress(&self, progress: f64) {
        if let Some(duration) = self.state.duration {
            self.seek_to(progress.clamp(0., 1.) * duration);
        }
    }

    /// Seeks to a chapter, counted from 0. See
    /// [`CHAPTER`](crate::settings::CHAPTER) for the current one.
    pub fn seek_to_chapter(&self, chapter: i64) {
        self.link.set("chapter", &chapter.to_string());
    }

    /// Selects a track, replacing the current selection of the same kind.
    pub fn select_track(&self, track: &Track) {
        self.link.select_track(track.kind, Some(track.id));
    }

    /// Deselects the current track of the specified kind, for example to
    /// disable subtitles.
    pub fn deselect_track(&self, kind: TrackKind) {
        self.link.select_track(kind, None);
    }

    /// Changes one of mpv's [`settings`](crate::settings). The value also
    /// applies to later sources, except for audio and subtitle delays, and for
    /// settings that the current source overrides with [`Source::with`].
    pub fn set<T: Value>(&self, setting: Setting<T>, value: impl Into<T>) {
        let (name, value) = setting.assign(value);
        self.link.set(&name, &value);
    }

    /// Changes a numeric setting by a relative amount, clamped to its valid
    /// range.
    pub fn adjust<T: Number>(&self, setting: Setting<T>, by: impl Into<T>) {
        let (name, by) = setting.assign(by);
        self.link.change("add", &name, &by);
    }

    /// Toggles a boolean setting.
    pub fn toggle(&self, setting: Setting<bool>) {
        self.link.change("cycle", setting.name(), "up");
    }

    /// Subscribes to an mpv [setting or property](crate::settings) for the
    /// lifetime of the returned [`Watch`]. Read its value with
    /// [`get`](Self::get).
    ///
    /// ```no_run
    /// # use gpui_mpv::{Player, Watch, settings::SUBTITLE_DELAY};
    /// # fn example(player: &Player) {
    /// // Keep it in your view.
    /// let delay: Watch<f64> = player.watch(SUBTITLE_DELAY);
    /// // In `render`.
    /// let seconds: Option<f64> = player.get(&delay);
    /// # }
    /// ```
    pub fn watch<T: Value>(&self, property: impl Into<Property<T>>) -> Watch<T> {
        let property = property.into();
        self.link.watch(property.name());
        Watch {
            link: self.link.clone(),
            property,
        }
    }

    /// Returns the latest value of a watched setting or property. A view that
    /// reads this while rendering is rendered again when it changes.
    ///
    /// Returns `None` until the first value arrives, and while the value is
    /// unavailable. A property of the source, such as its chapter, is unavailable
    /// while no source is loaded.
    pub fn get<T: Value>(&self, watch: &Watch<T>) -> Option<T> {
        let value = self.state.watched.0.get(watch.property.name())?;
        value.as_deref().and_then(T::from_mpv)
    }

    /// Runs an [mpv
    /// command](https://mpv.io/manual/stable/#list-of-input-commands) directly,
    /// such as `["frame-step"]`.
    ///
    /// Failures are reported through [`PlayerEvent::CommandFailed`].
    ///
    /// **Commands are passed directly to mpv and can bypass player state
    /// management.** Use [`load`](Self::load) to open sources, because
    /// `loadfile` bypasses source events. The `quit` command permanently shuts
    /// down the player.
    ///
    /// # Errors
    ///
    /// Fails if an argument contains a NUL byte, or if the player has closed or
    /// crashed.
    pub fn command(&self, args: &[&str]) -> Result<()> {
        self.check_open()?;
        self.link.command(args).map_err(Error::from)
    }

    /// Frame presentation statistics.
    pub fn presentation_stats(&self) -> PresentationStats {
        self.playback
            .as_ref()
            .map(|playback| playback.surface.stats())
            .unwrap_or_default()
    }

    /// Resets the timing measurements in [`PresentationStats`] without
    /// resetting the frame counters.
    pub fn reset_presentation_timing(&self) {
        if let Some(playback) = &self.playback {
            playback.surface.reset_timing();
        }
    }

    #[cfg(test)]
    pub(crate) fn surface(&self) -> &Surface {
        &self.playback.as_ref().unwrap().surface
    }

    pub(crate) fn surface_element(&self, id: EntityId) -> Option<AnyElement> {
        let playback = self.playback.as_ref()?;
        Some(playback.surface.element(id).into_any_element())
    }

    pub(crate) fn shows_through_window(&self) -> bool {
        self.shows_through_window
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shut_down();
    }
}
