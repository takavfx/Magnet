//! Manual playback probe: set MAGNET_MPV_TEST_VIDEO and GPUI_MPV_LIBMPV.
use gpui_kit::{component::Root, gpui::*};

struct Probe {
    player: Entity<gpui_mpv::Player>,
    _observer: Subscription,
}

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui_mpv::VideoView::new(&self.player)
    }
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        let path = std::env::var("MAGNET_MPV_TEST_VIDEO").expect("test video path");
        cx.open_window(WindowOptions::default(), move |window, cx| {
            let view = cx.new(|cx| {
                let player = gpui_mpv::Player::open(window, cx).expect("open player");
                player.read(cx).load(path).expect("load video");
                let observer = cx.observe(&player, |_, _, cx| cx.notify());
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(800))
                        .await;
                    let _ = this.update(cx, |probe: &mut Probe, cx| {
                        let player = probe.player.read(cx);
                        eprintln!("Playback: {:?}", player.state());
                        player.pause();
                        player.seek_to(1.);
                        player.play();
                    });
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(800))
                        .await;
                    let _ = this.update(cx, |probe, cx| {
                        eprintln!("After seek: {:?}", probe.player.read(cx).state());
                        cx.quit();
                    });
                })
                .detach();
                Probe {
                    player,
                    _observer: observer,
                }
            });
            cx.new(|cx| Root::new(view, window, cx))
        })
        .detach_and_log_err(cx);
    });
}
