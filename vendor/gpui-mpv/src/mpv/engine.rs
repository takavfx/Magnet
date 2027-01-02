//! Platform-independent management of mpv options, commands and playback state.
//!
//! One thread makes every ordinary libmpv call. The UI sends it commands and
//! reads the latest state, so a slow libmpv call never blocks gpui.

use super::{
    ffi::{self, Api, Handle},
    lock,
};
use crate::{
    Diagnostics, PlaybackError, PlaybackState, PlayerEvent, Source, SourceId, Track, TrackKind,
    settings::HARDWARE_DECODERS, source::address, state::Watched,
};
use anyhow::{Context as _, Result, anyhow, bail};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::{CStr, CString, NulError, OsStr, c_int},
    future::poll_fn,
    path::Path,
    str::FromStr,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    task::{Poll, Waker},
    thread,
    time::{Duration, Instant},
};

const STATE_INTERVAL: Duration = Duration::from_millis(200);

const OPTIONS: &[(&str, &str)] = &[
    ("hwdec", HARDWARE_DECODERS),
    ("keep-open", "yes"),
    // Or the next source would start paused.
    ("keep-open-pause", "no"),
    ("cache", "yes"),
    ("demuxer-max-bytes", "150MiB"),
    ("network-timeout", "30"),
    ("audio-channels", "auto"),
    ("sub-auto", "no"),
    ("subs-fallback", "no"),
    // They make up for a fault in one source, unlike the volume.
    ("reset-on-next-file", "audio-delay,sub-delay"),
    // The app owns input.
    ("input-default-bindings", "no"),
    ("input-media-keys", "no"),
    ("terminal", "no"),
    // Goes to the system's volume mixer, where any program can read it. By
    // default it has the source's name, or its URL's with the query.
    ("title", "${options/audio-client-name}"),
    // Defaults differ between mpv builds.
    ("tls-verify", "yes"),
    // Neither run nor read the user's own mpv setup.
    // load-scripts=no also disables ytdl; mpv 0.42 removed the ytdl option.
    ("load-scripts", "no"),
    ("config", "no"),
];

/// mpv draws where and when we tell it to.
#[cfg(not(target_os = "windows"))]
const OUTPUT: &[(&str, &str)] = &[
    ("vo", "libmpv"),
    // The default of 50 ms makes the render call block until display time.
    ("video-timing-offset", "0"),
];

/// mpv draws into a swapchain of its own, which has no window.
#[cfg(target_os = "windows")]
const OUTPUT: &[(&str, &str)] = &[
    ("vo", "gpu-next"),
    ("gpu-context", "d3d11"),
    ("d3d11-output-mode", "composition"),
    ("d3d11-composition-size", "1280x720"),
    // Keeps the swapchain for as long as the player lives.
    ("force-window", "yes"),
];

/// The property that selects a track of this kind.
fn selector(kind: TrackKind) -> &'static str {
    match kind {
        TrackKind::Video => "vid",
        TrackKind::Audio => "aid",
        TrackKind::Subtitle => "sid",
    }
}

enum Request {
    Command(Vec<CString>),
    Load {
        id: SourceId,
        address: CString,
        options: CString,
    },
    Watch(CString),
    Unwatch(CString),
    Stop,
    AddSubtitle(CString),
    /// The surface can take frames, so a source may load.
    SurfaceReady,
    /// The brightest that the display can show, as in `Shared::hdr_peak`.
    DisplayPeak(u32),
    /// Whether the app wants HDR.
    Hdr(bool),
    #[cfg(not(target_os = "windows"))]
    SurfaceFailed(String),
    Quit,
    /// Once the surface has finished.
    QuitAfter(Receiver<()>),
}

/// The mpv handle and the functions to use it with.
pub struct Core {
    pub api: Api,
    pub handle: *mut Handle,
    /// Held while waking the player thread, which sets it to false before it
    /// destroys the handle.
    is_live: RwLock<bool>,
}

// SAFETY: libmpv's client API is thread-safe, and the handle is only destroyed
// by the player thread, after the surface has let go of it.
unsafe impl Send for Core {}
// SAFETY: As above.
unsafe impl Sync for Core {}

pub struct Engine {
    link: Link,
    finished: Receiver<()>,
}

/// Talks to the player thread. The surface has one too.
#[derive(Clone)]
pub struct Link {
    core: Arc<Core>,
    requests: Sender<Request>,
    shared: Arc<Shared>,
}

/// What the player thread tells the UI.
#[derive(Default)]
struct Shared {
    state: Mutex<Arc<PlaybackState>>,
    /// With the source that they are about, if any.
    events: Mutex<VecDeque<(Option<SourceId>, PlayerEvent)>>,
    /// The source that the app asked for last, which the player thread may not
    /// have heard of yet.
    wanted: Mutex<Option<SourceId>>,
    /// Why nothing can be played any more.
    crash: Mutex<Option<PlaybackError>>,
    changed: AtomicBool,
    /// The task that waits for `changed`.
    waker: Mutex<Option<Waker>>,
    /// The brightest that mpv draws in PQ, in nits where 203 is the brightness of
    /// a white window. 0 while it draws in SDR.
    hdr_peak: AtomicU32,
}

impl Shared {
    fn wake_ui(&self) {
        self.changed.store(true, Ordering::Release);
        if let Some(waker) = lock(&self.waker).take() {
            waker.wake();
        }
    }

    /// Before the event about it, so that nobody can load something in between.
    fn crash(&self, error: PlaybackError) -> PlayerEvent {
        *lock(&self.crash) = Some(error.clone());
        PlayerEvent::Crashed(error)
    }
}

impl Link {
    #[cfg(not(target_os = "windows"))]
    pub fn core(&self) -> Arc<Core> {
        self.core.clone()
    }

    pub fn state(&self) -> Arc<PlaybackState> {
        lock(&self.shared.state).clone()
    }

    /// Waits until the state, the events or the surface have changed since the
    /// last time. For one task only.
    pub fn changed(&self) -> impl Future<Output = ()> + use<> {
        let shared = self.shared.clone();
        poll_fn(move |cx| {
            // Before the check, or a change in between would wake nobody.
            *lock(&shared.waker) = Some(cx.waker().clone());
            match shared.changed.swap(false, Ordering::Acquire) {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
    }

    /// For what the surface says about itself, which is not part of the state.
    #[cfg(target_os = "linux")]
    pub fn surface_changed(&self) {
        self.shared.wake_ui();
    }

    /// The next event, if any. The state is at least as new as it is. Leaves out
    /// those of a source that the app has replaced since.
    pub fn next_event(&self) -> Option<PlayerEvent> {
        let wanted = *lock(&self.shared.wanted);
        let mut events = lock(&self.shared.events);
        std::iter::from_fn(|| events.pop_front())
            .find(|(source, _)| source.is_none() || *source == wanted)
            .map(|(_, event)| event)
    }

    pub fn crash(&self) -> Option<PlaybackError> {
        lock(&self.shared.crash).clone()
    }

    pub fn load(&self, source: &Source) -> crate::Result<SourceId> {
        let id = SourceId::next();
        let request = Request::Load {
            id,
            address: address(&source.address)?,
            options: CString::new(source.options()?)?,
        };
        *lock(&self.shared.wanted) = Some(id);
        self.send(request);
        Ok(id)
    }

    /// Makes a value of mpv's part of the state, until `unwatch` was called as
    /// often as this.
    pub fn watch(&self, name: &str) {
        match CString::new(name) {
            Ok(name) => self.send(Request::Watch(name)),
            Err(e) => log::warn!("invalid mpv property name: {e}"),
        }
    }

    pub fn unwatch(&self, name: &str) {
        if let Ok(name) = CString::new(name) {
            self.send(Request::Unwatch(name));
        }
    }

    pub fn stop(&self) {
        *lock(&self.shared.wanted) = None;
        self.send(Request::Stop);
    }

    pub fn add_subtitle(&self, source: &OsStr) -> crate::Result<()> {
        self.send(Request::AddSubtitle(address(source)?));
        Ok(())
    }

    /// Runs an mpv command. Its failure is an event, as it runs later.
    pub fn command(&self, args: &[&str]) -> Result<(), NulError> {
        if args == ["stop"] {
            self.stop();
            return Ok(());
        }
        let args = args
            .iter()
            .map(|&arg| CString::new(arg))
            .collect::<Result<_, _>>()?;
        self.send(Request::Command(args));
        Ok(())
    }

    pub fn select_track(&self, kind: TrackKind, id: Option<i64>) {
        let id = id.map_or_else(|| "no".to_string(), |id| id.to_string());
        self.set(selector(kind), &id);
    }

    /// Stops playback, without waiting for the surface.
    pub fn silence(&self) {
        self.set("mute", "yes");
        self.stop();
    }

    pub fn set(&self, property: &str, value: &str) {
        self.change("set", property, value);
    }

    /// Runs `set`, `add` or `cycle`.
    pub fn change(&self, command: &str, property: &str, value: &str) {
        if self.command(&[command, property, value]).is_err() {
            log::warn!("the value for {property:?} contains a NUL byte");
        }
    }

    pub fn display_peak(&self, nits: Option<u32>) {
        self.send(Request::DisplayPeak(nits.unwrap_or(0)));
    }

    /// How the surface has to label the frames that mpv draws from now on. `None`
    /// is SDR.
    #[cfg(not(target_os = "windows"))]
    pub fn hdr_peak(&self) -> Option<u32> {
        Some(self.shared.hdr_peak.load(Ordering::Acquire)).filter(|&nits| nits > 0)
    }

    pub fn allow_hdr(&self, allowed: bool) {
        self.send(Request::Hdr(allowed));
    }

    pub fn surface_ready(&self) {
        self.send(Request::SurfaceReady);
    }

    /// Lets the app know, as there will be no video.
    #[cfg(not(target_os = "windows"))]
    pub fn surface_failed(&self, error: &anyhow::Error) {
        log::error!("the video surface failed: {error:#}");
        self.send(Request::SurfaceFailed(format!("{error:#}")));
    }

    fn send(&self, request: Request) {
        let is_live = self
            .core
            .is_live
            .read()
            .expect("no thread panics while it holds the lock");
        if *is_live && self.requests.send(request).is_ok() {
            // SAFETY: The handle is live for as long as `is_live` is held.
            unsafe { (self.core.api.wakeup)(self.core.handle) };
        }
    }
}

impl Engine {
    pub fn new(settings: &[(String, String)], libmpv: Option<&Path>) -> Result<Self> {
        let api = Api::load(libmpv)?;
        // SAFETY: The function has no preconditions.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            bail!("libmpv could not create a player");
        }
        let core = Arc::new(Core {
            api,
            handle,
            is_live: RwLock::new(true),
        });
        if let Err(error) = core.initialize(settings) {
            // SAFETY: Nothing else uses the handle yet, and nothing will.
            unsafe { (core.api.terminate_destroy)(handle) };
            return Err(error);
        }

        let shared = Arc::<Shared>::default();
        let (requests, received) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let spawned = thread::Builder::new().name("mpv-player".into()).spawn({
            let core = core.clone();
            let shared = shared.clone();
            move || {
                run(&core, &received, &shared);
                *core
                    .is_live
                    .write()
                    .expect("no thread panics while it holds the lock") = false;
                // SAFETY: The surface is gone, so nothing uses the handle after this.
                unsafe { (core.api.terminate_destroy)(core.handle) };
                finish.send(()).ok();
            }
        });
        if let Err(error) = spawned {
            // SAFETY: The thread that would have used the handle doesn't exist.
            unsafe { (core.api.terminate_destroy)(handle) };
            return Err(error.into());
        }
        Ok(Self {
            link: Link {
                core,
                requests,
                shared,
            },
            finished,
        })
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// Destroys the core, and reports whether that finished within `timeout`.
    ///
    /// The surface must have been shut down first: libmpv requires its render
    /// context to be freed before the core.
    pub fn shut_down(self, timeout: Duration) -> bool {
        self.link.send(Request::Quit);
        self.finished.recv_timeout(timeout).is_ok()
    }

    /// Mutes and stops playback immediately, then destroys the core once `surface`
    /// signals that the video surface has shut down.
    pub fn shut_down_after(self, surface: Receiver<()>) {
        self.link.silence();
        self.link.send(Request::QuitAfter(surface));
    }
}

fn failed(
    source: Option<SourceId>,
    error: &Option<PlaybackError>,
) -> Option<(Option<SourceId>, PlayerEvent)> {
    let (id, error) = (source?, error.clone()?);
    Some((source, PlayerEvent::Failed { id, error }))
}

fn command_failed(command: &str, error: &anyhow::Error) -> PlayerEvent {
    log::warn!("mpv refused {command:?}: {error}");
    PlayerEvent::CommandFailed {
        command: command.into(),
        error: error.to_string(),
    }
}

/// How many requests may pass before the player looks at mpv's events. mpv keeps up
/// to 1000, and loses the ones after them.
const REQUESTS_AT_ONCE: usize = 100;

fn run(core: &Core, requests: &Receiver<Request>, shared: &Shared) {
    let mut source = None;
    // What the source is in mpv's playlist. More than one if it is a playlist.
    let mut entries = BTreeSet::new();
    // What mpv plays, from its start to its end.
    let mut started = None;
    // The last entry of the sources before. Entries have increasing numbers.
    let mut replaced = None;
    // The end of the last entry that ended, until another one starts.
    let mut last_end: Option<ffi::EventEndFile> = None;
    // The end of the source, once mpv has nothing more of it to play.
    let mut settled = None;
    let mut error = None;
    // Told to the UI along with a state that is no older.
    let mut events = Vec::new();
    let mut position = None;
    let mut tracks = TrackList::default();
    // mpv would open a window of its own for a file that loads too early.
    let mut surface_ready = false;
    let mut waiting = None;
    let mut phase = Phase::Idle;
    // mpv takes them only for a source that has loaded.
    let mut subtitles = Vec::new();
    let mut watched = BTreeMap::<CString, usize>::new();
    let mut next_state = Instant::now();
    // What the next state will be, and whether its source is at its end.
    let mut sample: Option<(PlaybackState, bool)> = None;
    // Tells when the surface has finished, if the player waits for that to quit.
    let mut stopping: Option<Receiver<()>> = None;
    let mut has_more_requests = false;
    let mut hdr = Hdr::default();
    loop {
        // Disconnected means that the surface's thread is gone too.
        if stopping
            .as_ref()
            .is_some_and(|surface| surface.try_recv() != Err(TryRecvError::Empty))
        {
            return;
        }
        // The requests wait until mpv has nothing more to tell.
        let mut timeout = if sample.is_some() || has_more_requests {
            0.
        } else {
            0.1
        };
        loop {
            // SAFETY: This is the only thread that waits for events, and it is done
            // with one before it waits for the next.
            let event = unsafe { &*(core.api.wait_event)(core.handle, timeout) };
            timeout = 0.;
            if event.event_id != ffi::EVENT_NONE && sample.take().is_some() {
                // It could be from before or after what this event is about.
                next_state = Instant::now();
            }
            match event.event_id {
                ffi::EVENT_NONE => break,
                // The app sent mpv's `quit`, or an event is lost, which could be the
                // end of the source. The surface still uses the handle, so it has to
                // stay until the player shuts down.
                ffi::EVENT_SHUTDOWN | ffi::EVENT_QUEUE_OVERFLOW => {
                    let reason = if event.event_id == ffi::EVENT_SHUTDOWN {
                        "mpv has quit"
                    } else {
                        core.command(&[c"stop"]).ok();
                        "mpv sent too many events at once"
                    };
                    let error = PlaybackError::Other(reason.into());
                    *lock(&shared.state) = Arc::new(PlaybackState {
                        error: Some(error.clone()),
                        ..Default::default()
                    });
                    events.push((None, shared.crash(error)));
                    lock(&shared.events).extend(events);
                    shared.wake_ui();
                    if let Some(surface) = stopping {
                        surface.recv().ok();
                        return;
                    }
                    for request in requests {
                        match request {
                            Request::Quit => break,
                            Request::QuitAfter(surface) => {
                                surface.recv().ok();
                                break;
                            }
                            _ => {}
                        }
                    }
                    return;
                }
                ffi::EVENT_START_FILE => {
                    // SAFETY: libmpv sets `data` to this struct for this event, and
                    // it is valid until the next `wait_event`.
                    let entry =
                        unsafe { &*event.data.cast::<ffi::EventStartFile>() }.playlist_entry_id;
                    started = Some(entry);
                    if entries.contains(&entry) {
                        last_end = None;
                        phase = Phase::Loading;
                        position = None;
                        next_state = Instant::now();
                    } else {
                        // The app has given mpv something else to play.
                        settled = last_end.take();
                    }
                }
                ffi::EVENT_IDLE => {
                    settled = last_end.take();
                }
                // Of a source that another one has replaced by now.
                ffi::EVENT_FILE_LOADED if started.is_none_or(|entry| !entries.contains(&entry)) => {
                }
                ffi::EVENT_FILE_LOADED => {
                    error = None;
                    tracks = TrackList::default();
                    phase = Phase::Loaded;
                    events.extend(source.map(|id| (source, PlayerEvent::Loaded { id })));
                }
                ffi::EVENT_END_FILE => {
                    // SAFETY: libmpv sets `data` to this struct for this event, and
                    // it is valid until the next `wait_event`.
                    let end = unsafe { *event.data.cast::<ffi::EventEndFile>() };
                    started = None;
                    if entries.contains(&end.playlist_entry_id) {
                        phase = match phase {
                            Phase::AtEnd if end.reason == ffi::END_FILE_REASON_EOF => Phase::Ended,
                            Phase::Loaded | Phase::AtEnd => Phase::Idle,
                            phase => phase,
                        };
                        last_end = Some(end);
                        next_state = Instant::now();
                        if end.reason == ffi::END_FILE_REASON_REDIRECT {
                            // It was a playlist, which these take the place of.
                            let first = end.playlist_insert_id;
                            entries
                                .extend(first..first + i64::from(end.playlist_insert_num_entries));
                        }
                    }
                }
                // Right away, as the first frame is about to be drawn.
                ffi::EVENT_VIDEO_RECONFIG => {
                    hdr.update(core, shared);
                    next_state = Instant::now();
                }
                // What had ended goes on, perhaps only until the next state.
                ffi::EVENT_SEEK if phase == Phase::AtEnd => phase = Phase::Loaded,
                ffi::EVENT_COMMAND_REPLY => {
                    // Only subtitles are added this way, with the source's number.
                    let current = source.filter(|id: &SourceId| id.0 == event.reply_userdata);
                    if current.is_some()
                        && let Err(e) = core.api.check(event.error)
                    {
                        events.push((current, command_failed("sub-add", &e)));
                    }
                }
                _ => {}
            }
            // A playlist goes on after an entry that ends or fails, so only mpv having
            // nothing more of the source to play is its end.
            if let Some(end) = settled.take() {
                next_state = Instant::now();
                let told = phase == Phase::Ended;
                phase = Phase::Idle;
                match end.reason {
                    ffi::END_FILE_REASON_EOF => {
                        phase = Phase::Ended;
                        if !told {
                            events.extend(source.map(|id| (source, PlayerEvent::Ended { id })));
                        }
                    }
                    ffi::END_FILE_REASON_ERROR => error = core.playback_error(end.error),
                    // A playlist without entries.
                    ffi::END_FILE_REASON_REDIRECT => error = Some(PlaybackError::NothingToPlay),
                    _ => {}
                }
                events.extend(failed(source, &error));
            }
        }
        if let Some((current, is_at_end)) = sample.take() {
            if is_at_end && phase == Phase::Loaded {
                events.extend(source.map(|id| (source, PlayerEvent::Ended { id })));
            }
            phase = match phase {
                Phase::Loaded | Phase::AtEnd if is_at_end => Phase::AtEnd,
                Phase::AtEnd => Phase::Loaded,
                phase => phase,
            };
            // An unchanged state keeps its address, which tells the UI so.
            let mut state = lock(&shared.state);
            let changed = **state != current;
            if changed {
                *state = Arc::new(current);
            }
            drop(state);
            if changed || !events.is_empty() {
                lock(&shared.events).extend(events.drain(..));
                shared.wake_ui();
            }
        }
        has_more_requests = true;
        for _ in 0..REQUESTS_AT_ONCE {
            let request = match requests.try_recv() {
                Ok(request) => request,
                // Nobody is left who could ask it to quit.
                Err(TryRecvError::Disconnected) if stopping.is_none() => return,
                Err(_) => {
                    has_more_requests = false;
                    break;
                }
            };
            next_state = Instant::now();
            // The app may not have heard of the crash when it asked.
            let is_playback = matches!(
                request,
                Request::Command(_)
                    | Request::Load { .. }
                    | Request::Stop
                    | Request::AddSubtitle(_)
            );
            if is_playback && lock(&shared.crash).is_some() {
                continue;
            }
            match request {
                Request::Command(args) => {
                    let args: Vec<_> = args.iter().map(CString::as_c_str).collect();
                    if let Err(e) = core.command(&args) {
                        // No other arguments, as one can hold a secret URL.
                        let changes = args
                            .first()
                            .is_some_and(|name| [c"set", c"add", c"cycle"].contains(name));
                        let names = if changes { 2 } else { 1 };
                        let names = args.iter().take(names).map(|name| name.to_string_lossy());
                        let command = names.collect::<Vec<_>>().join(" ");
                        events.push((None, command_failed(&command, &e)));
                    }
                }
                Request::Load {
                    id,
                    address,
                    options,
                } => {
                    replaced = replaced.max(started).max(entries.last().copied());
                    waiting = Some((address, options));
                    source = Some(id);
                    entries.clear();
                    last_end = None;
                    position = None;
                    error = None;
                    phase = Phase::Loading;
                    subtitles.clear();
                }
                Request::Stop => {
                    replaced = replaced.max(started).max(entries.last().copied());
                    waiting = None;
                    source = None;
                    entries.clear();
                    last_end = None;
                    phase = Phase::Idle;
                    subtitles.clear();
                    error = None;
                    position = None;
                    core.command(&[c"stop"]).ok();
                }
                Request::AddSubtitle(subtitle) => subtitles.push(subtitle),
                Request::Watch(name) => {
                    *watched.entry(name).or_default() += 1;
                }
                Request::Unwatch(name) => {
                    if let Some(count) = watched.get_mut(&name) {
                        *count -= 1;
                    }
                    watched.retain(|_, count| *count > 0);
                }
                Request::SurfaceReady => surface_ready = true,
                Request::DisplayPeak(nits) => hdr.display_peak = nits,
                Request::Hdr(allowed) => hdr.is_allowed = allowed,
                #[cfg(not(target_os = "windows"))]
                Request::SurfaceFailed(e) => {
                    let e = PlaybackError::Surface(e);
                    error = Some(e.clone());
                    events.push((None, shared.crash(e)));
                    // Or it would go on without a picture.
                    core.command(&[c"stop"]).ok();
                    waiting = None;
                    entries.clear();
                    last_end = None;
                    phase = Phase::Idle;
                }
                Request::Quit => return,
                Request::QuitAfter(surface) => stopping = Some(surface),
            }
            if surface_ready && let Some((address, options)) = waiting.take() {
                match core.load(&address, &options) {
                    Ok(entry) => {
                        replaced = Some(entry - 1);
                        entries.insert(entry);
                    }
                    Err(e) => {
                        // Or it would go on with the source before.
                        core.command(&[c"stop"]).ok();
                        phase = Phase::Idle;
                        error = Some(PlaybackError::Other(e.to_string()));
                        events.extend(failed(source, &error));
                    }
                }
            }
        }
        hdr.update(core, shared);
        let loaded = matches!(phase, Phase::Loaded | Phase::AtEnd);
        if loaded {
            for subtitle in subtitles.drain(..) {
                let number = source.map_or(0, |id| id.0);
                if let Err(e) = core.add_subtitle(&subtitle, number) {
                    events.push((source, command_failed("sub-add", &e)));
                }
            }
        } else if phase != Phase::Loading && last_end.is_none() {
            // Between two entries of a playlist, they wait for the next one.
            events.extend(subtitles.drain(..).map(|_| {
                let error = anyhow!("nothing is loaded");
                (source, command_failed("sub-add", &error))
            }));
        }
        // Until a source before has ended, mpv still has its values, such as its
        // HTTP headers.
        let is_replacing = started.is_some() && started <= replaced;
        if !is_replacing && (!events.is_empty() || Instant::now() >= next_state) {
            next_state = Instant::now() + STATE_INTERVAL;
            let is_at_end = loaded && core.is_at_end();
            if loaded {
                position = core.parsed(c"time-pos").or(position);
                tracks.update(core);
            } else {
                tracks = TrackList::default();
            }
            let current = PlaybackState {
                source,
                position,
                duration: core.parsed(c"duration").filter(|_| loaded),
                buffered_to: core.parsed(c"demuxer-cache-time").filter(|_| loaded),
                paused: core.flag(c"pause"),
                loading: phase == Phase::Loading,
                buffering: loaded && core.flag(c"paused-for-cache"),
                ended: is_at_end || phase == Phase::Ended,
                volume_percent: core.parsed(c"volume").unwrap_or(100.),
                muted: core.flag(c"mute"),
                speed: core.parsed(c"speed").unwrap_or(1.),
                tracks: tracks.tracks.clone(),
                error: error.clone(),
                watched: Watched(
                    watched
                        .keys()
                        .map(|name| (name.to_string_lossy().into(), core.text(name)))
                        .collect(),
                ),
                diagnostics: match loaded {
                    true => Diagnostics {
                        hdr: hdr.peak > 0,
                        ..core.diagnostics()
                    },
                    false => Diagnostics {
                        mpv_version: core.text(c"mpv-version"),
                        ..Default::default()
                    },
                },
                #[cfg(target_os = "windows")]
                swapchain: core.parsed(c"display-swapchain"),
            };
            sample = Some((current, is_at_end));
        }
    }
}

/// Switches mpv between HDR and SDR.
struct Hdr {
    is_allowed: bool,
    /// 0 for a display without HDR.
    display_peak: u32,
    /// What mpv draws with now, as in `Shared::hdr_peak`.
    peak: u32,
    /// What the options for SDR were, which the app may have set.
    sdr: Vec<(&'static CStr, String)>,
}

impl Default for Hdr {
    fn default() -> Self {
        Self {
            is_allowed: true,
            display_peak: 0,
            peak: 0,
            sdr: Vec::new(),
        }
    }
}

impl Hdr {
    /// With their values in HDR. mpv may draw after each change, so the peak comes
    /// last: with the curve of SDR, it would darken the picture. Back to SDR, it all
    /// goes in reverse.
    const OPTIONS: &[(&CStr, &CStr)] = &[
        // mpv labels its own swapchain, but can't tell what the display takes.
        #[cfg(target_os = "windows")]
        (c"target-colorspace-hint", c"yes"),
        (c"target-trc", c"pq"),
        (c"target-prim", c"bt.2020"),
    ];
    const PEAK: &CStr = c"target-peak";

    fn update(&mut self, core: &Core, shared: &Shared) {
        let allowed = if self.is_allowed {
            self.display_peak
        } else {
            0
        };
        if allowed == 0 && self.peak == 0 {
            return;
        }
        // Without a picture, the one before still decides.
        let is_hdr = match core.text(c"video-out-params/gamma").as_deref() {
            Some(gamma) => matches!(gamma, "pq" | "hlg"),
            None => self.peak > 0,
        };
        let peak = if is_hdr { allowed } else { 0 };
        if peak == self.peak {
            return;
        }
        if self.peak == 0 {
            let names = Self::OPTIONS.iter().map(|(name, _)| *name);
            self.sdr = names
                .chain([Self::PEAK])
                .map(|name| (name, core.property(name)))
                .collect();
        }
        self.peak = peak;
        // First, as mpv draws again after a change, with the new label then.
        shared.hdr_peak.store(peak, Ordering::Release);
        let set = |name, value: &CStr| {
            if let Err(error) = core.command(&[c"set", name, value]) {
                log::error!("mpv could not switch between HDR and SDR: {error:#}");
            }
        };
        let text = |value: String| CString::new(value).expect("mpv's text has no NUL");
        if peak == 0 {
            for (name, value) in std::mem::take(&mut self.sdr).into_iter().rev() {
                set(name, &text(value));
            }
        } else {
            for (name, value) in Self::OPTIONS {
                set(name, value);
            }
            set(Self::PEAK, &text(peak.to_string()));
        }
    }
}

/// How far the source is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    /// There is none, or it has failed.
    Idle,
    Loading,
    Loaded,
    /// Loaded, with its last frame showing.
    AtEnd,
    /// Unloaded at its end, as mpv does without `keep-open`.
    Ended,
}

/// The tracks, read again only when their number or the selection changes: a
/// film can have dozens, and each takes several calls.
#[derive(Default)]
struct TrackList {
    key: [String; 4],
    tracks: Vec<Track>,
}

impl TrackList {
    fn update(&mut self, core: &Core) {
        let key = [c"track-list/count", c"vid", c"aid", c"sid"].map(|name| core.property(name));
        if key == self.key {
            return;
        }
        let count = key[0].parse().unwrap_or(0);
        self.key = key;
        self.tracks = (0..count).filter_map(|index| core.track(index)).collect();
    }
}

impl Core {
    /// The settings can replace our defaults, but not where the video goes.
    fn initialize(&self, settings: &[(String, String)]) -> Result<()> {
        for (name, value) in OPTIONS {
            self.set_option(name, value)?;
        }
        for (name, value) in settings {
            self.set_option(name, value)?;
        }
        for (name, value) in OUTPUT {
            self.set_option(name, value)?;
        }
        // SAFETY: The handle is live.
        self.api
            .check(unsafe { (self.api.initialize)(self.handle) })
            .context("libmpv could not start")
    }

    fn set_option(&self, name: &str, value: &str) -> Result<()> {
        let (c_name, c_value) = (CString::new(name)?, CString::new(value)?);
        // SAFETY: The handle is live and both strings outlive the call.
        let status =
            unsafe { (self.api.set_option_string)(self.handle, c_name.as_ptr(), c_value.as_ptr()) };
        self.api
            .check(status)
            .with_context(|| format!("libmpv rejected a value for the option {name}"))
    }

    fn playback_error(&self, status: c_int) -> Option<PlaybackError> {
        let error = self.api.check(status).err()?;
        Some(match status {
            ffi::ERROR_LOADING_FAILED => PlaybackError::Unreadable,
            ffi::ERROR_UNKNOWN_FORMAT => PlaybackError::UnknownFormat,
            ffi::ERROR_NOTHING_TO_PLAY => PlaybackError::NothingToPlay,
            _ => PlaybackError::Other(error.to_string()),
        })
    }

    fn command(&self, args: &[&CStr]) -> Result<()> {
        let mut args: Vec<_> = args.iter().map(|arg| arg.as_ptr()).collect();
        args.push(std::ptr::null());
        // SAFETY: The handle is live, and the array is null-terminated and
        // outlives the call along with its strings.
        self.api
            .check(unsafe { (self.api.command)(self.handle, args.as_mut_ptr()) })
    }

    /// Plays a source in place of the current one, and returns its place in mpv's
    /// playlist. Asking for that later could give that of its first entry.
    fn load(&self, address: &CStr, options: &CStr) -> Result<i64> {
        let mut args = [
            c"loadfile".as_ptr(),
            address.as_ptr(),
            c"replace".as_ptr(),
            c"-1".as_ptr(),
            options.as_ptr(),
            std::ptr::null(),
        ];
        let mut result = ffi::Node {
            value: ffi::NodeValue { int64: 0 },
            format: ffi::FORMAT_NONE,
        };
        // SAFETY: The handle is live, the array is null-terminated and outlives
        // the call along with its strings, and `result` can be written to.
        self.api.check(unsafe {
            (self.api.command_ret)(self.handle, args.as_mut_ptr(), &mut result)
        })?;
        // SAFETY: mpv filled `result`, and `format` says which field it used. A
        // map has `num` keys and values.
        let entry = unsafe {
            match result.format {
                ffi::FORMAT_NODE_MAP => {
                    let list = &*result.value.list;
                    (0..list.num as usize)
                        .filter(|&i| {
                            CStr::from_ptr(*list.keys.add(i)) == c"playlist_entry_id"
                                && (*list.values.add(i)).format == ffi::FORMAT_INT64
                        })
                        .map(|i| (*list.values.add(i)).value.int64)
                        .next()
                }
                _ => None,
            }
        };
        // SAFETY: mpv allocated what is in `result`, which isn't used any more.
        unsafe { (self.api.free_node_contents)(&mut result) };
        entry.context("mpv did not return a playlist entry for the source")
    }

    /// Whether the last entry has played to its end, and stays loaded.
    fn is_at_end(&self) -> bool {
        let entry: Option<i64> = self.parsed(c"playlist-pos");
        let count: Option<i64> = self.parsed(c"playlist-count");
        self.flag(c"eof-reached") && entry.map(|entry| entry + 1) == count
    }

    fn diagnostics(&self) -> Diagnostics {
        Diagnostics {
            mpv_version: self.text(c"mpv-version"),
            codec: self.text(c"video-format"),
            width: self.parsed(c"width"),
            height: self.parsed(c"height"),
            fps: self.parsed(c"container-fps"),
            hwdec: self.text(c"hwdec-current"),
            vo_drops: self.parsed(c"frame-drop-count").unwrap_or(0),
            decoder_drops: self.parsed(c"decoder-frame-drop-count").unwrap_or(0),
            av_offset: self.parsed(c"avsync"),
            hdr: false,
        }
    }

    /// Doesn't wait for the file, which can come from a slow server. The reply
    /// is an event.
    fn add_subtitle(&self, source: &CStr, number: u64) -> Result<()> {
        let mut args = [
            c"sub-add".as_ptr(),
            source.as_ptr(),
            c"select".as_ptr(),
            std::ptr::null(),
        ];
        // SAFETY: The handle is live, the array is null-terminated, and mpv
        // copies the strings before it returns.
        let status = unsafe { (self.api.command_async)(self.handle, number, args.as_mut_ptr()) };
        self.api.check(status)
    }

    fn parsed<T: FromStr>(&self, name: &CStr) -> Option<T> {
        self.property(name).parse().ok()
    }

    fn text(&self, name: &CStr) -> Option<String> {
        Some(self.property(name)).filter(|value| !value.is_empty())
    }

    fn flag(&self, name: &CStr) -> bool {
        self.property(name) == "yes"
    }

    /// `None` for a kind of track that this crate doesn't know.
    fn track(&self, index: usize) -> Option<Track> {
        let field = |name| {
            let name = CString::new(format!("track-list/{index}/{name}")).ok()?;
            self.text(&name)
        };
        Some(Track {
            id: field("id")?.parse().ok()?,
            kind: match field("type")?.as_str() {
                "video" => TrackKind::Video,
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Subtitle,
                _ => return None,
            },
            language: field("lang"),
            title: field("title"),
            selected: field("selected").as_deref() == Some("yes"),
        })
    }

    /// The property as text, or an empty string while it has no value.
    fn property(&self, name: &CStr) -> String {
        // SAFETY: The handle is live and the name outlives the call.
        let value = unsafe { (self.api.get_property_string)(self.handle, name.as_ptr()) };
        if value.is_null() {
            return String::new();
        }
        // SAFETY: libmpv returned a NUL-terminated string that we own.
        let text = unsafe { CStr::from_ptr(value) }
            .to_string_lossy()
            .into_owned();
        // SAFETY: The string came from libmpv and is freed once.
        unsafe { (self.api.free)(value.cast()) };
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{AUDIO_DELAY, CONTRAST, SUBTITLE_SCALE};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::atomic::AtomicU32,
    };

    /// Uses null audio output, so that tests do not need an audio device.
    fn silent(settings: &[(String, String)]) -> Result<Engine> {
        // A small buffer keeps positions exact in audio-only playback.
        let silence = [("ao", "null"), ("ao-null-buffer", "0.02")];
        let silence = silence.map(|(name, value)| (name.into(), value.into()));
        Engine::new(&[&silence, settings].concat(), None)
    }

    /// Polls the state until `done` holds, for up to five seconds.
    fn wait_for(engine: &Engine, what: &str, mut done: impl FnMut(&PlaybackState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&engine.link().state()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Sees every state, even one that is there only for a moment.
    fn wait_for_without_pause(link: &Link, mut done: impl FnMut(&PlaybackState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done(&link.state()) {
            assert!(Instant::now() < deadline, "timed out");
            thread::yield_now();
        }
    }

    fn events(link: &Link) -> Vec<PlayerEvent> {
        std::iter::from_fn(|| link.next_event()).collect()
    }

    /// Plays a playlist with these lines up to its end, and returns what it told.
    /// If `is_slow`, the engine falls behind mpv.
    fn play_list(
        settings: &[(String, String)],
        lines: &[&str],
        is_slow: bool,
    ) -> (Vec<PlayerEvent>, SourceId) {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = format!("gpui-mpv-{}-{number}.m3u", std::process::id());
        let path = std::env::temp_dir().join(path);
        let media = std::fs::canonicalize("media").unwrap();
        std::fs::write(
            &path,
            lines.join("\n").replace("DIR", media.to_str().unwrap()),
        )
        .unwrap();
        let engine = silent(settings).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        let id = link.load(&path.clone().into()).unwrap();
        let mut seen = Vec::new();
        if is_slow {
            wait_for(&engine, "the first entry", |s| s.position.is_some());
            // The engine can't go on without it, while mpv plays the rest.
            let state = link.shared.state.lock().unwrap();
            thread::sleep(Duration::from_millis(1500));
            drop(state);
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while !seen
            .iter()
            .any(|e| matches!(e, PlayerEvent::Ended { .. } | PlayerEvent::Failed { .. }))
        {
            assert!(
                Instant::now() < deadline,
                "no end: {seen:?} {:?}",
                link.state()
            );
            seen.extend(events(&link));
            thread::sleep(Duration::from_millis(10));
        }
        // Nothing may come after the end.
        thread::sleep(Duration::from_millis(500));
        seen.extend(events(&link));
        assert!(!link.state().loading);
        std::fs::remove_file(path).unwrap();
        assert!(engine.shut_down(Duration::from_secs(3)));
        (seen, id)
    }

    fn selected(state: &PlaybackState, kind: TrackKind) -> Option<i64> {
        state.selected_track(kind).map(|track| track.id)
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn quit_leaves_the_handle_to_the_surface() {
        let engine = silent(&[]).unwrap();
        engine.link().command(&["quit"]).unwrap();
        wait_for(&engine, "the error", |s| s.error.is_some());
        assert_eq!(
            engine.finished.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "destroyed while the surface can use it"
        );
        let link = engine.link().clone();
        assert!(engine.shut_down(Duration::from_secs(5)));
        // Must not touch the handle, which is gone.
        link.set("pause", "yes");
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn many_commands_at_once_lose_no_event() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        wait_for(&engine, "playback", |s| s.position.is_some());
        // The engine can't go on without it, so all of them wait for it.
        let state = link.shared.state.lock().unwrap();
        thread::sleep(Duration::from_millis(300));
        for _ in 0..3000 {
            link.command(&["script-message", "hello"]).unwrap();
        }
        link.stop();
        link.set("volume", "40");
        drop(state);
        wait_for(&engine, "the last command", |s| {
            s.volume_percent == 40. && s.source.is_none()
        });
        assert_eq!(link.crash(), None);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_lost_event_is_the_end() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        wait_for(&engine, "playback", |s| s.position.is_some());
        events(&link);
        let state = link.shared.state.lock().unwrap();
        thread::sleep(Duration::from_millis(300));
        for _ in 0..1200 {
            link.core.command(&[c"script-message", c"hello"]).unwrap();
        }
        drop(state);
        let mut told = Vec::new();
        wait_for(&engine, "the event and the stop", |_| {
            told.extend(events(&link));
            !told.is_empty() && link.core.flag(c"idle-active")
        });
        let error = link.crash().unwrap();
        assert_eq!(link.state().error, Some(error.clone()));
        assert_eq!(told, [PlayerEvent::Crashed(error)]);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    /// Checks playback commands with audio-only playback.
    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn commands_change_playback() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        let id = link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(link.state().duration, None, "loaded before the surface");
        assert!(link.state().loading);
        link.surface_ready();
        wait_for(&engine, "playback", |s| s.position > Some(0.2));
        let state = link.state();
        assert!(!state.loading);
        assert_eq!(selected(&state, TrackKind::Audio), Some(1));
        let audio = state.tracks_of(TrackKind::Audio);
        let languages: Vec<_> = audio.map(|t| t.language.as_deref()).collect();
        assert_eq!(languages, [Some("eng"), Some("spa")]);

        assert_eq!(state.source, Some(id));
        assert_eq!(events(&link), [PlayerEvent::Loaded { id }]);

        link.set("pause", "yes");
        wait_for(&engine, "pause", |s| s.paused);
        link.command(&["seek", "20", "absolute+exact"]).unwrap();
        wait_for(&engine, "an absolute seek", |s| {
            s.position.is_some_and(|p| (p - 20.).abs() < 0.1)
        });
        link.command(&["seek", "-10", "relative+exact"]).unwrap();
        wait_for(&engine, "a relative seek", |s| {
            s.position.is_some_and(|p| (p - 10.).abs() < 0.1)
        });
        link.select_track(TrackKind::Audio, Some(2));
        wait_for(&engine, "the second audio track", |s| {
            selected(s, TrackKind::Audio) == Some(2)
        });
        link.select_track(TrackKind::Subtitle, Some(1));
        wait_for(&engine, "a subtitle", |s| {
            selected(s, TrackKind::Subtitle) == Some(1)
        });
        link.select_track(TrackKind::Subtitle, None);
        wait_for(&engine, "no subtitle", |s| {
            selected(s, TrackKind::Subtitle).is_none()
        });
        link.set("volume", "40");
        wait_for(&engine, "the volume", |s| s.volume_percent == 40.);

        let id = link.load(&"media/does-not-exist.mkv".into()).unwrap();
        wait_for(&engine, "an error", |s| s.error.is_some());
        assert_eq!(link.state().error, Some(PlaybackError::Unreadable));
        let error = PlaybackError::Unreadable;
        assert_eq!(events(&link), [PlayerEvent::Failed { id, error }]);
        let id = link
            .load(&Source::new("media/h264-1080p60.mkv").start(12.))
            .unwrap();
        link.add_subtitle("media/subtitle.srt".as_ref()).unwrap();
        wait_for(&engine, "recovery at the start position", |s| {
            s.error.is_none() && s.position.is_some_and(|p| (p - 12.).abs() < 0.1)
        });
        wait_for(&engine, "an external subtitle", |s| {
            selected(s, TrackKind::Subtitle) == Some(1)
        });
        assert!(link.state().buffered_to > Some(12.));
        link.set("speed", "1.5");
        wait_for(&engine, "the speed", |s| s.speed == 1.5);

        link.command(&["seek", "100", "absolute-percent"]).unwrap();
        link.set("pause", "no");
        wait_for(&engine, "the end", |s| s.ended);
        thread::sleep(Duration::from_millis(500));
        assert_eq!(
            events(&link),
            [PlayerEvent::Loaded { id }, PlayerEvent::Ended { id }]
        );

        link.stop();
        wait_for(&engine, "nothing to be loaded", |s| {
            s.position.is_none() && s.duration.is_none() && s.tracks.is_empty() && !s.ended
        });
        thread::sleep(Duration::from_millis(500));
        assert_eq!(link.state().position, None);
        assert_eq!(events(&link), []);

        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn hdr_needs_the_video_the_display_and_the_app() {
        let engine = silent(&[("target-trc".into(), "bt.1886".into())]).unwrap();
        let link = engine.link();
        link.surface_ready();
        link.set("vo", "null");
        let names = ["target-peak", "target-prim", "target-trc"];
        let options = || names.map(|name| link.core.property(&CString::new(name).unwrap()));
        let peak = || link.shared.hdr_peak.load(Ordering::Acquire);
        let is_sdr = || peak() == 0 && options() == ["auto", "auto", "bt.1886"];
        let shows = |source, hdr| {
            wait_for(&engine, "the output to switch", |s| {
                s.source == Some(source) && s.position.is_some() && s.diagnostics.hdr == hdr
            });
        };

        link.display_peak(Some(600));
        let sdr = link.load(&"media/h264-1080p60.mkv".into()).unwrap();
        shows(sdr, false);
        assert!(is_sdr(), "an SDR video");

        let hdr = link.load(&"media/hdr-540p60.mkv".into()).unwrap();
        shows(hdr, true);
        assert_eq!(peak(), 600);
        assert_eq!(options(), ["600", "bt.2020", "pq"]);

        // Also while nothing moves.
        link.set("pause", "yes");
        link.allow_hdr(false);
        shows(hdr, false);
        assert!(is_sdr(), "the app doesn't want it");
        link.allow_hdr(true);
        shows(hdr, true);

        link.display_peak(Some(400));
        wait_for(&engine, "the other display", |_| options()[0] == "400");
        assert_eq!(peak(), 400);
        link.display_peak(None);
        shows(hdr, false);
        assert!(is_sdr(), "an SDR display");

        link.display_peak(Some(600));
        shows(hdr, true);
        let sdr = link.load(&"media/h264-1080p60.mkv".into()).unwrap();
        shows(sdr, false);
        assert!(is_sdr(), "an SDR video after an HDR one");
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_playlist_ends_once() {
        let short = [("length".to_string(), "0.3".to_string())];
        let video = "DIR/tracks-1080p60.mkv";
        let missing = "DIR/does-not-exist.mkv";
        // A playlist in the playlist, with a missing file in it.
        let nested = std::env::temp_dir().join(format!("gpui-mpv-{}.m3u", std::process::id()));
        std::fs::write(&nested, "/does-not-exist.mkv\n").unwrap();
        let nested = nested.to_str().unwrap();
        let unreadable = || PlaybackError::Unreadable;

        // The number of entries that load, and why it fails.
        let cases: [(&[&str], usize, Option<PlaybackError>); 6] = [
            (&[video, video], 2, None),
            (&[missing, video], 1, None),
            (&[nested, video], 1, None),
            (&[video, missing], 1, Some(unreadable())),
            (&["#EXTM3U"], 0, Some(PlaybackError::NothingToPlay)),
            (&[missing, missing], 0, Some(unreadable())),
        ];
        for (lines, loads, error) in cases {
            for keep_open in ["yes", "no"] {
                let settings = [&short[..], &[("keep-open".into(), keep_open.into())]].concat();
                let (seen, id) = play_list(&settings, lines, false);
                let mut expected = vec![PlayerEvent::Loaded { id }; loads];
                expected.push(match error.clone() {
                    Some(error) => PlayerEvent::Failed { id, error },
                    None => PlayerEvent::Ended { id },
                });
                assert_eq!(seen, expected, "{lines:?}, keep-open {keep_open}");
            }
        }
        std::fs::remove_file(nested).unwrap();

        for keep_open in ["yes", "no"] {
            let settings = [&short[..], &[("keep-open".into(), keep_open.into())]].concat();
            let (seen, id) = play_list(&settings, &[video, missing, video], true);
            let loaded = PlayerEvent::Loaded { id };
            let expected = [loaded.clone(), loaded, PlayerEvent::Ended { id }];
            assert_eq!(seen, expected, "behind, keep-open {keep_open}");
        }
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn every_end_is_told() {
        let engine = silent(&[("length".into(), "0.5".into())]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        let id = link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        let mut seen = Vec::new();
        for replay in 0..15 {
            wait_for(&engine, "the end", |_| {
                seen.extend(events(&link));
                seen.contains(&PlayerEvent::Ended { id })
            });
            thread::sleep(Duration::from_millis(60));
            seen.extend(events(&link));
            let ends = seen.iter().filter(|e| **e == PlayerEvent::Ended { id });
            assert_eq!(ends.count(), 1, "replay {replay}");
            seen.clear();
            // Can be over before the engine looks at the state again.
            let from = format!("{}", 0.499 - 0.01 * f64::from(replay));
            link.command(&["seek", &from, "absolute+exact"]).unwrap();
            link.command(&["set", "pause", "no"]).unwrap();
        }
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_seek_to_the_end_ends_once() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        for round in 0..5 {
            let id = link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
            wait_for(&engine, "playback", |s| {
                s.source == Some(id) && s.position > Some(0.)
            });
            events(&link);
            link.command(&["seek", "100", "absolute-percent+exact"])
                .unwrap();
            // Keeps the engine busy while mpv seeks.
            for _ in 0..5000 {
                link.set("contrast", "1");
            }
            wait_for(&engine, "the end", |s| s.ended);
            thread::sleep(Duration::from_millis(200));
            assert_eq!(events(&link), [PlayerEvent::Ended { id }], "round {round}");
        }
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_cancelled_load_does_not_hold_up_the_state() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        for round in 1..=60 {
            link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
            thread::sleep(Duration::from_micros(round % 3 * 300));
            match round % 2 {
                0 => link.stop(),
                _ => link.command(&["stop"]).unwrap(),
            }
            link.set("volume", &round.to_string());
            wait_for(&engine, "the volume", |s| {
                s.volume_percent == round as f64 && s.source.is_none() && !s.loading
            });
        }
        assert_eq!(events(&link), []);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_source_replaced_before_it_starts_leaves_nothing() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.watch("contrast");
        // Reading these takes the engine longer, while mpv goes on.
        for index in 0..300 {
            link.watch(&format!("track-list/{index}/title"));
        }
        let first = Source::new("media/tracks-1080p60.mkv").with(CONTRAST, 20.);
        for round in 0..100 {
            link.load(&first).unwrap();
            let id = link.load(&"media/does-not-exist.mkv".into()).unwrap();
            wait_for_without_pause(&link, |s| {
                if s.source == Some(id) {
                    let contrast = s.watched.0.get("contrast").cloned().flatten();
                    assert_ne!(contrast.as_deref(), Some("20.000000"), "round {round}");
                }
                s.source == Some(id) && s.error.is_some()
            });
        }
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn settings_stay_known_without_a_source() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.watch("audio-delay");
        let is_known =
            |s: &PlaybackState| s.watched.0.get("audio-delay").is_some_and(Option::is_some);
        for _ in 0..5 {
            link.load(&Source::new("media/does-not-exist.mkv").with(AUDIO_DELAY, 1.))
                .unwrap();
            wait_for(&engine, "the failure", |s| s.error.is_some() && is_known(s));
            link.stop();
            wait_for(&engine, "the stop", |s| s.source.is_none() && is_known(s));
        }
        // The same with nothing to stop.
        link.stop();
        link.set("audio-delay", "2");
        wait_for(&engine, "a change", |s| {
            s.watched.0["audio-delay"].as_deref() == Some("2.000000")
        });
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn subtitles_belong_to_their_source() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.load(&"media/does-not-exist.mkv".into()).unwrap();
        wait_for(&engine, "the failure", |s| s.error.is_some());
        events(&link);
        link.add_subtitle("media/subtitle.srt".as_ref()).unwrap();
        let mut seen = Vec::new();
        wait_for(&engine, "the refusal", |_| {
            seen.extend(events(&link));
            !seen.is_empty()
        });
        assert!(matches!(&seen[..], [PlayerEvent::CommandFailed { .. }]));

        // From a server that answers only once there is another source.
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.srt", server.local_addr().unwrap());
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        link.add_subtitle(url.as_ref()).unwrap();
        let request = server.accept().unwrap();
        let id = link.load(&"media/h264-1080p60.mkv".into()).unwrap();
        wait_for(&engine, "the switch", |s| s.source == Some(id));
        drop((request, server));
        wait_for(&engine, "the next source", |s| {
            s.source == Some(id) && s.position > Some(0.5)
        });
        assert_eq!(events(&link), [PlayerEvent::Loaded { id }]);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_stuck_surface_leaves_no_sound() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        wait_for(&engine, "playback", |s| s.position > Some(0.));
        let (finish, finished) = mpsc::channel();
        engine.shut_down_after(finished);
        let wait = |what, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done() {
                assert!(Instant::now() < deadline, "{what}");
                thread::sleep(Duration::from_millis(10));
            }
        };
        wait("it plays on", &|| {
            let state = link.state();
            state.source.is_none() && state.duration.is_none() && state.muted
        });
        assert!(*link.core.is_live.read().unwrap(), "the surface uses it");
        finish.send(()).unwrap();
        wait("never destroyed", &|| !*link.core.is_live.read().unwrap());
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn a_forgotten_engine_stops() {
        let engine = silent(&[]).unwrap();
        let core = Arc::downgrade(&engine.link.core);
        drop(engine);
        let deadline = Instant::now() + Duration::from_secs(5);
        while core.upgrade().is_some() {
            assert!(Instant::now() < deadline, "it runs on");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_failed_surface_is_the_end() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_failed(&anyhow!("no luck"));
        // As if the app hasn't heard of it yet.
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        let error = PlaybackError::Surface("no luck".into());
        wait_for(&engine, "the error", |s| s.error.is_some());
        thread::sleep(Duration::from_millis(300));
        assert_eq!(link.state().error, Some(error.clone()));
        assert!(!link.state().loading);
        assert_eq!(link.crash(), Some(error.clone()));
        assert_eq!(events(&link), [PlayerEvent::Crashed(error)]);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn a_replaced_source_has_no_more_events() {
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        // Alternates a missing and a valid source, with a varying delay before each
        // is replaced.
        for step in 0..120 {
            let first = ["media/does-not-exist.mkv", "media/tracks-1080p60.mkv"][step % 2];
            link.load(&first.into()).unwrap();
            thread::sleep(Duration::from_micros(step as u64 * 150));
            let last = link.load(&"media/h264-1080p60.mkv".into()).unwrap();
            let mut seen = Vec::new();
            wait_for(&engine, "the last one", |s| {
                seen.extend(events(&link));
                s.source == Some(last) && s.position.is_some()
            });
            assert_eq!(link.state().tracks.len(), 2, "not its tracks");
            seen.extend(events(&link));
            assert_eq!(seen, [PlayerEvent::Loaded { id: last }], "step {step}");
        }
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn settings_are_for_the_player_a_source_or_now() {
        let watch = |link: &Link, names: &[&str]| names.iter().for_each(|name| link.watch(name));
        let value =
            |state: &PlaybackState, name: &str| state.watched.0.get(name).cloned().flatten();
        let is = |name: &'static str, expected: &'static str| {
            move |state: &PlaybackState| {
                value(state, name).and_then(|v| v.parse::<f64>().ok()) == expected.parse().ok()
            }
        };

        assert!(silent(&[SUBTITLE_SCALE.assign(-5.)]).is_err());
        let engine = silent(&[SUBTITLE_SCALE.assign(1.5)]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        watch(&link, &["sub-scale", "audio-delay", "contrast", "chapters"]);
        let first = Source::new("media/tracks-1080p60.mkv")
            .with(CONTRAST, 20.)
            .with(AUDIO_DELAY, 0.25);
        link.load(&first).unwrap();
        wait_for(&engine, "the player's setting", is("sub-scale", "1.5"));
        wait_for(&engine, "the source's settings", |s| {
            is("contrast", "20")(s) && is("audio-delay", "0.25")(s) && is("chapters", "0")(s)
        });

        // The file's name, which `Debug` must not show.
        link.add_subtitle("media/subtitle.srt".as_ref()).unwrap();
        wait_for(&engine, "the subtitles", |s| {
            s.tracks
                .iter()
                .any(|t| t.to_string().contains("subtitle.srt"))
        });
        let shown = format!("{:?}", link.state());
        assert!(!shown.contains("subtitle.srt"), "{shown}");

        link.set("audio-delay", "-0.5");
        link.set("sub-scale", "2");
        wait_for(&engine, "a change during playback", |s| {
            is("audio-delay", "-0.5")(s) && is("sub-scale", "2")(s)
        });
        events(&link);
        link.set("contrast", "1000");
        link.add_subtitle("media/secret.srt".as_ref()).unwrap();
        let mut failed = Vec::new();
        wait_for(&engine, "both to be refused", |_| {
            failed.extend(events(&link));
            failed.len() == 2
        });
        for (event, expected) in failed.iter().zip(["set contrast", "sub-add"]) {
            let PlayerEvent::CommandFailed { command, error } = event else {
                panic!("{event:?}");
            };
            assert_eq!(command, expected);
            assert!(
                !error.contains("secret") && !error.contains("1000"),
                "{error}"
            );
        }

        watch(&link, &["contrast"]);
        link.unwatch("contrast");
        link.unwatch("chapters");
        wait_for(&engine, "one watch less", |s| {
            !s.watched.0.contains_key("chapters")
        });
        assert!(
            link.state().watched.0.contains_key("contrast"),
            "still has one"
        );

        // `Source::with` says that this is not an error.
        let invalid = Source::new("media/h264-1080p60.mkv").with(CONTRAST, 1000.);
        let id = link.load(&invalid).unwrap();
        wait_for(&engine, "it to play anyway", |s| {
            s.source == Some(id) && s.position.is_some()
        });
        assert_eq!(events(&link), [PlayerEvent::Loaded { id }]);

        link.load(&"media/h264-1080p60.mkv".into()).unwrap();
        wait_for(
            &engine,
            "the next source without the old one's settings",
            |s| is("contrast", "0")(s) && is("audio-delay", "0")(s) && is("sub-scale", "2")(s),
        );
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "needs libmpv and scripts/make-test-media.sh"]
    fn every_setting_works_at_every_moment() {
        use crate::settings::*;
        let all = [
            AUDIO_DELAY.assign(0.25),
            AUDIO_CHANNELS.assign(AudioChannels::Stereo),
            SUBTITLE_DELAY.assign(0.25),
            SUBTITLE_SCALE.assign(1.5),
            SUBTITLE_POSITION.assign(90.),
            SUBTITLE_VISIBLE.assign(false),
            SUBTITLE_STYLE.assign(SubtitleStyle::Forced),
            HWDEC.assign(HardwareDecoding::Off),
            DEINTERLACE.assign(Deinterlace::Auto),
            CROP_BARS.assign(0.5),
            BRIGHTNESS.assign(5.),
            CONTRAST.assign(5.),
            REPEAT.assign(Repeat::Forever),
            USER_AGENT.assign("test"),
        ];
        let count = |s: &PlaybackState| {
            let has = |name: &String, value: &String| {
                let Some(Some(found)) = s.watched.0.get(name) else {
                    return false;
                };
                match (found.parse::<f64>(), value.parse::<f64>()) {
                    (Ok(found), Ok(value)) => found == value,
                    _ => found == value,
                }
            };
            all.iter().filter(|(name, value)| has(name, value)).count()
        };
        let watch = |link: &Link| all.iter().for_each(|(name, _)| link.watch(name));
        let video = "media/tracks-1080p60.mkv";

        let engine = silent(&[&all[..], &[MIXER_NAME.assign("test")]].concat()).unwrap();
        watch(engine.link());
        wait_for(&engine, "all at startup", |s| count(s) == all.len());
        assert!(engine.shut_down(Duration::from_secs(3)));

        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        watch(&link);
        link.watch("path");
        let source = all
            .iter()
            .fold(Source::new(video), |source, (name, value)| {
                source.with(Setting::<String>::new(name.clone().leak()), value.clone())
            });
        let id = link.load(&source).unwrap();
        wait_for(&engine, "all for a source", |s| {
            s.position.is_some() && count(s) == all.len()
        });
        assert_eq!(events(&link), [PlayerEvent::Loaded { id }]);

        // While the next one loads, from a server that doesn't answer, there is
        // no value of the source before.
        let source = source
            .with(Setting::<f64>::new("speed"), 1.5)
            .header("X-Of", "the first");
        link.load(&source).unwrap();
        link.watch("http-header-fields");
        let header = |s: &PlaybackState| s.watched.0.get("http-header-fields").cloned().flatten();
        let path = |s: &PlaybackState| s.watched.0.get("path").cloned().flatten();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.mkv", server.local_addr().unwrap());
        for _ in 0..10 {
            wait_for(&engine, "the first one", |s| {
                s.position.is_some() && header(s).is_some() && s.speed == 1.5
            });
            let id = link.load(&url.as_str().into()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut since = None;
            // Without a pause, as mpv has the old values only for a moment.
            while since.is_none_or(|since: Instant| since.elapsed() < Duration::from_millis(50)) {
                let state = link.state();
                if state.source == Some(id) {
                    since.get_or_insert_with(Instant::now);
                    assert_eq!((header(&state), count(&state)), (None, 0));
                    assert_eq!(state.speed, 1.);
                    assert_ne!(path(&state).as_deref(), Some(video));
                    assert!(state.loading, "{:?}", state.error);
                }
                assert!(Instant::now() < deadline, "it doesn't switch");
                thread::yield_now();
            }
            link.load(&source).unwrap();
        }

        let id = link.load(&video.into()).unwrap();
        wait_for(&engine, "none of them", |s| {
            s.source == Some(id) && s.position.is_some() && count(s) == 0
        });
        events(&link);
        all.iter().for_each(|(name, value)| link.set(name, value));
        wait_for(&engine, "all during playback", |s| count(s) == all.len());
        assert_eq!(events(&link), []);
        assert!(engine.shut_down(Duration::from_secs(3)));
    }

    struct Log(Mutex<Vec<String>>);
    static LOG: Log = Log(Mutex::new(Vec::new()));

    impl log::Log for Log {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }

        fn log(&self, record: &log::Record) {
            let line = format!("{}: {}", record.target(), record.args());
            self.0.lock().unwrap().push(line);
        }

        fn flush(&self) {}
    }

    /// Answers every request, with a redirect if `location` is given, and
    /// passes on what was asked.
    fn serve(location: Option<String>) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", listener.local_addr().unwrap());
        let (send, requests) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                while !request.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut request).unwrap() == 0 {
                        break;
                    }
                }
                let head = match &location {
                    Some(location) => format!("302 Found\r\nLocation: {location}"),
                    None => "404 Not Found".into(),
                };
                write!(stream, "HTTP/1.1 {head}\r\nContent-Length: 0\r\n\r\n").unwrap();
                if send.send(request).is_err() {
                    break;
                }
            }
        });
        (address, requests)
    }

    #[test]
    #[ignore = "needs libmpv"]
    fn headers_go_only_with_their_source_and_are_not_logged() {
        log::set_logger(&LOG).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
        let timeout = Duration::from_secs(5);
        let engine = silent(&[]).unwrap();
        let link = engine.link().clone();
        link.surface_ready();
        let (other, other_requests) = serve(None);
        let (first, requests) = serve(Some(other));
        let source = Source::new(format!("{first}films/My%20Film.mkv?key=hush-hush"))
            .header("X-Token", r"a, b\,c; d%20=\e")
            .header("X-Second", "2")
            .header("X-Short", "q7z")
            .header("Authorization", "Bearer do-not-tell");
        link.load(&source).unwrap();
        let request = requests.recv_timeout(timeout).unwrap();
        let has = |request: &str, line: &str| request.lines().any(|l| l == line);
        assert!(has(&request, r"X-Token: a, b\,c; d%20=\e"), "{request}");
        assert!(has(&request, "X-Second: 2"), "{request}");
        assert!(has(&request, "X-Short: q7z"), "{request}");
        // `Source::header` warns about this.
        let redirected = other_requests.recv_timeout(timeout).unwrap();
        assert!(has(&redirected, "X-Second: 2"), "{redirected}");

        wait_for(&engine, "the server's answer", |s| s.error.is_some());
        let (second, requests) = serve(None);
        link.load(&second.as_str().into()).unwrap();
        let request = requests.recv_timeout(timeout).unwrap();
        assert!(!request.contains("X-"), "{request}");

        play_list(&[], &["/hidden-in-playlist.mkv"], false);
        link.set("vo", "null");
        link.load(&"media/tracks-1080p60.mkv".into()).unwrap();
        wait_for(&engine, "a video", |s| s.position > Some(0.));
        // mpv's own messages about these would name it.
        for command in [
            ["vf", "add", "@${filename}:hflip"],
            ["set", "hwdec", "${filename}"],
        ] {
            link.command(&[&["expand-properties"], &command[..]].concat())
                .unwrap();
        }
        link.command(&["set", "contrast", "x"]).unwrap();
        thread::sleep(Duration::from_millis(300));
        let logged = LOG.0.lock().unwrap().join("\n");
        assert!(logged.contains("mpv refused"), "nothing was logged");
        for secret in [
            "http://",
            "127.0.0.1",
            "My Film",
            "My%20",
            "hush",
            "do-not",
            "1080p60",
            "q7z",
            "hidden",
        ] {
            assert!(!logged.contains(secret), "{secret} in {logged}");
        }
        assert!(engine.shut_down(timeout));
    }
}
