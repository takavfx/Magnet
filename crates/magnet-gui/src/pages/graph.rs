use crate::pages::browser::BrowserPage;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Selectable,
    button::{Button, ButtonVariants},
    label::Label,
    menu::{ContextMenuExt, PopupMenuItem},
    separator::Separator,
    toolbar::{Toolbar, ToolbarGroup},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::{
        graph::GraphData,
        tag::{Tag, TagTreeNode},
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

const VISIBLE_LIMIT: usize = 180;

#[derive(Clone, Copy)]
enum GraphDrag {
    Pan {
        start: Point<Pixels>,
        pan: (f32, f32),
    },
    Node {
        index: usize,
        start: Point<Pixels>,
        position: (f32, f32),
    },
}

pub struct GraphPage {
    core: Option<Arc<MagnetCore>>,
    inspector: Entity<BrowserPage>,
    _inspector_subscription: Subscription,
    data: Option<GraphData>,
    tags: Vec<Tag>,
    tag_tree: Vec<TagTreeNode>,
    closed_tags: HashSet<i64>,
    filters: Vec<i64>,
    excluded_tags: Vec<i64>,
    advanced: bool,
    scale: f32,
    viewport: Size<Pixels>,
    pan: (f32, f32),
    drag: Option<GraphDrag>,
    positions: Vec<(f32, f32)>,
    edges: Vec<(usize, usize, String)>,
    visible: Vec<usize>,
    selected: Option<usize>,
    database: Option<std::path::PathBuf>,
    root: Option<std::path::PathBuf>,
    status: Option<String>,
    active: bool,
    live: bool,
    loading: bool,
    generation: u64,
}

impl GraphPage {
    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inspector = cx.new(|cx| BrowserPage::new_inspector(core.clone(), window, cx));
        let inspector_subscription = cx.observe(&inspector, |_, _, cx| cx.notify());
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(std::time::Duration::from_secs(3)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.active && this.live && !this.loading {
                            this.refresh(cx);
                            this.analyze(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            core,
            inspector,
            _inspector_subscription: inspector_subscription,
            data: None,
            tags: vec![],
            tag_tree: vec![],
            closed_tags: HashSet::new(),
            filters: vec![],
            excluded_tags: vec![],
            advanced: false,
            scale: 1.,
            viewport: size(px(600.), px(500.)),
            pan: (0., 0.),
            drag: None,
            positions: vec![],
            edges: vec![],
            visible: vec![],
            selected: None,
            database: None,
            root: None,
            status: None,
            active: false,
            live: true,
            loading: false,
            generation: 0,
        }
    }

    pub(crate) fn inspector(&self) -> Entity<BrowserPage> {
        self.inspector.clone()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn status_details(&self) -> String {
        self.selected
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.data.as_ref()?.nodes.get(i))
            .map(|node| {
                format!(
                    "Node details · {} · {} · Weight: {}",
                    node.label, node.node_type, node.weight
                )
            })
            .unwrap_or_else(|| "Select a node to view details".into())
    }

    pub(crate) fn status_counts(&self) -> String {
        self.data
            .as_ref()
            .map(|data| {
                format!(
                    "{} nodes · {} edges · showing {}",
                    data.nodes.len(),
                    data.edges.len(),
                    self.visible.len()
                )
            })
            .unwrap_or_else(|| "No graph data".into())
    }

    fn select_node(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected = Some(index);
        let path = self
            .visible
            .get(index)
            .and_then(|&i| self.data.as_ref()?.nodes.get(i))
            .filter(|node| node.node_type == "file" || node.node_type == "symlink")
            .and_then(|node| node.id.strip_prefix("path:"))
            .map(str::to_owned);
        self.inspector
            .update(cx, |page, cx| page.inspect_file(path, cx));
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let db = core.active_db_path().ok();
        let root = core.get_root_directory().ok().flatten();
        if self.database != db || self.root != root {
            self.database = db;
            self.root = root;
            self.data = None;
            self.filters.clear();
            self.excluded_tags.clear();
            self.closed_tags.clear();
            self.selected = None;
            self.inspector
                .update(cx, |page, cx| page.inspect_file(None, cx));
            self.status = None;
        }
        match core.list_all_tags() {
            Ok(tags) => self.tags = tags,
            Err(e) => self.status = Some(e.to_string()),
        }
        match core.build_tag_tree() {
            Ok(tree) => self.tag_tree = tree,
            Err(e) => self.status = Some(e.to_string()),
        }
        cx.notify();
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.refresh(cx);
            if self.live {
                self.analyze(cx);
            }
        } else {
            self.generation += 1;
            self.loading = false;
        }
    }

    fn analyze(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        let advanced = self.advanced;
        let filters = self.filters.clone();
        let excluded = self.excluded_tags.clone();
        self.loading = true;
        let task = cx.background_executor().spawn(async move {
            core.analyze_graph_with_filters(None, advanced, &filters, &excluded)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(data) if this.data.as_ref() == Some(&data) => {
                        if this.status.take().is_some() {
                            cx.notify();
                        }
                    }
                    Ok(data) => {
                        let selected_id = this
                            .selected
                            .and_then(|i| this.visible.get(i))
                            .and_then(|&i| this.data.as_ref()?.nodes.get(i))
                            .map(|node| node.id.clone());
                        let mut visible: Vec<_> = (0..data.nodes.len()).collect();
                        visible.sort_by(|&a, &b| {
                            data.nodes[b]
                                .weight
                                .cmp(&data.nodes[a].weight)
                                .then_with(|| data.nodes[a].id.cmp(&data.nodes[b].id))
                        });
                        visible.truncate(VISIBLE_LIMIT);
                        let indices: HashMap<_, _> = visible
                            .iter()
                            .enumerate()
                            .map(|(i, &n)| (data.nodes[n].id.as_str(), i))
                            .collect();
                        let edges: Vec<_> = data
                            .edges
                            .iter()
                            .filter_map(|e| {
                                Some((
                                    *indices.get(e.source.as_str())?,
                                    *indices.get(e.target.as_str())?,
                                    e.edge_type.clone(),
                                ))
                            })
                            .collect();
                        this.positions = layout(visible.len(), &edges);
                        this.edges = edges;
                        this.visible = visible;
                        this.selected = selected_id.as_ref().and_then(|id| {
                            this.visible.iter().position(|&i| data.nodes[i].id == *id)
                        });
                        if selected_id.is_some() && this.selected.is_none() {
                            this.inspector
                                .update(cx, |page, cx| page.inspect_file(None, cx));
                        }
                        this.status = None;
                        this.data = Some(data);
                        cx.notify();
                    }
                    Err(e) => {
                        let status = Some(e.to_string());
                        if this.status != status {
                            this.status = status;
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_filter(&mut self, id: i64, cx: &mut Context<Self>) {
        self.excluded_tags.retain(|v| *v != id);
        if self.filters.contains(&id) {
            self.filters.retain(|v| *v != id);
        } else {
            self.filters.push(id);
        }
        self.analyze(cx);
        cx.notify();
    }

    fn set_filter(&mut self, id: i64, exclude: Option<bool>, cx: &mut Context<Self>) {
        self.filters.retain(|v| *v != id);
        self.excluded_tags.retain(|v| *v != id);
        match exclude {
            Some(true) => self.excluded_tags.push(id),
            Some(false) => self.filters.push(id),
            None => {}
        }
        self.analyze(cx);
        cx.notify();
    }

    fn filter_row(
        &self,
        node: TagTreeNode,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = node.tag.id;
        let excluded = self.excluded_tags.contains(&id);
        let active = excluded || self.filters.contains(&id);
        let name = if excluded {
            format!("− {}", node.tag.name)
        } else {
            node.tag.name.clone()
        };
        let target = cx.entity().downgrade();
        let menu_target = target.clone();
        div()
            .id(("graph-tag", id as u64))
            .role(Role::Button)
            .aria_label(name.clone())
            .test_support()
            .flex()
            .items_center()
            .h_8()
            .rounded_md()
            .cursor_pointer()
            .pl(px(8. + 16. * node.depth as f32))
            .pr_2()
            .when(active, |row| row.bg(cx.theme().sidebar_accent))
            .child(super::tag_tree_label(
                &name,
                node.tag.color.as_deref(),
                node.has_children.then_some(expanded),
                ("graph-tag-toggle", id as u64),
                false,
                move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = target.update(cx, |page, cx| {
                        if !page.closed_tags.remove(&id) {
                            page.closed_tags.insert(id);
                        }
                        cx.notify();
                    });
                },
            ))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_filter(id, cx)))
            .context_menu(move |menu, _, _| {
                let include = menu_target.clone();
                let exclude = menu_target.clone();
                let clear = menu_target.clone();
                menu.item(PopupMenuItem::new("Include tag").on_click(move |_, _, cx| {
                    let _ = include.update(cx, |page, cx| page.set_filter(id, Some(false), cx));
                }))
                .item(PopupMenuItem::new("Exclude tag").on_click(move |_, _, cx| {
                    let _ = exclude.update(cx, |page, cx| page.set_filter(id, Some(true), cx));
                }))
                .item(
                    PopupMenuItem::new("Clear tag filter").on_click(move |_, _, cx| {
                        let _ = clear.update(cx, |page, cx| page.set_filter(id, None, cx));
                    }),
                )
            })
    }

    fn zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.scale = (self.scale + delta).clamp(0.4, 2.5);
        cx.notify();
    }

    fn drag_graph(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(GraphDrag::Pan { start, pan }) => {
                self.pan = (
                    pan.0 + (position.x - start.x).as_f32(),
                    pan.1 + (position.y - start.y).as_f32(),
                );
            }
            Some(GraphDrag::Node {
                index,
                start,
                position: origin,
            }) => {
                let unit = self
                    .viewport
                    .width
                    .as_f32()
                    .min(self.viewport.height.as_f32())
                    .max(1.)
                    * self.scale;
                if let Some(node) = self.positions.get_mut(index) {
                    *node = (
                        origin.0 + (position.x - start.x).as_f32() / unit,
                        origin.1 + (position.y - start.y).as_f32() / unit,
                    );
                }
            }
            None => return,
        }
        cx.notify();
    }
}

// A bounded force layout for the visible portion of the graph.
fn layout(n: usize, edges: &[(usize, usize, String)]) -> Vec<(f32, f32)> {
    if n == 0 {
        return vec![];
    }
    let mut p: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            let a = i as f32 * 2.399963;
            let r = (i as f32 + 1.).sqrt() * 18.;
            (r * a.cos(), r * a.sin())
        })
        .collect();
    for step in 0..45 {
        let mut force = vec![(0f32, 0f32); n];
        for i in 0..n {
            for j in i + 1..n {
                let dx = p[i].0 - p[j].0;
                let dy = p[i].1 - p[j].1;
                let d2 = (dx * dx + dy * dy).max(4.);
                let f = 700. / d2;
                force[i].0 += dx * f;
                force[i].1 += dy * f;
                force[j].0 -= dx * f;
                force[j].1 -= dy * f;
            }
        }
        for &(a, b, _) in edges {
            let dx = p[b].0 - p[a].0;
            let dy = p[b].1 - p[a].1;
            force[a].0 += dx * 0.012;
            force[a].1 += dy * 0.012;
            force[b].0 -= dx * 0.012;
            force[b].1 -= dy * 0.012;
        }
        let limit = 12. * (1. - step as f32 / 50.);
        for (pos, f) in p.iter_mut().zip(force) {
            pos.0 += f.0.clamp(-limit, limit);
            pos.1 += f.1.clamp(-limit, limit);
        }
    }
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for &(x, y) in &p {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let center = ((min_x + max_x) / 2., (min_y + max_y) / 2.);
    let extent = (max_x - min_x).max(max_y - min_y).max(1.);
    for (x, y) in &mut p {
        *x = (*x - center.0) / extent * 0.88;
        *y = (*y - center.1) / extent * 0.88;
    }
    p
}

impl Render for GraphPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < px(1100.);
        let unit = self
            .viewport
            .width
            .as_f32()
            .min(self.viewport.height.as_f32())
            .max(1.)
            * self.scale;
        let positions: Vec<_> = self
            .positions
            .iter()
            .map(|&(x, y)| {
                (
                    self.viewport.width.as_f32() / 2. + self.pan.0 + x * unit,
                    self.viewport.height.as_f32() / 2. + self.pan.1 + y * unit,
                )
            })
            .collect();
        let line_positions = positions.clone();
        let viewport = self.viewport;
        let viewport_target = cx.entity().downgrade();
        let edges = self.edges.clone();
        let selected = self.selected;
        let selected_edge = cx.theme().primary;
        let tag_edge = Hsla {
            a: 0.35,
            ..cx.theme().muted_foreground
        };
        let edge_color = Hsla {
            a: 0.35,
            ..cx.theme().muted_foreground
        };
        let graph_background = cx.theme().background;
        let lines = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                for (a, b, kind) in edges {
                    let (Some(&(ax, ay)), Some(&(bx, by))) =
                        (line_positions.get(a), line_positions.get(b))
                    else {
                        continue;
                    };
                    let mut path = PathBuilder::stroke(px(1.));
                    path.move_to(point(bounds.origin.x + px(ax), bounds.origin.y + px(ay)));
                    path.line_to(point(bounds.origin.x + px(bx), bounds.origin.y + px(by)));
                    if let Ok(path) = path.build() {
                        let color = if selected == Some(a) || selected == Some(b) {
                            selected_edge
                        } else if kind == "tag-file" {
                            tag_edge
                        } else {
                            edge_color
                        };
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .child(super::toolbar_frame(
                Toolbar::new("graph-toolbar")
                    .w_full()
                    .child(
                        ToolbarGroup::new("graph-analysis")
                            .label("Analysis")
                            .child(
                                Button::new("analyze")
                                    .ghost()
                                    .icon(Icon::default().path("icons/activity.svg"))
                                    .label("Analyze")
                                    .tooltip("Analyze graph")
                                    .on_click(cx.listener(|this, _, _, cx| this.analyze(cx))),
                            )
                            .child(
                                Button::new("live-graph")
                                    .ghost()
                                    .selected(self.live)
                                    .icon(Icon::default().path("icons/radio.svg"))
                                    .label(if self.live { "Live on" } else { "Live off" })
                                    .tooltip("Toggle live updates")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.live = !this.live;
                                        if this.live {
                                            this.analyze(cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .content(Separator::vertical().h_5())
                    .child(
                        ToolbarGroup::new("graph-mode")
                            .label("Analysis mode")
                            .child(
                                Button::new("mode")
                                    .ghost()
                                    .icon(Icon::default().path("icons/network.svg"))
                                    .label(if self.advanced { "PageRank" } else { "Degree" })
                                    .tooltip("Change analysis mode")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.advanced = !this.advanced;
                                        if this.live {
                                            this.analyze(cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .content(Separator::vertical().h_5())
                    .child(
                        ToolbarGroup::new("graph-zoom")
                            .label("Zoom")
                            .child(
                                Button::new("zoom-in")
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .accessibility_label("Zoom in")
                                    .tooltip("Zoom in")
                                    .on_click(cx.listener(|this, _, _, cx| this.zoom(0.2, cx))),
                            )
                            .child(
                                Button::new("zoom-out")
                                    .ghost()
                                    .icon(IconName::Minus)
                                    .accessibility_label("Zoom out")
                                    .tooltip("Zoom out")
                                    .on_click(cx.listener(|this, _, _, cx| this.zoom(-0.2, cx))),
                            )
                            .child(
                                Button::new("zoom-reset")
                                    .ghost()
                                    .icon(Icon::default().path("icons/zoom-reset.svg"))
                                    .accessibility_label("Reset zoom")
                                    .tooltip("Reset zoom")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.scale = 1.;
                                        this.pan = (0., 0.);
                                        cx.notify();
                                    })),
                            ),
                    ),
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .pb_0()
                    .when_some(self.status.clone(), |el, s| el.child(s))
                    .child(
                        div()
                            .flex()
                            .when(narrow, |el| el.flex_col())
                            .flex_1()
                            .min_h_0()
                            .gap_3()
                            .child(
                                div()
                                    .id("graph-filters")
                                    .when(!narrow, |el| el.w(px(160.)).flex_shrink_0())
                                    .when(narrow, |el| el.w_full().max_h(px(150.)))
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .child(Label::new("Tag filters"))
                                    .children(
                                        super::visible_tag_tree(
                                            self.tag_tree.clone(),
                                            &self.closed_tags,
                                        )
                                        .into_iter()
                                        .map(
                                            |(node, expanded)| {
                                                self.filter_row(node, expanded, cx)
                                                    .into_any_element()
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                div()
                                    .on_children_prepainted(move |bounds, _, cx| {
                                        if let Some(bounds) = bounds.first() && bounds.size != viewport {
                                            let size = bounds.size;
                                            let target = viewport_target.clone();
                                            cx.defer(move |cx| {
                                                let _ = target.update(cx, |page, cx| {
                                                    if page.viewport != size {
                                                        page.viewport = size;
                                                        cx.notify();
                                                    }
                                                });
                                            });
                                        }
                                    })
                                    .id("graph-scroll")
                                    .debug_selector(|| "graph-viewport".to_string())
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, _| {
                                        this.drag = Some(GraphDrag::Pan { start: event.position, pan: this.pan });
                                    }))
                                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                        if event.dragging() { this.drag_graph(event.position, cx); }
                                    }))
                                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
                                    .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                                        let delta = event.delta.pixel_delta(window.line_height()).y.as_f32();
                                        if delta != 0. { this.zoom((delta / 500.).clamp(-0.2, 0.2), cx); }
                                    }))
                                    .child(
                                        div()
                                            .relative()
                                            .size_full()
                                            .rounded_md()
                                            .bg(graph_background)
                                            .child(lines)
                                            .when_some(self.data.as_ref(), |el, data| {
                                                el.children(self.visible.iter().enumerate().map(
                                                    |(i, &node_idx)| {
                                                        let node = &data.nodes[node_idx];
                                                        let (x, y) = positions[i];
                                                        let label = node.label.clone();
                                                        let color = if self.selected == Some(i) {
                                                            cx.theme().primary
                                                        } else if node.node_type == "tag" {
                                                            node.id
                                                                .strip_prefix("tag:")
                                                                .and_then(|id| {
                                                                    id.parse::<i64>().ok()
                                                                })
                                                                .and_then(|id| {
                                                                    self.tags
                                                                        .iter()
                                                                        .find(|tag| tag.id == id)
                                                                })
                                                                .and_then(|tag| {
                                                                    super::tag_color(
                                                                        tag.color.as_deref(),
                                                                    )
                                                                })
                                                                .unwrap_or(
                                                                    cx.theme().muted_foreground,
                                                                )
                                                        } else {
                                                            cx.theme().foreground
                                                        };
                                                        let diameter = if self.selected == Some(i) {
                                                            14.
                                                        } else {
                                                            9.
                                                        };
                                                        div()
                                                    .id(("graph-node", i))
                                                    .test_support()
                                                    .absolute()
                                                    .left(px(x - 11.))
                                                    .top(px(y - 11.))
                                                    .w(px(22.))
                                                    .h(px(22.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .cursor_pointer()
                                                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                                        this.drag = Some(GraphDrag::Node { index: i, start: event.position, position: this.positions[i] });
                                                        cx.stop_propagation();
                                                    }))
                                                    .tooltip(move |window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            label.clone(),
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.select_node(i, cx);
                                                    }))
                                                    .child(
                                                        div()
                                                            .w(px(diameter))
                                                            .h(px(diameter))
                                                            .rounded_full()
                                                            .bg(color),
                                                    )
                                                    },
                                                ))
                                            }),
                                    ),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{Arc, GraphData, GraphPage, MagnetCore};
    use gpui_kit::{AppContext, TestAppContext, component::Root, test::TestWindowExt};
    use magnet_core::{models::graph::GraphNode, paths::CorePaths};

    #[gpui_kit::test]
    fn graph_tag_tree_and_exclusion(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Filters", vault.to_str().unwrap())
            .unwrap();
        let parent = core.create_tag("Parent", None, None).unwrap();
        let child = core
            .create_tag_with_parent("Child", None, None, Some(parent.id))
            .unwrap();
        for (name, tag) in [("a.txt", "Parent"), ("b.txt", "Child")] {
            let path = vault.join(name);
            std::fs::write(&path, "test").unwrap();
            core.add_tag_to_file(path.to_str().unwrap(), tag, None, None)
                .unwrap();
        }
        let data = core
            .analyze_graph_with_filters(None, false, &[], &[child.id])
            .unwrap();
        assert!(data.nodes.iter().any(|n| n.label == "a.txt"));
        assert!(!data.nodes.iter().any(|n| n.label == "b.txt"));
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| {
                let mut page = GraphPage::new(Some(core), window, cx);
                page.refresh(cx);
                page
            });
            Root::new(page, window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<GraphPage>()
                .unwrap()
        });
        cx.update(|window, cx| window.click(("graph-tag-toggle", parent.id as u64), cx));
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.try_find(("graph-tag", child.id as u64)).is_none());
            assert!(page.read(cx).filters.is_empty());
            window.click(("graph-tag-toggle", parent.id as u64), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.click(("graph-tag", child.id as u64), cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).filters, vec![child.id]);
            page.update(cx, |page, cx| page.set_filter(child.id, Some(true), cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(page.read(cx).filters.is_empty());
            assert_eq!(page.read(cx).excluded_tags, vec![child.id]);
        });
    }

    #[gpui_kit::test]
    fn selecting_file_node_updates_status_and_information(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        std::fs::create_dir_all(&folder).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        let root_dir = core
            .configure_initial_library("Workspace", folder.to_str().unwrap())
            .unwrap();
        let path = root_dir.join("sample.txt");
        std::fs::write(&path, "sample").unwrap();
        let path = path.to_string_lossy().into_owned();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| {
                let mut page = GraphPage::new(Some(core), window, cx);
                page.data = Some(GraphData {
                    analysis_mode: "test".into(),
                    nodes: vec![GraphNode {
                        id: format!("path:{path}"),
                        label: "sample.txt".into(),
                        node_type: "file".into(),
                        depth: None,
                        weight: 7,
                    }],
                    edges: vec![],
                });
                page.visible = vec![0];
                page.positions = vec![(0., 0.)];
                page
            });
            Root::new(page, window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<GraphPage>()
                .unwrap()
        });
        let initial = cx.update(|_, cx| page.read(cx).viewport);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(1000.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        let bounds = cx.debug_bounds("graph-viewport").unwrap();
        cx.update(|_, cx| {
            let current = page.read(cx).viewport;
            assert_ne!(current, initial);
            assert_eq!(current, bounds.size);
        });
        cx.update(|window, cx| window.click(("graph-node", 0usize), cx));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let graph = page.read(cx);
            assert!(graph.status_details().contains("sample.txt"));
            assert_eq!(graph.inspector.read(cx).preview_path(), Some(path.as_str()));
        });
    }
}
