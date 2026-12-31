use super::graph::GraphPage;
use gpui_kit::component::{Disableable, Selectable, WindowExt, button::Button, label::Label};
use gpui_kit::gpui::*;
use magnet_core::models::settings::GraphDisplaySettings;

pub(super) fn open(page: WeakEntity<GraphPage>, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| {
        let subscription = page
            .upgrade()
            .map(|p| cx.observe(&p, |_, _, cx| cx.notify()));
        GraphSettingsDialog {
            page: page.clone(),
            _subscription: subscription,
        }
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Graph settings")
            .centered()
            .width(px(440.))
            .child(form.clone())
    });
}

struct GraphSettingsDialog {
    page: WeakEntity<GraphPage>,
    _subscription: Option<Subscription>,
}

type NumberField = (
    &'static str,
    u32,
    u32,
    u32,
    fn(&mut GraphDisplaySettings) -> &mut u32,
);
const NUMBERS: &[NumberField] = &[
    ("Node size", 2, 32, 1, |s| &mut s.node_size),
    ("Link opacity (%)", 0, 100, 5, |s| &mut s.link_opacity),
    ("Link strength (%)", 0, 100, 5, |s| &mut s.link_strength),
    ("Link distance (%)", 0, 100, 5, |s| &mut s.link_distance),
    ("Repulsion (%)", 0, 100, 5, |s| &mut s.repulsion),
    ("Center force (%)", 0, 100, 5, |s| &mut s.center_force),
    ("Minimum similarity (%)", 0, 100, 5, |s| {
        &mut s.min_similarity
    }),
    ("Maximum connections", 1, 32, 1, |s| &mut s.max_connections),
    ("Maximum nodes", 50, 5000, 50, |s| &mut s.max_nodes),
    ("Animation speed", 10, 100, 5, |s| &mut s.animation_speed),
];
type ToggleField = (&'static str, fn(&mut GraphDisplaySettings) -> &mut bool);
const TOGGLES: &[ToggleField] = &[
    ("Show labels when zoomed", |s| &mut s.show_labels),
    ("Show tag links", |s| &mut s.show_tags),
    ("Show folder links", |s| &mut s.show_folders),
    ("Show similarity links", |s| &mut s.show_similarity),
    ("Show isolated nodes", |s| &mut s.show_isolated),
    ("Highlight neighbors", |s| &mut s.highlight_neighbors),
    ("Animate layout", |s| &mut s.animate_layout),
];

impl Render for GraphSettingsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self
            .page
            .upgrade()
            .map(|p| p.read(cx).display_settings().clone())
            .unwrap_or_default();
        let mut body = div()
            .id("graph-settings-body")
            .max_h(px(520.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2();
        for (index, &(label, min, max, step, field)) in NUMBERS.iter().enumerate() {
            let mut value = settings.clone();
            let value = *field(&mut value);
            let minus = self.page.clone();
            let plus = self.page.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(Label::new(label))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(("graph-minus", index))
                                    .label("−")
                                    .disabled(value <= min)
                                    .on_click(move |_, _, cx| {
                                        let _ = minus.update(cx, |page, cx| {
                                            page.change_display(cx, |s| {
                                                let v = field(s);
                                                *v = v.saturating_sub(step).max(min);
                                            })
                                        });
                                    }),
                            )
                            .child(format!("{value}"))
                            .child(
                                Button::new(("graph-plus", index))
                                    .label("+")
                                    .disabled(value >= max)
                                    .on_click(move |_, _, cx| {
                                        let _ = plus.update(cx, |page, cx| {
                                            page.change_display(cx, |s| {
                                                let v = field(s);
                                                *v = v.saturating_add(step).min(max);
                                            })
                                        });
                                    }),
                            ),
                    ),
            );
        }
        for (index, &(label, field)) in TOGGLES.iter().enumerate() {
            let mut value = settings.clone();
            let enabled = *field(&mut value);
            let page = self.page.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(Label::new(label))
                    .child(
                        Button::new(("graph-toggle", index))
                            .label(if enabled { "On" } else { "Off" })
                            .selected(enabled)
                            .on_click(move |_, _, cx| {
                                let _ = page.update(cx, |page, cx| {
                                    page.change_display(cx, |s| {
                                        let v = field(s);
                                        *v = !*v;
                                    })
                                });
                            }),
                    ),
            );
        }
        let mut colors = div().flex().flex_wrap().gap_1();
        for (index, mode) in ["type", "tag", "folder", "cluster"].into_iter().enumerate() {
            let page = self.page.clone();
            colors = colors.child(
                Button::new(("graph-color-mode", index))
                    .label(mode)
                    .selected(settings.color_mode == mode)
                    .on_click(move |_, _, cx| {
                        let _ = page.update(cx, |page, cx| {
                            page.change_display(cx, |s| s.color_mode = mode.into())
                        });
                    }),
            );
        }
        let page = self.page.clone();
        body.child(Label::new("Color by")).child(colors).child(
            Button::new("reset-graph-settings")
                .label("Reset defaults")
                .on_click(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| {
                        page.change_display(cx, |s| *s = GraphDisplaySettings::default())
                    });
                }),
        )
    }
}
