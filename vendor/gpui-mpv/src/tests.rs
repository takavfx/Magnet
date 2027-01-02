//! Player integration tests using gpui's test platform, libmpv and a mock surface.
//!
//! Generate the required media with `scripts/make-test-media.sh`.

use crate::{
    Error, PlaybackError, PlaybackState, Player, PlayerEvent, PlayerOptions, Source, TrackKind,
    VideoView,
    settings::{SUBTITLE_DELAY, SUBTITLE_SCALE, SUBTITLE_VISIBLE, Setting},
};
use gpui::{
    Bounds, Context, Entity, InteractiveElement as _, IntoElement, Modifiers, ParentElement as _,
    Pixels, Render, StatefulInteractiveElement as _, Styled as _, TestAppContext,
    VisualTestContext, Window, bounds, div, point, prelude::FluentBuilder as _, px, size,
};
use std::{
    cell::RefCell,
    rc::Rc,
    thread,
    time::{Duration, Instant},
};

const TRACKS: &str = "media/tracks-1080p60.mkv";

/// Where the video is in [`TestView`].
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Nowhere,
    Left,
    Right,
}

struct TestView {
    player: Entity<Player>,
    place: Place,
    clicks: u32,
    renders: u32,
}

impl Render for TestView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        // Reading it is what subscribes this view to it.
        let _ = self.player.read(cx).state();
        let video = |id: &'static str| {
            VideoView::new(&self.player).h(px(100.)).child(
                div()
                    .id(id)
                    .absolute()
                    .bottom_0()
                    .size(px(20.))
                    .occlude()
                    .on_click(cx.listener(|this, _, _, _| this.clicks += 1)),
            )
        };
        let half = |id| div().id(id).w(px(200.)).pt(px(30.));
        div()
            .flex()
            .size_full()
            .child(half("left").when(self.place == Place::Left, |half| half.child(video("a"))))
            .child(half("right").when(self.place == Place::Right, |half| half.child(video("b"))))
    }
}

fn silent() -> PlayerOptions {
    let output: Setting<String> = Setting::new("ao");
    PlayerOptions::new().with(output, "null")
}

fn open(cx: &mut TestAppContext) -> (Entity<TestView>, &mut VisualTestContext) {
    // mpv answers from its own threads.
    cx.executor().allow_parking();
    cx.add_window_view(|window, cx| TestView {
        player: Player::open_with(silent(), window, cx).unwrap(),
        place: Place::Left,
        clicks: 0,
        renders: 0,
    })
}

/// Lets the window run until `done`, for up to five seconds.
fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for(
    player: &Entity<Player>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&PlaybackState) -> bool,
) {
    wait_until(cx, what, |cx| player.read_with(cx, |p, _| done(p.state())));
}

fn show(view: &Entity<TestView>, place: Place, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| {
        view.place = place;
        cx.notify();
    });
    cx.run_until_parked();
}

fn area(x: f32) -> Option<Bounds<Pixels>> {
    Some(bounds(point(px(x), px(30.)), size(px(200.), px(100.))))
}

#[gpui::test]
#[ignore = "needs libmpv"]
fn the_surface_follows_the_view(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let seen = player.read_with(cx, |player, _| player.surface().seen.clone());
    cx.run_until_parked();
    assert_eq!(seen.bounds.get(), area(0.));
    show(&view, Place::Nowhere, cx);
    assert_eq!(seen.bounds.get(), None, "left behind");
    show(&view, Place::Left, cx);
    assert_eq!(seen.bounds.get(), area(0.));
    show(&view, Place::Right, cx);
    assert_eq!(seen.bounds.get(), area(200.), "hidden by its old place");
    show(&view, Place::Left, cx);
    assert_eq!(seen.bounds.get(), area(0.), "hidden by its old place");
}

#[gpui::test]
#[ignore = "needs libmpv"]
fn children_take_clicks(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    cx.run_until_parked();
    cx.simulate_click(point(px(10.), px(120.)), Modifiers::default());
    cx.simulate_click(point(px(100.), px(60.)), Modifiers::default());
    assert_eq!(view.read_with(cx, |view, _| view.clicks), 1);
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn views_and_subscribers_hear_of_changes(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&player, move |player, event: &PlayerEvent, cx| {
            // The state has to be as new as the event.
            let tracks = player.read(cx).state().tracks.len();
            events.borrow_mut().push((event.clone(), tracks));
        })
    });
    let id = player.read_with(cx, |player, _| {
        assert_eq!(
            (player.state().volume_percent, player.state().speed),
            (100., 1.)
        );
        // mpv treats the end differently without a picture.
        player.set(Setting::<String>::new("vo"), "null");
        player.pause();
        player.load(Source::new(TRACKS).start(12.)).unwrap()
    });
    wait_for(&player, cx, "a paused start at 12 s", |s| {
        s.paused && !s.loading && s.position.is_some_and(|p| (p - 12.).abs() < 0.3)
    });
    let count = player.read_with(cx, |player, _| player.state().tracks.len());
    assert!(count > 3);
    assert_eq!(*events.borrow(), [(PlayerEvent::Loaded { id }, count)]);

    let renders = view.read_with(cx, |view, _| view.renders);
    player.read_with(cx, |player, _| player.set_volume_percent(40.));
    wait_for(&player, cx, "the volume", |s| s.volume_percent == 40.);
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.renders) > renders);

    player.read_with(cx, |player, _| player.seek_to_progress(0.5));
    wait_for(&player, cx, "the middle", |s| {
        s.progress().is_some_and(|p| (p - 0.5).abs() < 0.01)
    });
    player.read_with(cx, |player, _| {
        player.seek_to_progress(2.);
        player.play();
    });
    wait_for(&player, cx, "the end", |s| s.ended);
    wait_until(cx, "the event", |_| events.borrow().len() == 2);
    assert_eq!(events.borrow()[1].0, PlayerEvent::Ended { id });

    // As an app does for a playlist.
    player.read_with(cx, |player, _| player.load(TRACKS).unwrap());
    wait_for(&player, cx, "the next one to play", |s| {
        !s.ended && s.position.is_some_and(|p| (0.2..5.).contains(&p))
    });
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn tracks_and_settings_change_during_playback(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    player.read_with(cx, |player, _| player.load(TRACKS).unwrap());
    wait_for(&player, cx, "the tracks", |s| !s.tracks.is_empty());

    let subtitle = player.read_with(cx, |player, _| {
        let state = player.state();
        state.tracks_of(TrackKind::Subtitle).last().unwrap().clone()
    });
    player.read_with(cx, |player, _| player.select_track(&subtitle));
    wait_for(&player, cx, "the last subtitle", |s| {
        s.selected_track(TrackKind::Subtitle).map(|t| t.id) == Some(subtitle.id)
    });
    player.read_with(cx, |player, _| player.deselect_track(TrackKind::Subtitle));
    wait_for(&player, cx, "no subtitle", |s| {
        s.selected_track(TrackKind::Subtitle).is_none()
    });

    let (delay, visible) = player.read_with(cx, |player, _| {
        (player.watch(SUBTITLE_DELAY), player.watch(SUBTITLE_VISIBLE))
    });
    player.read_with(cx, |player, _| {
        assert_eq!(player.get(&delay), None, "no answer yet");
        player.adjust(SUBTITLE_DELAY, 0.5);
        player.adjust(SUBTITLE_DELAY, -0.75);
        player.toggle(SUBTITLE_VISIBLE);
    });
    wait_until(cx, "the settings", |cx| {
        player.read_with(cx, |player, _| {
            player.get(&delay) == Some(-0.25) && player.get(&visible) == Some(false)
        })
    });
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn failures_have_a_type(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    for (source, expected) in [
        ("media/no-such-file.mkv", PlaybackError::Unreadable),
        ("Cargo.toml", PlaybackError::UnknownFormat),
        ("media/subtitle.srt", PlaybackError::NothingToPlay),
    ] {
        player.read_with(cx, |player, _| player.load(source).unwrap());
        wait_for(&player, cx, source, |s| {
            s.error.as_ref() == Some(&expected) && !s.loading
        });
    }
    player.read_with(cx, |player, _| player.load(TRACKS).unwrap());
    wait_for(&player, cx, "recovery", |s| {
        s.error.is_none() && s.position.is_some()
    });

    player.read_with(cx, |player, _| {
        assert!(matches!(player.load("a\0b"), Err(Error::InvalidText)));
        let source = Source::new(TRACKS).header("", "");
        assert!(matches!(player.load(source), Err(Error::InvalidHeader)));
    });
    cx.update(|window, cx| {
        let options = silent().with(SUBTITLE_SCALE, -5.);
        assert!(Player::open_with(options, window, cx).is_err());
        // The variable overrides the configured path.
        if std::env::var_os("GPUI_MPV_LIBMPV").is_some() {
            return;
        }
        let options = silent().libmpv("/nowhere/libmpv");
        let Err(Error::LibmpvNotFound { tried }) = Player::open_with(options, window, cx) else {
            panic!("expected the configured libmpv path to be used");
        };
        assert_eq!(tried, ["/nowhere/libmpv"]);
    });
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn the_display_stays_on_only_while_playing(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let seen = player.read_with(cx, |player, _| player.surface().seen.clone());
    // Without a picture mpv would play only the sound, which needs no display.
    let output: Setting<String> = Setting::new("vo");
    player.read_with(cx, |player, _| player.set(output, "null"));
    assert!(!seen.awake.get());
    type Step = (&'static str, bool, fn(&Player));
    let steps: [Step; 5] = [
        ("playing", true, |player| _ = player.load(TRACKS).unwrap()),
        ("paused", false, Player::pause),
        ("playing again", true, Player::play),
        ("stopped", false, Player::stop),
        ("another one", true, |player| {
            _ = player.load(TRACKS).unwrap()
        }),
    ];
    for (what, awake, step) in steps {
        player.read_with(cx, |player, _| step(player));
        wait_until(cx, what, |_| seen.awake.get() == awake);
    }
}

#[gpui::test]
#[ignore = "needs libmpv"]
fn a_player_ends_with_its_window_or_when_dropped(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let seen = |player: &Entity<Player>, cx: &mut VisualTestContext| {
        player.read_with(cx, |player, _| player.surface().seen.clone())
    };
    let (first, other) = (
        seen(&player, cx),
        cx.update(|window, cx| Player::open_with(silent(), window, cx).unwrap()),
    );
    let second = seen(&other, cx);

    cx.update(|_, _| drop(other));
    cx.run_until_parked();
    assert!(second.is_shut_down.get(), "still running after the drop");
    assert!(!first.is_shut_down.get(), "it was another player's");

    cx.update(|window, _| window.remove_window());
    cx.cx.run_until_parked();
    assert!(first.is_shut_down.get(), "still running without a window");
    // A player handle can outlive its window.
    player.read_with(&cx.cx, |player, _| {
        player.play();
        assert!(matches!(player.load(TRACKS), Err(Error::Closed)));
        assert!(player.state().error.is_none());
        assert_eq!(player.presentation_stats().drawn, 0);
    });
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn a_stuck_surface_does_not_keep_the_window(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    player.read_with(cx, |player, _| player.load(TRACKS).unwrap());
    wait_for(&player, cx, "playback", |s| s.position > Some(0.));
    let (finish, finished) = std::sync::mpsc::channel();
    player.read_with(cx, |player, _| {
        player.surface().seen.stuck.set(Some(finished));
    });
    cx.update(|window, _| window.remove_window());
    cx.cx.run_until_parked();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !player.read_with(&cx.cx, |player, _| {
        player.state().muted && player.state().source.is_none()
    }) {
        assert!(Instant::now() < deadline, "it plays on");
        thread::sleep(Duration::from_millis(5));
        cx.cx.run_until_parked();
    }
    finish.send(()).unwrap();
}

/// Files on Linux can have such names, and mpv takes them.
#[cfg(target_os = "linux")]
#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn paths_do_not_have_to_be_text(cx: &mut TestAppContext) {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};
    let name = format!("gpui-mpv-{}-", std::process::id());
    let name = [name.as_bytes(), b"\xff.mkv"].concat();
    let path = std::env::temp_dir().join(OsStr::from_bytes(&name));
    std::os::unix::fs::symlink(std::fs::canonicalize(TRACKS).unwrap(), &path).unwrap();

    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    player.read_with(cx, |player, _| player.load(&path).unwrap());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        wait_for(&player, cx, "playback", |s| s.position.is_some());
    }));
    std::fs::remove_file(&path).unwrap();
    result.unwrap();
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn an_event_comes_with_its_state(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let tracks = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let tracks = tracks.clone();
        cx.subscribe(&player, move |player, _: &PlayerEvent, cx| {
            tracks
                .borrow_mut()
                .push(player.read(cx).state().tracks.len());
        })
    });
    player.update(cx, |player, cx| {
        player.load(TRACKS).unwrap();
        // It loads after the player has last looked at the state.
        let deadline = Instant::now() + Duration::from_secs(5);
        while player.link.state().tracks.is_empty() {
            assert!(Instant::now() < deadline, "it doesn't load");
            thread::sleep(Duration::from_millis(5));
        }
        // The event comes right after the state.
        thread::sleep(Duration::from_millis(50));
        assert!(player.state().tracks.is_empty());
        assert!(player.deliver(cx));
    });
    assert_eq!(*tracks.borrow(), [4]);
}

#[gpui::test]
#[ignore = "needs libmpv and scripts/make-test-media.sh"]
fn events_of_a_replaced_source_are_not_delivered(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    let events = Rc::new(RefCell::new(Vec::new()));
    let _subscription = cx.update(|_, cx| {
        let events = events.clone();
        cx.subscribe(&player, move |_, event: &PlayerEvent, _| {
            events.borrow_mut().push(event.clone());
        })
    });
    let id = player.read_with(cx, |player, _| {
        player.load("media/does-not-exist.mkv").unwrap();
        // mpv tells that it failed, but the app doesn't get to run.
        thread::sleep(Duration::from_millis(500));
        player.load(TRACKS).unwrap()
    });
    wait_until(cx, "an event", |_| !events.borrow().is_empty());
    assert_eq!(*events.borrow(), [PlayerEvent::Loaded { id }]);

    // The same when a subscriber replaces it, with more events on their way.
    events.borrow_mut().clear();
    let _loads_another = cx.update(|_, cx| {
        let mut is_first = true;
        cx.subscribe(&player, move |player, event: &PlayerEvent, cx| {
            if matches!(event, PlayerEvent::CommandFailed { .. }) && is_first {
                is_first = false;
                player.read(cx).load(TRACKS).unwrap();
            }
        })
    });
    let id = player.read_with(cx, |player, _| {
        player.command(&["no-such-command"]).unwrap();
        let id = player.load("media/does-not-exist.mkv").unwrap();
        thread::sleep(Duration::from_millis(500));
        id
    });
    wait_until(cx, "the other one", |_| events.borrow().len() == 2);
    let events = events.borrow();
    assert!(matches!(events[0], PlayerEvent::CommandFailed { .. }));
    assert!(matches!(events[1], PlayerEvent::Loaded { id: other } if other != id));
}

#[gpui::test]
#[ignore = "needs libmpv"]
fn a_crashed_player_refuses(cx: &mut TestAppContext) {
    let (view, cx) = open(cx);
    let player = view.read_with(cx, |view, _| view.player.clone());
    player.read_with(cx, |player, _| player.command(&["quit"]).unwrap());
    wait_for(&player, cx, "the error", |s| s.error.is_some());
    player.read_with(cx, |player, _| {
        assert!(matches!(player.load(TRACKS), Err(Error::Crashed(_))));
        assert!(matches!(player.add_subtitle("x"), Err(Error::Crashed(_))));
        assert!(matches!(player.command(&["stop"]), Err(Error::Crashed(_))));
    });
}
