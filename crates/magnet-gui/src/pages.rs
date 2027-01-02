pub mod browser;
pub mod browser_tabs;
pub mod graph;
mod filter_history;
mod graph_layout;
mod graph_settings;
mod local_graph;
mod missing_files;
mod move_files;
pub mod settings;
mod tag_picker;
pub mod tags;

#[derive(Default)]
struct Typography(magnet_core::models::settings::TypographySettings);
impl gpui_kit::gpui::Global for Typography {}

pub(crate) struct LocalGraphDepth(u32);
impl gpui_kit::gpui::Global for LocalGraphDepth {}

pub(crate) fn local_graph_depth(cx: &gpui_kit::gpui::App) -> u32 {
    cx.try_global::<LocalGraphDepth>().map_or(2, |depth| depth.0)
}

pub(crate) fn set_local_graph_depth(depth: u32, cx: &mut gpui_kit::gpui::App) {
    let depth = if depth == 0 { 3 } else { depth.min(3) };
    if local_graph_depth(cx) != depth {
        cx.set_global(LocalGraphDepth(depth));
    }
}

pub(crate) fn typography(cx: &gpui_kit::gpui::App) -> magnet_core::models::settings::TypographySettings {
    cx.try_global::<Typography>().map(|t| t.0.clone()).unwrap_or_default()
}

pub(crate) fn set_typography(value: &magnet_core::models::settings::TypographySettings, cx: &mut gpui_kit::gpui::App) {
    if typography(cx) != *value {
        cx.set_global(Typography(value.clone()));
    }
}

#[derive(gpui_kit::gpui::IntoElement)]
pub(crate) struct SectionLabel {
    name: &'static str,
    size: SectionLabelSize,
}

enum SectionLabelSize {
    Heading,
    Panel,
    Secondary,
}

pub(crate) fn section_label(name: &'static str) -> SectionLabel {
    SectionLabel { name, size: SectionLabelSize::Heading }
}

pub(crate) fn tag_section_label(name: &'static str) -> SectionLabel {
    SectionLabel { name, size: SectionLabelSize::Panel }
}

pub(crate) fn secondary_section_label(name: &'static str) -> SectionLabel {
    SectionLabel { name, size: SectionLabelSize::Secondary }
}

pub(crate) fn tag_tree_scroll(
    id: &'static str,
    handle: &gpui_kit::gpui::ScrollHandle,
    rows: Vec<gpui_kit::gpui::AnyElement>,
) -> gpui_kit::gpui::Div {
    use gpui_kit::gpui::*;
    vertical_scroll_area(
        id,
        handle,
        div().pr(px(10.)).pb_2().children(rows),
    )
}

pub(crate) fn vertical_scroll_area(
    id: &'static str,
    handle: &gpui_kit::gpui::ScrollHandle,
    content: gpui_kit::gpui::Div,
) -> gpui_kit::gpui::Div {
    use gpui_kit::{
        component::scroll::{Scrollbar, ScrollbarMode},
        gpui::*,
    };
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(
            content
                .size_full()
                .id(id)
                .track_scroll(handle)
                .overflow_y_scroll(),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::vertical(handle)
                    .id((id, 1usize))
                    .viewport_from_layout()
                    .mode(ScrollbarMode::Always),
            ),
        )
}

impl gpui_kit::gpui::RenderOnce for SectionLabel {
    fn render(self, _: &mut gpui_kit::gpui::Window, cx: &mut gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
        use gpui_kit::{component::label::Label, gpui::{Styled as _, px}};
        let sizes = typography(cx);
        let size = match self.size {
            SectionLabelSize::Heading => sizes.heading,
            SectionLabelSize::Panel => sizes.ui,
            SectionLabelSize::Secondary => sizes.secondary,
        };
        Label::new(self.name).text_size(px(size as f32))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Page {
    Browser,
    Tags,
    Settings,
    Graph,
}

// Keep actions on the Kit button so focus, sizing and theme follow the component library.
macro_rules! control {
    ($id:expr, $label:expr, $handler:expr) => {
        gpui_kit::component::button::Button::new($id)
            .label($label)
            .on_click($handler)
    };
    ($id:expr, $label:expr, $handler:expr, $variant:ident) => {{
        use gpui_kit::component::button::ButtonVariants as _;
        gpui_kit::component::button::Button::new($id)
            .$variant()
            .label($label)
            .on_click($handler)
    }};
}
pub(crate) use control;

pub(crate) const TAG_COLORS: &[(&str, &str)] = &[
    ("Neutral", ""),
    ("Red", "#EF4444"),
    ("Orange", "#F97316"),
    ("Amber", "#F59E0B"),
    ("Yellow", "#EAB308"),
    ("Lime", "#84CC16"),
    ("Green", "#22C55E"),
    ("Emerald", "#10B981"),
    ("Teal", "#14B8A6"),
    ("Cyan", "#06B6D4"),
    ("Sky", "#0EA5E9"),
    ("Blue", "#3B82F6"),
    ("Indigo", "#6366F1"),
    ("Violet", "#8B5CF6"),
    ("Purple", "#A855F7"),
    ("Fuchsia", "#D946EF"),
    ("Pink", "#EC4899"),
    ("Rose", "#F43F5E"),
];

pub(crate) fn tag_color(color: Option<&str>) -> Option<gpui_kit::gpui::Hsla> {
    use gpui_kit::gpui::rgb;
    color
        .and_then(|s| {
            let hex = s.trim().trim_start_matches('#');
            (hex.len() == 6)
                .then(|| u32::from_str_radix(hex, 16).ok())
                .flatten()
        })
        .map(|value| rgb(value).into())
}

#[derive(Default)]
pub(crate) struct GraphAppearance(pub magnet_core::models::settings::GraphNodeColors);

impl gpui_kit::gpui::Global for GraphAppearance {}

pub(crate) fn set_graph_appearance(
    colors: &magnet_core::models::settings::GraphNodeColors,
    cx: &mut gpui_kit::gpui::App,
) {
    if cx
        .try_global::<GraphAppearance>()
        .is_none_or(|current| current.0 != *colors)
    {
        cx.set_global(GraphAppearance(colors.clone()));
    }
}

pub(crate) fn graph_node_color(kind: &str, cx: &gpui_kit::gpui::App) -> gpui_kit::gpui::Hsla {
    use gpui_kit::component::ActiveTheme as _;
    let defaults = GraphAppearance::default();
    let colors = &cx.try_global::<GraphAppearance>().unwrap_or(&defaults).0;
    let dark = cx.theme().is_dark();
    let hex = match (kind, dark) {
        ("directory", true) => &colors.folder_dark,
        ("directory", false) => &colors.folder_light,
        (_, true) => &colors.file_dark,
        (_, false) => &colors.file_light,
    };
    tag_color(Some(hex)).unwrap_or(cx.theme().muted_foreground)
}

pub(crate) fn visible_tag_tree(
    tree: impl IntoIterator<Item = magnet_core::models::tag::TagTreeNode>,
    closed: &std::collections::HashSet<i64>,
) -> Vec<(magnet_core::models::tag::TagTreeNode, bool)> {
    let mut hidden_below = None;
    tree.into_iter()
        .filter_map(|node| {
            if hidden_below.is_some_and(|depth| node.depth > depth) {
                return None;
            }
            let expanded = !closed.contains(&node.tag.id);
            hidden_below = (node.has_children && !expanded).then_some(node.depth);
            Some((node, expanded))
        })
        .collect()
}

/// The toolbar sits flush below the workspace tabs on every page.
pub(crate) fn toolbar_frame(
    toolbar: gpui_kit::component::toolbar::Toolbar,
    cx: &gpui_kit::gpui::App,
) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::{
        component::{ActiveTheme as _, Sizable as _, Size},
        gpui::*,
    };
    div()
        .min_w_0()
        .h(px(48.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            toolbar
                .with_size(Size::Medium)
                .w_full()
                .h_full()
                .min_h_0()
                .px_2()
                .py_1()
                .gap_2()
                .text_size(px(typography(cx).ui as f32)),
        )
}

/// Render library tags consistently with the Kit's Tag component.
#[derive(gpui_kit::gpui::IntoElement)]
pub(crate) struct TagChip {
    name: String,
    color: Option<String>,
    scale: f32,
    outline: bool,
    subdued: bool,
    children: Vec<gpui_kit::gpui::AnyElement>,
}

impl gpui_kit::gpui::ParentElement for TagChip {
    fn extend(&mut self, elements: impl IntoIterator<Item = gpui_kit::gpui::AnyElement>) {
        self.children.extend(elements);
    }
}

impl TagChip {
    pub(crate) fn outline(mut self) -> Self {
        self.outline = true;
        self
    }

    pub(crate) fn subdued(mut self) -> Self {
        self.subdued = true;
        self
    }
}

pub(crate) fn tag_chip(name: &str, color: Option<&str>) -> TagChip {
    scaled_tag_chip(name, color, 1.)
}

pub(crate) fn scaled_tag_chip(
    name: &str,
    color: Option<&str>,
    scale: f32,
) -> TagChip {
    TagChip { name: name.into(), color: color.map(str::to_owned), scale, outline: false, subdued: false, children: Vec::new() }
}

impl gpui_kit::gpui::RenderOnce for TagChip {
    fn render(self, _: &mut gpui_kit::gpui::Window, cx: &mut gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::component::{Sizable as _, tag::Tag};
    use gpui_kit::gpui::{Hsla, ParentElement as _, Styled as _, px};
    let tag = if let Some(color) = tag_color(self.color.as_deref()) {
        if self.subdued {
            Tag::custom(
                Hsla { a: 0.08, ..color },
                Hsla { a: 0.80, ..color },
                Hsla { a: 0.30, ..color },
            )
        } else {
            Tag::custom(Hsla { a: 0.16, ..color }, color, Hsla { a: 0.45, ..color })
        }
    } else {
        Tag::secondary().outline()
    };
    let tag = if self.outline { tag.outline() } else { tag };
    tag.small()
        .text_size(px(typography(cx).tag as f32 * self.scale))
        .rounded(px(4.))
        .px(px(6. * self.scale))
        .py(px(1. * self.scale))
        .child(self.name)
        .children(self.children)
    }
}

pub(crate) const TAG_TREE_ROW_HEIGHT: gpui_kit::gpui::Pixels = gpui_kit::gpui::px(24.);

#[derive(gpui_kit::gpui::IntoElement)]
pub(crate) struct TreeToggle {
    id: gpui_kit::gpui::ElementId,
    expanded: Option<bool>,
    toggle: std::rc::Rc<dyn Fn(bool, &mut gpui_kit::gpui::App)>,
}

pub(crate) fn tree_toggle(
    id: impl Into<gpui_kit::gpui::ElementId>,
    expanded: Option<bool>,
    toggle: impl Fn(bool, &mut gpui_kit::gpui::App) + 'static,
) -> TreeToggle {
    TreeToggle { id: id.into(), expanded, toggle: std::rc::Rc::new(toggle) }
}

impl gpui_kit::gpui::RenderOnce for TreeToggle {
    fn render(self, window: &mut gpui_kit::gpui::Window, cx: &mut gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
        use gpui_kit::gpui::*;
        use gpui_kit::component::{Icon, IconName, Sizable as _};
        use gpui_kit::prelude::FluentBuilder as _;
        use std::{cell::Cell, rc::Rc, time::Duration};
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| {
            (Rc::new(Cell::new(None::<Bounds<Pixels>>)), Rc::new(Cell::new(false)))
        });
        let (bounds, pending) = state.read(cx).clone();
        let measure = bounds.clone();
        let click = self.toggle.clone();
        let expand = self.toggle.clone();
        div().id(self.id).test_support().relative().w(px(20.)).h(px(20.)).flex_shrink_0()
            .flex().items_center().justify_center().text_size(px(17.))
            .when(self.expanded.is_some(), |el| el.cursor_pointer()
                .on_click(move |_, _, cx| { cx.stop_propagation(); click(false, cx); }))
            .when(self.expanded == Some(false), |el| el.on_mouse_move(move |_, window, cx| {
                if !cx.has_active_drag() || pending.replace(true) { return; }
                let bounds = bounds.clone();
                let pending = pending.clone();
                let expand = expand.clone();
                window.spawn(cx, async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    pending.set(false);
                    let _ = cx.update(|window, cx| {
                        if cx.has_active_drag() && bounds.get().is_some_and(|b| b.contains(&window.mouse_position())) {
                            expand(true, cx);
                        }
                    });
                }).detach();
            }))
            .when_some(self.expanded, |el, expanded| el.child(
                Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight })
                    .with_size(px(16.))
            ))
            .child(canvas(move |bounds, _, _| { measure.set(Some(bounds)); }, |_, _, _, _| {})
                .absolute().inset_0())
    }
}

/// Shared presentation for tag tree rows in the sidebar and Tag Manager.
pub(crate) fn tag_tree_label(
    name: &str,
    color: Option<&str>,
    expanded: Option<bool>,
    toggle_id: impl Into<gpui_kit::gpui::ElementId>,
    icons_only: bool,
    scale: f32,
    on_toggle: impl Fn(bool, &mut gpui_kit::gpui::App) + 'static,
) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::component::{Icon, Sizable as _};
    use gpui_kit::gpui::*;
    use gpui_kit::prelude::FluentBuilder as _;
    let icon = Icon::default().path("icons/tags.svg").with_size(px(16. * scale.min(1.5)));
    let icon = if let Some(color) = tag_color(color) {
        icon.text_color(color)
    } else {
        icon
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12. * scale))
        .when(!icons_only, |row| {
            row.child(tree_toggle(toggle_id, expanded, on_toggle))
        })
        .child(icon)
        .when(!icons_only, |row| row.child(scaled_tag_chip(name, color, scale)))
}

pub(crate) fn tag_tree_count(count: i64, color: gpui_kit::gpui::Hsla, cx: &gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::gpui::*;
    div()
        .flex_shrink_0()
        .text_size(px(typography(cx).tag as f32))
        .text_color(color)
        .child(count.to_string())
}
