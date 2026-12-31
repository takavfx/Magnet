use super::browser::BrowserPage;
use gpui_kit::component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, PopupMenuItem},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::{file::PreviewKind, graph::GraphData, tag::Tag},
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

// The center stays fixed; shared tags and files occupy separate rings.
fn seeds(graph: &GraphData) -> Vec<(f32, f32)> {
    let tags = graph.nodes.iter().filter(|n| n.node_type == "tag").count();
    let files = graph.nodes.len().saturating_sub(tags + 1);
    let mut tag = 0;
    let mut file = 0;
    graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            if i == 0 {
                return (0.5, 0.5);
            }
            let (index, count, radius) = if node.node_type == "tag" {
                let index = tag;
                tag += 1;
                (index, tags, 0.25)
            } else {
                let index = file;
                file += 1;
                (index, files, 0.41)
            };
            let angle = std::f32::consts::TAU * index as f32 / count.max(1) as f32
                - std::f32::consts::FRAC_PI_2;
            (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin())
        })
        .collect()
}

pub(super) fn positions(graph: &GraphData) -> Vec<(f32, f32)> {
    use force_graph::{ForceGraph, NodeData};
    let mut simulation = <ForceGraph>::new(Default::default());
    let indices: Vec<_> = seeds(graph)
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| {
            simulation.add_node(NodeData {
                x: x * 400.,
                y: y * 400.,
                is_anchor: i == 0,
                ..Default::default()
            })
        })
        .collect();
    let by_id: HashMap<_, _> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    for edge in &graph.edges {
        if let (Some(&a), Some(&b)) = (
            by_id.get(edge.source.as_str()),
            by_id.get(edge.target.as_str()),
        ) {
            if a != b {
                simulation.add_edge(indices[a], indices[b], Default::default());
            }
        }
    }
    for _ in 0..40 {
        simulation.update(0.01);
    }
    let mut points = vec![(0., 0.); indices.len()];
    simulation.visit_nodes(|node| {
        let i = node.index().index();
        points[i] = (node.x() - 200., node.y() - 200.);
    });
    let extent = points
        .iter()
        .fold(1f32, |m, (x, y)| m.max(x.abs()).max(y.abs()));
    for (x, y) in &mut points {
        *x = 0.5 + *x / extent * 0.4;
        *y = 0.5 + *y / extent * 0.4;
    }
    points
}

pub(super) fn render(
    graph: Option<&GraphData>,
    points: &[(f32, f32)],
    tags: &[Tag],
    core: Option<Arc<MagnetCore>>,
    error: Option<&str>,
    selection: Option<&String>,
    focus: Option<&str>,
    cx: &mut Context<BrowserPage>,
) -> impl IntoElement {
    let mut container = div().size_full().min_h_0().flex().flex_col().gap_2().when(
        selection.map(String::as_str) != focus && selection.is_some(),
        |el| {
            let path = selection.cloned();
            el.child(
                Button::new("graph-return")
                    .ghost()
                    .xsmall()
                    .label("Return")
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.focus_local_graph(path.clone(), cx)),
                    ),
            )
        },
    );
    let Some(graph) = graph else {
        return container.child(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(error.map(str::to_owned).unwrap_or_else(|| {
                    if selection.is_some() {
                        "Loading graph…".into()
                    } else {
                        "Select one file to show its local graph.".into()
                    }
                })),
        );
    };
    let points = points.to_vec();
    let index: HashMap<_, _> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.id.as_str(), i))
        .collect();
    let edges: Vec<_> = graph
        .edges
        .iter()
        .filter_map(|edge| {
            Some((
                *index.get(edge.source.as_str())?,
                *index.get(edge.target.as_str())?,
            ))
        })
        .collect();
    let line_points = points.clone();
    let edge_color = Hsla {
        a: 0.55,
        ..cx.theme().muted_foreground
    };
    let active = cx.theme().primary;
    let tag_color = cx.theme().muted_foreground;
    let file_color = cx.theme().foreground;
    let lines = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (a, b) in edges {
                let (ax, ay) = line_points[a];
                let (bx, by) = line_points[b];
                let mut line = PathBuilder::stroke(px(1.));
                line.move_to(point(
                    bounds.origin.x + bounds.size.width * ax,
                    bounds.origin.y + bounds.size.height * ay,
                ));
                line.line_to(point(
                    bounds.origin.x + bounds.size.width * bx,
                    bounds.origin.y + bounds.size.height * by,
                ));
                if let Ok(path) = line.build() {
                    window.paint_path(path, edge_color);
                }
            }
        },
    )
    .absolute()
    .size_full();
    let nodes = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            let (x, y) = points[i];
            let label = node.label.clone();
            let path = node.id.strip_prefix("path:").map(str::to_owned);
            let tag_id = (node.node_type == "tag")
                .then(|| {
                    node.id
                        .strip_prefix("tag:")
                        .and_then(|id| id.parse::<i64>().ok())
                })
                .flatten();
            let color = tag_id
                .and_then(|id| tags.iter().find(|tag| tag.id == id))
                .and_then(|tag| super::tag_color(tag.color.as_deref()))
                .unwrap_or(tag_color);
            let clickable = i != 0 && node.node_type == "file" && path.is_some();
            let diameter = if i == 0 { 14. } else { 9. };
            let target = cx.entity().downgrade();
            let menu_path = path.clone();
            let preview_path = path.clone();
            let preview_core = core.clone();
            let node_color = if i == 0 {
                active
            } else if tag_id.is_some() {
                color
            } else {
                file_color
            };
            div()
                .id(("local-node", i))
                .debug_selector(move || format!("local-graph-node-{i}"))
                .absolute()
                .left(relative(x))
                .top(relative(y))
                .ml(px(-11.))
                .mt(px(-11.))
                .w(px(22.))
                .h(px(22.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w(px(diameter))
                        .h(px(diameter))
                        .rounded_full()
                        .bg(node_color),
                )
                .tooltip(move |window, cx| {
                    if let Some(path) = preview_path.clone()
                        && let Some(core) = preview_core.clone()
                    {
                        cx.new(|cx| GraphPreview::new(label.clone(), path, core, cx))
                            .into()
                    } else {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    }
                })
                .when(clickable, |el| {
                    el.cursor_pointer().on_click(
                        cx.listener(move |this, _, _, cx| this.focus_local_graph(path.clone(), cx)),
                    )
                })
                .context_menu(move |menu, _, _| {
                    if let Some(id) = tag_id {
                        let target = target.clone();
                        menu.item(PopupMenuItem::new("Show files with this tag").on_click(
                            move |_, window, cx| {
                                let _ = target
                                    .update(cx, |page, cx| page.open_tag_files(id, window, cx));
                            },
                        ))
                    } else if let Some(path) = menu_path.clone() {
                        let target = target.clone();
                        let open_path = path.clone();
                        let open_target = target.clone();
                        let menu = menu.item(PopupMenuItem::new("Open in New Tab").on_click(
                            move |_, _, cx| {
                                let _ = open_target.update(cx, |page, cx| {
                                    page.request_file_tab(open_path.clone(), cx)
                                });
                            },
                        ));
                        menu.item(
                            PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| {
                                let _ = target.update(cx, |page, cx| page.reveal_path(&path, cx));
                            }),
                        )
                    } else {
                        menu
                    }
                })
        })
        .collect::<Vec<_>>();
    container = container.child(
        div()
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .rounded_md()
            .bg(cx.theme().muted)
            .child(lines)
            .children(nodes),
    );
    if graph.nodes.len() == 1 {
        container = container.child(div().text_sm().child("No tags or related files."));
    }
    container
}

struct GraphPreview {
    label: String,
    image: Option<PathBuf>,
}

impl GraphPreview {
    fn new(label: String, path: String, core: Arc<MagnetCore>, cx: &mut Context<Self>) -> Self {
        let task = cx
            .background_executor()
            .spawn(async move { core.get_file_preview(&path) });
        cx.spawn(async move |this, cx| {
            let preview = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(preview) = preview {
                    this.image = preview
                        .thumbnail_path
                        .or_else(|| {
                            (preview.preview_kind == PreviewKind::Image).then_some(preview.path)
                        })
                        .map(PathBuf::from);
                    cx.notify();
                }
            });
        })
        .detach();
        Self { label, image: None }
    }
}

impl Render for GraphPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(220.))
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .flex()
            .flex_col()
            .gap_1()
            .when_some(self.image.clone(), |el, path| {
                el.child(
                    img(path)
                        .w_full()
                        .h(px(130.))
                        .object_fit(ObjectFit::Contain),
                )
            })
            .child(div().text_sm().truncate().child(self.label.clone()))
    }
}
