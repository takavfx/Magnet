pub mod browser;
pub mod browser_tabs;
pub mod graph;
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
    tag: bool,
}

pub(crate) fn section_label(name: &'static str) -> SectionLabel {
    SectionLabel { name, tag: false }
}

pub(crate) fn tag_section_label(name: &'static str) -> SectionLabel {
    SectionLabel { name, tag: true }
}

impl gpui_kit::gpui::RenderOnce for SectionLabel {
    fn render(self, _: &mut gpui_kit::gpui::Window, cx: &mut gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
        use gpui_kit::{component::label::Label, gpui::{Styled as _, px}};
        let sizes = typography(cx);
        Label::new(self.name).text_size(px(if self.tag { sizes.tag } else { sizes.heading } as f32))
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
        component::{ActiveTheme as _, Sizable as _},
        gpui::*,
    };
    div()
        .min_w_0()
        .h(px(40.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(toolbar.small().w_full().h_full())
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

/// Shared presentation for tag tree rows in the sidebar and Tag Manager.
pub(crate) fn tag_tree_label(
    name: &str,
    color: Option<&str>,
    expanded: Option<bool>,
    toggle_id: impl Into<gpui_kit::gpui::ElementId>,
    icons_only: bool,
    on_toggle: impl Fn(
        &gpui_kit::gpui::ClickEvent,
        &mut gpui_kit::gpui::Window,
        &mut gpui_kit::gpui::App,
    ) + 'static,
) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::TestSupportExt as _;
    use gpui_kit::component::Icon;
    use gpui_kit::gpui::*;
    use gpui_kit::prelude::FluentBuilder as _;
    let icon = Icon::default().path("icons/tags.svg");
    let icon = if let Some(color) = tag_color(color) {
        icon.text_color(color)
    } else {
        icon
    };
    div()
        .flex()
        .items_center()
        .gap_1()
        .when(!icons_only, |row| {
            row.child(
                div()
                    .id(toggle_id)
                    .w(px(16.))
                    .flex_shrink_0()
                    .when(expanded.is_some(), |toggle| {
                        toggle.cursor_pointer().on_click(on_toggle)
                    })
                    .child(match expanded {
                        Some(true) => "▾",
                        Some(false) => "▸",
                        None => " ",
                    })
                    .test_support(),
            )
        })
        .child(icon)
        .when(!icons_only, |row| row.child(tag_chip(name, color)))
}

pub(crate) fn tag_tree_count(count: i64, color: gpui_kit::gpui::Hsla, cx: &gpui_kit::gpui::App) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::gpui::*;
    div()
        .flex_shrink_0()
        .text_size(px(typography(cx).tag as f32))
        .text_color(color)
        .child(count.to_string())
}
