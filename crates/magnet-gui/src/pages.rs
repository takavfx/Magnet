pub mod browser;
pub mod browser_tabs;
pub mod graph;
mod local_graph;
mod missing_files;
pub mod settings;
mod tag_picker;
pub mod tags;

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
    toolbar: impl gpui_kit::gpui::IntoElement,
    cx: &gpui_kit::gpui::App,
) -> impl gpui_kit::gpui::IntoElement {
    use gpui_kit::{component::ActiveTheme as _, gpui::*};
    div()
        .min_w_0()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(toolbar)
}

/// Render library tags consistently with the Kit's Tag component.
pub(crate) fn tag_chip(name: &str, color: Option<&str>) -> gpui_kit::component::tag::Tag {
    use gpui_kit::component::{Sizable as _, tag::Tag};
    use gpui_kit::gpui::{Hsla, ParentElement as _, Styled as _, px};

    let tag = if let Some(color) = tag_color(color) {
        Tag::custom(Hsla { a: 0.16, ..color }, color, Hsla { a: 0.45, ..color })
    } else {
        Tag::secondary().outline()
    };
    tag.small().rounded(px(4.)).px_2().child(name.to_owned())
}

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
