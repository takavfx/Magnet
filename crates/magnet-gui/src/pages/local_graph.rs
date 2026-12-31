use super::browser::BrowserPage;
use gpui_kit::base::ElementExt as _;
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

// Put each link distance on a separate ring around the selected file.
fn seeds(graph: &GraphData) -> Vec<(f32, f32)> {
    let mut counts = HashMap::<u32, usize>::new();
    for node in &graph.nodes {
        *counts.entry(node.depth.unwrap_or(0)).or_default() += 1;
    }
    let max_depth = counts.keys().copied().max().unwrap_or(1).max(1);
    let mut indices = HashMap::<u32, usize>::new();
    graph
        .nodes
        .iter()
        .map(|node| {
            let depth = node.depth.unwrap_or(0);
            if depth == 0 {
                return (0.5, 0.5);
            }
            let index = indices.entry(depth).or_default();
            let angle = std::f32::consts::TAU * *index as f32 / counts[&depth] as f32
                - std::f32::consts::FRAC_PI_2;
            *index += 1;
            let radius = 0.43 * depth as f32 / max_depth as f32;
            (0.5 + radius * angle.cos(), 0.5 + radius * angle.sin())
        })
        .collect()
}

pub(super) fn positions(graph: &GraphData) -> Vec<(f32, f32)> {
    // Avoid running a force simulation on very large connected components.
    if graph.nodes.len() > 256 {
        return seeds(graph);
    }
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
    viewport_side: Pixels,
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
                .text_size(px(super::typography(cx).secondary as f32))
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
                (edge.weight as f32 / 1000.).clamp(0., 1.),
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
    let tag_colors: HashMap<_, _> = tags.iter()
        .map(|tag| (tag.id, super::tag_color(tag.color.as_deref())))
        .collect();
    let lines = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            for (a, b, strength) in edges {
                let (ax, ay) = line_points[a];
                let (bx, by) = line_points[b];
                let mut line = PathBuilder::stroke(px(0.6 + strength * 0.8));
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
            let similarity = (node.node_type == "file" && node.depth.is_some_and(|depth| depth > 0) && node.weight > 0)
                .then_some(node.weight as f32 / 1000.);
            let path = node.id.strip_prefix("path:").map(str::to_owned);
            let tag_id = (node.node_type == "tag")
                .then(|| {
                    node.id
                        .strip_prefix("tag:")
                        .and_then(|id| id.parse::<i64>().ok())
                })
                .flatten();
            let color = tag_id
                .and_then(|id| tag_colors.get(&id).copied().flatten())
                .unwrap_or(tag_color);
            let clickable = matches!(node.node_type.as_str(), "file" | "symlink") && path.is_some();
            let file_click_path = path.clone();
            let diameter = if i == 0 { 14. } else { 9. };
            let target = cx.entity().downgrade();
            let menu_path = path.clone();
            let preview_path = matches!(node.node_type.as_str(), "file" | "symlink")
                .then(|| path.clone())
                .flatten();
            let preview_core = core.clone();
            let node_color = if i == 0 {
                active
            } else if tag_id.is_some() {
                color
            } else {
                super::graph_node_color(&node.node_type, cx)
            };
            let outlined = i != 0 && tag_id.is_none();
            let outline_color = cx.theme().muted_foreground;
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
                        .when(outlined, |el| el.border_1().border_color(outline_color))
                        .bg(node_color),
                )
                .tooltip(move |window, cx| {
                    if let Some(path) = preview_path.clone()
                        && let Some(core) = preview_core.clone()
                    {
                        cx.new(|cx| {
                            GraphPreview::new(label.clone(), path, core, cx)
                                .with_similarity(similarity)
                        })
                        .into()
                    } else {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    }
                })
                .when(clickable, |el| {
                    el.cursor_pointer().on_click(cx.listener(
                        move |this, event: &ClickEvent, _, cx| {
                            if !event.modifiers().modified() {
                                if let Some(path) = &file_click_path {
                                    this.local_graph_file_click(
                                        path.clone(),
                                        event.click_count(),
                                        i != 0,
                                        cx,
                                    );
                                }
                            }
                        },
                    ))
                })
                .context_menu(move |menu, _, _| {
                    if let Some(id) = tag_id {
                        let target = target.clone();
                        let include = target.clone();
                        let exclude = target.clone();
                        menu.item(PopupMenuItem::new("Add to tag filters").on_click(
                            move |_, _, cx| {
                                let _ = include.update(cx, |page, cx| {
                                    page.request_local_graph_filter(id, false, cx)
                                });
                            },
                        ))
                        .item(PopupMenuItem::new("Exclude from tag filters").on_click(
                            move |_, _, cx| {
                                let _ = exclude.update(cx, |page, cx| {
                                    page.request_local_graph_filter(id, true, cx)
                                });
                            },
                        ))
                        .separator()
                        .item(
                            PopupMenuItem::new("Show files with this tag").on_click(
                                move |_, window, cx| {
                                    let _ = target
                                        .update(cx, |page, cx| page.open_tag_files(id, window, cx));
                                },
                            ),
                        )
                    } else if let Some(path) = menu_path.clone() {
                        let target = target.clone();
                        let open_path = path.clone();
                        let open_target = target.clone();
                        let default_target = target.clone();
                        let default_path = path.clone();
                        let menu = menu.item(PopupMenuItem::new("Open in New Tab").on_click(
                            move |_, _, cx| {
                                let _ = open_target.update(cx, |page, cx| {
                                    page.request_file_tab(open_path.clone(), cx)
                                });
                            },
                        ));
                        menu.separator()
                        .item(PopupMenuItem::new("Open in Default App").on_click(move |_, _, cx| {
                            let _ = default_target.update(cx, |page, cx| {
                                page.open_in_default_app(&default_path, cx)
                            });
                        }))
                        .item(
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
    let target = cx.entity().downgrade();
    container = container.child(
        div()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .rounded_md()
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .on_prepaint(move |bounds, window, cx| {
                let side = if bounds.size.width < bounds.size.height {
                    bounds.size.width
                } else {
                    bounds.size.height
                };
                if side != viewport_side {
                    let target = target.clone();
                    window.defer(cx, move |_, cx| {
                        let _ =
                            target.update(cx, |page, cx| page.set_graph_viewport_side(side, cx));
                    });
                }
            })
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .w(viewport_side)
                    .h(viewport_side)
                    .child(lines)
                    .children(nodes),
            ),
    );
    if graph.nodes.len() == 1 {
        container = container.child(div().text_size(px(super::typography(cx).secondary as f32)).child("No tags or related files."));
    }
    container
}

pub(super) struct GraphPreview {
    label: String,
    image: Option<PathBuf>,
    similarity: Option<f32>,
}

impl GraphPreview {
    pub(super) fn new(
        label: String,
        path: String,
        core: Arc<MagnetCore>,
        cx: &mut Context<Self>,
    ) -> Self {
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
        Self {
            label,
            image: None,
            similarity: None,
        }
    }

    fn with_similarity(mut self, similarity: Option<f32>) -> Self {
        self.similarity = similarity;
        self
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
            .child(div().text_size(px(super::typography(cx).filename as f32)).truncate().child(self.label.clone()))
            .when_some(self.similarity, |el, score| {
                el.child(
                    div()
                        .text_size(px(super::typography(cx).secondary as f32))
                        .child(format!("Similarity: {:.0}%", score * 100.)),
                )
            })
    }
}
