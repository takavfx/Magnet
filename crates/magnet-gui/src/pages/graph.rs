use super::graph_layout::{self, Edge};
use crate::pages::browser::{BrowserPage, LocalGraphFilter};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable,
    button::{Button, ButtonGroup, ButtonVariants},
    menu::{ContextMenuExt, PopupMenuItem},
    resizable::{h_resizable, resizable_panel},
    separator::Separator,
    toolbar::{Toolbar, ToolbarGroup},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    models::{
        graph::GraphData,
        settings::GraphDisplaySettings,
        tag::{Tag, TagTreeNode},
    },
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

const CANVAS_THRESHOLD: usize = 300;

#[derive(Clone, Default)]
struct NodeVisual {
    degree: usize,
    folder: Option<String>,
}

fn group_color(key: &str, cx: &App) -> Hsla {
    // Stable across runs and independent of HashMap iteration order.
    let hash = key
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    const COLORS: &[&str] = &[
        "#60A5FA", "#34D399", "#FBBF24", "#F87171", "#C084FC", "#2DD4BF", "#FB923C",
    ];
    super::tag_color(Some(COLORS[hash as usize % COLORS.len()]))
        .unwrap_or(cx.theme().muted_foreground)
}

#[derive(Clone, Copy)]
struct NodePaint {
    color: Hsla,
    diameter: f32,
    outlined: bool,
}

struct LayoutTransition {
    frames: Vec<Vec<(f32, f32)>>,
    started: Instant,
    duration: Duration,
}

impl LayoutTransition {
    fn new(frames: Vec<Vec<(f32, f32)>>, speed: u32) -> Option<Self> {
        if frames.len() < 2 || frames[0].is_empty() {
            return None;
        }
        // The speed setting maps to 3 seconds at 10 and 1 second at 100.
        let millis = 3000 - (speed.clamp(10, 100) - 10) * 2000 / 90;
        Some(Self {
            frames,
            started: Instant::now(),
            duration: Duration::from_millis(millis as u64),
        })
    }

    fn advance(&mut self, positions: &mut [(f32, f32)]) -> bool {
        self.advance_elapsed(positions, self.started.elapsed())
    }

    fn advance_elapsed(&self, positions: &mut [(f32, f32)], elapsed: Duration) -> bool {
        let t = (elapsed.as_secs_f32() / self.duration.as_secs_f32()).clamp(0., 1.);
        let eased = t * t * (3. - 2. * t);
        let at = eased * (self.frames.len() - 1) as f32;
        let a = (at.floor() as usize).min(self.frames.len() - 1);
        let b = (a + 1).min(self.frames.len() - 1);
        let mix = at - a as f32;
        for (i, pos) in positions.iter_mut().enumerate() {
            if let (Some(from), Some(to)) = (self.frames[a].get(i), self.frames[b].get(i)) {
                *pos = (
                    from.0 + (to.0 - from.0) * mix,
                    from.1 + (to.1 - from.1) * mix,
                );
            }
        }
        t >= 1.
    }
}

pub(crate) enum GraphNavigation {
    File(String),
    Folder(String),
    Tag(i64),
    EditTag(i64),
}

impl EventEmitter<GraphNavigation> for GraphPage {}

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
        moved: bool,
    },
}

pub struct GraphPage {
    core: Option<Arc<MagnetCore>>,
    inspector: Entity<BrowserPage>,
    _inspector_subscription: Subscription,
    _filter_subscription: Subscription,
    data: Option<GraphData>,
    tags: Vec<Tag>,
    tag_tree: Vec<TagTreeNode>,
    closed_tags: HashSet<i64>,
    tag_scroll: ScrollHandle,
    filters: Vec<i64>,
    filter_split: crate::filter_split::FilterSplit,
    excluded_tags: Vec<i64>,
    filter_history: super::filter_history::FilterHistory,
    advanced: bool,
    tag_paths: bool,
    similarity: bool,
    tags_only: bool,
    scale: f32,
    viewport: Size<Pixels>,
    pan: (f32, f32),
    drag: Option<GraphDrag>,
    positions: Vec<(f32, f32)>,
    rest_positions: Vec<(f32, f32)>,
    springs: HashMap<usize, (f32, f32)>,
    spring_running: bool,
    edges: Vec<Edge>,
    visuals: Vec<NodeVisual>,
    display: GraphDisplaySettings,
    layout_dirty: bool,
    hovered: Option<usize>,
    viewport_origin: Point<Pixels>,
    simulation_frames: u32,
    layout_frames: Vec<Vec<(f32, f32)>>,
    transition: Option<LayoutTransition>,
    visible: Vec<usize>,
    selected: Option<usize>,
    database: Option<std::path::PathBuf>,
    change_monitor: Option<magnet_core::services::graph::GraphChangeMonitor>,
    root: Option<std::path::PathBuf>,
    status: Option<String>,
    active: bool,
    live: bool,
    loading: bool,
    generation: u64,
}

impl GraphPage {
    pub(crate) fn filter_width(&self) -> f32 {
        self.filter_split.width()
    }

    pub(crate) fn restore_filter_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        self.filter_split.restore(width);
        cx.notify();
    }

    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let inspector = cx.new(|cx| BrowserPage::new_inspector(core.clone(), window, cx));
        let inspector_subscription = cx.observe(&inspector, |_, _, cx| cx.notify());
        let filter_subscription = cx.subscribe(
            &inspector,
            |this: &mut Self, _, event: &LocalGraphFilter, cx| {
                this.set_filter(event.id, Some(event.exclude), cx);
            },
        );
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(std::time::Duration::from_secs(3)).await;
                if this
                    .update(cx, |this, cx| {
                        if this.active
                            && this.live
                            && !this.loading
                            && this
                                .change_monitor
                                .as_mut()
                                .is_none_or(|m| m.changed().unwrap_or(true))
                        {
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
            _filter_subscription: filter_subscription,
            data: None,
            tags: vec![],
            tag_tree: vec![],
            closed_tags: HashSet::new(),
            tag_scroll: ScrollHandle::new(),
            filters: vec![],
            filter_split: crate::filter_split::FilterSplit::new(180.),
            excluded_tags: vec![],
            filter_history: Default::default(),
            advanced: false,
            tag_paths: false,
            similarity: true,
            tags_only: false,
            scale: 1.,
            viewport: size(px(600.), px(500.)),
            pan: (0., 0.),
            drag: None,
            positions: vec![],
            rest_positions: vec![],
            springs: HashMap::new(),
            spring_running: false,
            edges: vec![],
            visuals: vec![],
            display: GraphDisplaySettings::default(),
            layout_dirty: false,
            hovered: None,
            viewport_origin: point(px(0.), px(0.)),
            simulation_frames: 0,
            layout_frames: vec![],
            transition: None,
            visible: vec![],
            selected: None,
            database: None,
            change_monitor: None,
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

    pub(crate) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let node = self
            .selected
            .and_then(|index| self.visible.get(index))
            .and_then(|&index| self.data.as_ref()?.nodes.get(index));
        div()
            .id("graph-inspector")
            .size_full()
            .overflow_y_scroll()
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .when_none(&node, |el| el.child("Select a node to view its details."))
            .when_some(node, |el, node| {
                let connections = self.data.as_ref().map_or(0, |data| {
                    data.edges
                        .iter()
                        .filter(|edge| edge.source == node.id || edge.target == node.id)
                        .count()
                });
                el.child(div().text_size(px(super::typography(cx).heading as f32)).child(node.label.clone()))
                    .child(format!("Type: {}", node.node_type))
                    .child(format!("{}: {}", if self.tags_only && !self.advanced { "Files" } else { "Weight" }, node.weight))
                    .child(format!("Connections: {connections}"))
            })
            .into_any_element()
    }

    pub(crate) fn render_file_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let node = self.selected.and_then(|index| self.visible.get(index))
            .and_then(|&index| self.data.as_ref()?.nodes.get(index));
        if let Some(node) = node.filter(|node| node.node_type == "tag") {
            let id = node.id.strip_prefix("tag:").and_then(|id| id.parse::<i64>().ok());
            let tag = id.and_then(|id| self.tags.iter().find(|tag| tag.id == id));
            let connections = self.data.as_ref().map_or(0, |data| data.edges.iter()
                .filter(|edge| edge.source == node.id || edge.target == node.id).count());
            return div().id("graph-tag-details").size_full().overflow_y_scroll().p_3().flex().flex_col().gap_2()
                .child(div().flex().items_start().child(super::tag_chip(&node.label, tag.and_then(|tag| tag.color.as_deref()))))
                .child("Type: Tag")
                .child(format!("Linked files: {}", tag.map_or(i64::from(node.weight), |tag| tag.file_link_count)))
                .child(format!("Connections: {connections}"))
                .when_some(id, |el, id| el.child(
                    Button::new("edit-graph-tag").outline().label("Edit in Tag Manager")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GraphNavigation::EditTag(id)))),
                ))
                .into_any_element();
        }
        if let Some(node) = node.filter(|node| !matches!(node.node_type.as_str(), "file" | "symlink")) {
            let connections = self.data.as_ref().map_or(0, |data| data.edges.iter()
                .filter(|edge| edge.source == node.id || edge.target == node.id).count());
            return div().id("graph-node-details").size_full().overflow_y_scroll().p_3().flex().flex_col().gap_2()
                .child(div().text_size(px(super::typography(cx).heading as f32)).child(node.label.clone()))
                .child(format!("Type: {}", node.node_type))
                .child(format!("Weight: {}", node.weight))
                .child(format!("Connections: {connections}"))
                .into_any_element();
        }
        let file = self
            .selected
            .and_then(|index| self.visible.get(index))
            .and_then(|&index| self.data.as_ref()?.nodes.get(index))
            .is_some_and(|node| matches!(node.node_type.as_str(), "file" | "symlink"));
        if file {
            let details = self.inspector.update(cx, |page, cx| page.render_details(cx));
            let connections = node.map_or(0, |node| self.data.as_ref().map_or(0, |data| {
                data.edges.iter().filter(|edge| edge.source == node.id || edge.target == node.id).count()
            }));
            div().size_full().min_h_0().flex().flex_col()
                .child(div().px_3().pt_2()
                    .text_size(px(super::typography(cx).secondary as f32))
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("File · {connections} connections")))
                .child(div().flex_1().min_h_0().child(details))
                .into_any_element()
        } else {
            div()
                .size_full()
                .p_3()
                .child("Select a node to view its details.")
                .into_any_element()
        }
    }

    pub(crate) fn status_details(&self) -> String {
        self.selected
            .and_then(|i| self.visible.get(i))
            .and_then(|&i| self.data.as_ref()?.nodes.get(i))
            .map(|node| {
                let connections = self.data.as_ref().map_or(0, |data| {
                    data.edges
                        .iter()
                        .filter(|edge| edge.source == node.id || edge.target == node.id)
                        .count()
                });
                format!(
                    "Node details · {} · {} · Weight: {} · Connections: {}",
                    node.label, node.node_type, node.weight, connections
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
        let node = self
            .visible
            .get(index)
            .and_then(|&i| self.data.as_ref()?.nodes.get(i));
        let path = node
            .filter(|node| node.node_type == "file" || node.node_type == "symlink")
            .and_then(|node| node.id.strip_prefix("path:"))
            .map(str::to_owned);
        let neighborhood = node.and_then(|node| self.neighborhood(&node.id));
        self.inspector.update(cx, |page, cx| {
            if let Some(graph) = neighborhood {
                page.inspect_graph_node(path, graph, self.tags.clone(), cx);
            } else {
                page.inspect_file(path, cx);
            }
        });
        cx.notify();
    }

    fn neighborhood(&self, center: &str) -> Option<GraphData> {
        let data = self.data.as_ref()?;
        let center_node = data.nodes.iter().find(|node| node.id == center)?;
        let edges: Vec<_> = data.edges.iter()
            .filter(|edge| edge.source == center || edge.target == center)
            .cloned().collect();
        let neighbors: HashSet<_> = edges.iter().map(|edge| {
            if edge.source == center { edge.target.as_str() } else { edge.source.as_str() }
        }).collect();
        let mut nodes = vec![center_node.clone()];
        nodes[0].depth = Some(0);
        nodes.extend(data.nodes.iter().filter(|node| node.id != center && neighbors.contains(node.id.as_str()))
            .map(|node| {
                let mut node = node.clone();
                node.depth = Some(1);
                node
            }));
        Some(GraphData { analysis_mode: "direct-neighbors".into(), nodes, edges })
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            self.inspector
                .update(cx, |page, cx| page.inspect_file(None, cx));
            cx.notify();
        }
    }

    fn reveal_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            self.status = core
                .reveal_in_file_manager(path)
                .err()
                .map(|e| e.to_string());
            cx.notify();
        }
    }

    fn open_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            self.status = core.open_in_default_app(path).err().map(|e| e.to_string());
            cx.notify();
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let db = core.active_db_path().ok();
        let root = core.get_root_directory().ok().flatten();
        if self.database != db || self.root != root {
            self.change_monitor = db
                .as_deref()
                .and_then(|p| magnet_core::services::graph::GraphChangeMonitor::open(p).ok());
            self.database = db;
            self.root = root;
            self.data = None;
            self.filters.clear();
            self.excluded_tags.clear();
            self.filter_history.clear();
            self.closed_tags.clear();
            self.selected = None;
            self.inspector
                .update(cx, |page, cx| page.inspect_file(None, cx));
            self.status = None;
            self.layout_dirty = true;
        }
        if let Ok(settings) = core.get_settings()
            && self.display != settings.graph_display
        {
            self.display = settings.graph_display;
            self.layout_dirty = true;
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

    pub(super) fn display_settings(&self) -> &GraphDisplaySettings {
        &self.display
    }

    pub(super) fn change_display(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut GraphDisplaySettings),
    ) {
        let mut next = self.display.clone();
        change(&mut next);
        if next == self.display {
            return;
        }
        let needs_layout = next.link_strength != self.display.link_strength
            || next.link_distance != self.display.link_distance
            || next.repulsion != self.display.repulsion
            || next.center_force != self.display.center_force
            || next.min_similarity != self.display.min_similarity
            || next.max_connections != self.display.max_connections
            || next.max_nodes != self.display.max_nodes
            || next.show_tags != self.display.show_tags
            || next.show_folders != self.display.show_folders
            || next.show_similarity != self.display.show_similarity
            || next.show_isolated != self.display.show_isolated
            || next.animate_layout != self.display.animate_layout;
        if let Some(core) = &self.core {
            let saved = core.get_settings().and_then(|mut settings| {
                settings.graph_display = next.clone();
                core.update_settings(&settings)
            });
            if let Err(error) = saved {
                self.status = Some(error.to_string());
                cx.notify();
                return;
            }
        }
        self.display = next;
        if needs_layout {
            self.layout_dirty = true;
            self.analyze(cx);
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
        let tag_paths = self.tag_paths;
        let similarity = self.similarity;
        let tags_only = self.tags_only;
        let filters = self.filters.clone();
        let excluded = self.excluded_tags.clone();
        let display = self.display.clone();
        let previous = if self.layout_dirty {
            None
        } else {
            self.data.clone()
        };
        self.loading = true;
        let task = cx.background_executor().spawn(async move {
            let data = if tags_only {
                core.analyze_tags_graph(None, advanced, &filters, &excluded)
            } else if similarity {
                core.analyze_similarity_graph(None, advanced, &filters, &excluded)
            } else if tag_paths {
                core.analyze_tag_paths_graph(None, advanced, &filters, &excluded)
            } else {
                core.analyze_graph_with_filters(None, advanced, &filters, &excluded)
            }?;
            let prepared = if previous.as_ref() == Some(&data) {
                None
            } else {
                Some(prepare_graph(&data, similarity, &display))
            };
            Ok::<_, magnet_core::error::CoreError>((data, prepared))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if generation != this.generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((_, None)) => {
                        if this.status.take().is_some() {
                            cx.notify();
                        }
                    }
                    Ok((data, Some(prepared))) => {
                        let selected_id = this
                            .selected
                            .and_then(|i| this.visible.get(i))
                            .and_then(|&i| this.data.as_ref()?.nodes.get(i))
                            .map(|node| node.id.clone());
                        let PreparedGraph {
                            visible,
                            edges,
                            positions,
                            frames,
                            visuals,
                        } = prepared;
                        let previous: HashMap<_, _> = this
                            .data
                            .as_ref()
                            .map(|old| {
                                this.visible
                                    .iter()
                                    .zip(&this.positions)
                                    .map(|(&i, &pos)| (old.nodes[i].id.clone(), pos))
                                    .collect()
                            })
                            .unwrap_or_default();
                        this.positions = positions;
                        this.rest_positions = this.positions.clone();
                        this.layout_frames = frames;
                        this.transition = None;
                        this.springs.clear();
                        this.simulation_frames = 0;
                        this.edges = edges;
                        this.visuals = visuals;
                        this.hovered = None;
                        this.layout_dirty = false;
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
                        if let Some(index) = this.selected {
                            this.select_node(index, cx);
                        }
                        if this.active && this.display.animate_layout {
                            let frames = if previous.is_empty() {
                                this.layout_frames.clone()
                            } else {
                                let from = this
                                    .visible
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &n)| {
                                        previous
                                            .get(&this.data.as_ref().unwrap().nodes[n].id)
                                            .copied()
                                            .unwrap_or_else(|| {
                                                this.layout_frames
                                                    .first()
                                                    .and_then(|f| f.get(i))
                                                    .copied()
                                                    .unwrap_or(this.positions[i])
                                            })
                                    })
                                    .collect();
                                vec![from, this.positions.clone()]
                            };
                            this.animate_frames(frames, cx);
                        }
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
        let before = self.filter_state();
        self.excluded_tags.retain(|v| *v != id);
        if self.filters.contains(&id) {
            self.filters.retain(|v| *v != id);
        } else {
            self.filters.push(id);
        }
        self.filter_history.record(before, &self.filters, &self.excluded_tags);
        self.analyze(cx);
        cx.notify();
    }

    fn set_filter(&mut self, id: i64, exclude: Option<bool>, cx: &mut Context<Self>) {
        if match exclude {
            Some(true) => self.excluded_tags.contains(&id),
            Some(false) => self.filters.contains(&id),
            None => !self.filters.contains(&id) && !self.excluded_tags.contains(&id),
        } { return; }
        let before = self.filter_state();
        self.filters.retain(|v| *v != id);
        self.excluded_tags.retain(|v| *v != id);
        match exclude {
            Some(true) => self.excluded_tags.push(id),
            Some(false) => self.filters.push(id),
            None => {}
        }
        self.filter_history.record(before, &self.filters, &self.excluded_tags);
        self.analyze(cx);
        cx.notify();
    }

    fn filter_state(&self) -> super::filter_history::FilterState {
        super::filter_history::FilterState::new(&self.filters, &self.excluded_tags)
    }

    pub(crate) fn filter_history(&mut self, undo: bool, cx: &mut Context<Self>) {
        let current = self.filter_state();
        let state = if undo { self.filter_history.undo(current) } else { self.filter_history.redo(current) };
        if let Some(state) = state {
            self.filters = state.included;
            self.excluded_tags = state.excluded;
            self.analyze(cx);
            cx.notify();
        }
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
            .gap_1()
            .min_h(super::TAG_TREE_ROW_HEIGHT)
            .py(px(1.))
            .rounded_md()
            .cursor_pointer()
            .pl(px(8. + 18. * node.depth as f32))
            .pr_2()
            .when(active, |row| row.bg(cx.theme().sidebar_accent))
            .child(super::tag_tree_label(
                &name,
                node.tag.color.as_deref(),
                node.has_children.then_some(expanded),
                ("graph-tag-toggle", id as u64),
                false,
                1.,
                move |expand_only, cx| {
                    let _ = target.update(cx, |page, cx| {
                        if !page.closed_tags.remove(&id) && !expand_only {
                            page.closed_tags.insert(id);
                        }
                        cx.notify();
                    });
                },
            ))
            .child(super::tag_tree_count(node.tag.file_link_count, cx.theme().muted_foreground, cx))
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
        self.scale = (self.scale + delta).clamp(0.2, 6.);
        cx.notify();
    }

    pub(crate) fn menu_zoom(&mut self, command: crate::menu::Command, cx: &mut Context<Self>) {
        use crate::menu::Command as C;
        match command {
            C::GraphZoomIn => self.zoom(0.2, cx),
            C::GraphZoomOut => self.zoom(-0.2, cx),
            C::GraphResetZoom => {
                self.scale = 1.;
                self.pan = (0., 0.);
                cx.notify();
            }
            _ => {}
        }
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
                moved,
            }) => {
                let dx = (position.x - start.x).as_f32();
                let dy = (position.y - start.y).as_f32();
                if !moved && dx.hypot(dy) < 4. {
                    return;
                }
                if !moved {
                    self.drag = Some(GraphDrag::Node {
                        index,
                        start,
                        position: origin,
                        moved: true,
                    });
                    self.start_simulation(cx);
                }
                let unit = self
                    .viewport
                    .width
                    .as_f32()
                    .min(self.viewport.height.as_f32())
                    .max(1.)
                    * self.scale;
                if let Some(node) = self.positions.get_mut(index) {
                    *node = (origin.0 + dx / unit, origin.1 + dy / unit);
                }
            }
            None => return,
        }
        cx.notify();
    }

    fn start_simulation(&mut self, cx: &mut Context<Self>) {
        self.simulation_frames = 0;
        if self.spring_running {
            return;
        }
        self.spring_running = true;
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                timer.timer(std::time::Duration::from_millis(16)).await;
                let Ok(done) = this.update(cx, |this, cx| this.tick_springs(cx)) else {
                    break;
                };
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if matches!(self.drag.take(), Some(GraphDrag::Node { moved: true, .. })) {
            self.start_simulation(cx);
        }
    }

    fn begin_node_drag(&mut self, index: usize, position: Point<Pixels>) {
        // A press freezes any layout transition at its current position.
        if self.transition.take().is_some() {
            self.rest_positions = self.positions.clone();
            self.springs.clear();
        }
        self.drag = Some(GraphDrag::Node {
            index,
            start: position,
            position: self.positions[index],
            moved: false,
        });
    }

    fn animate_frames(&mut self, frames: Vec<Vec<(f32, f32)>>, cx: &mut Context<Self>) {
        let speed = if self.tag_paths || self.tags_only { 100 } else { self.display.animation_speed };
        let Some(transition) = LayoutTransition::new(frames, speed) else {
            return;
        };
        self.positions = transition.frames[0].clone();
        self.transition = Some(transition);
        self.springs.clear();
        self.start_simulation(cx);
    }

    fn replay_layout(&mut self, cx: &mut Context<Self>) {
        if !self.layout_frames.is_empty() {
            self.rest_positions = self.layout_frames.last().cloned().unwrap_or_default();
            self.animate_frames(self.layout_frames.clone(), cx);
            cx.notify();
        }
    }

    fn tick_springs(&mut self, cx: &mut Context<Self>) -> bool {
        if self.active
            && let Some(transition) = &mut self.transition
        {
            let done = transition.advance(&mut self.positions);
            if done {
                self.transition = None;
                self.positions.clone_from(&self.rest_positions);
                self.spring_running = false;
            }
            cx.notify();
            return done;
        }
        let dragging_node = matches!(self.drag, Some(GraphDrag::Node { .. }));
        if !self.active
            || self.positions.is_empty()
            || (!dragging_node && self.simulation_frames >= 120)
        {
            self.spring_running = false;
            self.springs.clear();
            self.transition = None;
            self.positions.clone_from(&self.rest_positions);
            return true;
        }
        let pinned = match self.drag {
            Some(GraphDrag::Node { index, .. }) => Some(index),
            _ => None,
        };
        let mut velocities: Vec<_> = (0..self.positions.len())
            .map(|i| self.springs.get(&i).copied().unwrap_or_default())
            .collect();
        let moving = graph_layout::deform(
            &mut self.positions,
            &mut velocities,
            &self.rest_positions,
            &self.edges,
            &self.display,
            pinned,
        );
        self.springs = velocities.into_iter().enumerate().collect();
        if dragging_node {
            self.simulation_frames = 0;
        } else {
            self.simulation_frames += 1;
        }
        cx.notify();
        if !moving && !dragging_node {
            self.spring_running = false;
            self.springs.clear();
            true
        } else {
            false
        }
    }
}

// A bounded force layout for the visible portion of the graph.
fn edge_strength(kind: &str, weight: u32) -> f32 {
    match kind {
        "similarity" => (weight as f32 / 1000.).clamp(0., 1.) * 2.,
        "path" => 0.35,
        "tag-hierarchy" => 0.65,
        "tag-file" => 0.85,
        "tag-cooccurrence" => (weight as f32).ln_1p().clamp(0.5, 3.),
        _ => 1.,
    }
}

struct PreparedGraph {
    visible: Vec<usize>,
    edges: Vec<Edge>,
    positions: Vec<(f32, f32)>,
    frames: Vec<Vec<(f32, f32)>>,
    visuals: Vec<NodeVisual>,
}

fn edge_enabled(kind: &str, settings: &GraphDisplaySettings) -> bool {
    match kind {
        "similarity" => settings.show_similarity,
        "tag-file" | "tag-hierarchy" | "tag-cooccurrence" => settings.show_tags,
        "path" => settings.show_folders,
        _ => true,
    }
}

fn prepare_graph(
    data: &GraphData,
    similarity: bool,
    settings: &GraphDisplaySettings,
) -> PreparedGraph {
    let limit = settings.max_nodes.clamp(50, 5000) as usize;
    let mut visible: Vec<_> = (0..data.nodes.len()).collect();
    visible.sort_by(|&a, &b| {
        data.nodes[b]
            .weight
            .cmp(&data.nodes[a].weight)
            .then_with(|| data.nodes[a].id.cmp(&data.nodes[b].id))
    });
    if !settings.show_isolated {
        let connected: HashSet<_> = data
            .edges
            .iter()
            .filter(|e| edge_enabled(&e.edge_type, settings))
            .flat_map(|e| [e.source.as_str(), e.target.as_str()])
            .collect();
        visible.retain(|&i| connected.contains(data.nodes[i].id.as_str()));
    }
    if similarity && settings.show_similarity {
        let linked: HashSet<_> = data
            .edges
            .iter()
            .filter(|e| e.edge_type == "similarity")
            .flat_map(|e| [e.source.as_str(), e.target.as_str()])
            .collect();
        let (files, structure): (Vec<_>, Vec<_>) = visible
            .into_iter()
            .partition(|&i| linked.contains(data.nodes[i].id.as_str()));
        let file_count = files.len().min(limit * 3 / 4);
        let structure_count = structure.len().min(limit - file_count);
        visible = files
            .iter()
            .take(file_count)
            .chain(structure.iter().take(structure_count))
            .copied()
            .collect();
        let remaining = limit.saturating_sub(visible.len());
        visible.extend(files.iter().skip(file_count).take(remaining).copied());
    } else {
        visible.truncate(limit);
    }
    let indices: HashMap<_, _> = visible
        .iter()
        .enumerate()
        .map(|(i, &n)| (data.nodes[n].id.as_str(), i))
        .collect();
    let tag_counts: HashMap<_, _> = if data.analysis_mode == "tags" {
        data.nodes.iter().map(|n| (n.id.as_str(), n.weight)).collect()
    } else {
        HashMap::new()
    };
    let edges: Vec<Edge> = data
        .edges
        .iter()
        .filter(|e| edge_enabled(&e.edge_type, settings))
        .filter_map(|e| {
            Some((
                *indices.get(e.source.as_str())?,
                *indices.get(e.target.as_str())?,
                e.edge_type.clone(),
                if e.edge_type == "tag-cooccurrence" && !tag_counts.is_empty() {
                    // Cosine normalization reduces the pull of very common tags.
                    let a = *tag_counts.get(e.source.as_str()).unwrap_or(&0) as f32;
                    let b = *tag_counts.get(e.target.as_str()).unwrap_or(&0) as f32;
                    (e.weight as f32 / (a * b).sqrt().max(1.) * 3.).clamp(0.1, 3.)
                } else {
                    edge_strength(&e.edge_type, e.weight)
                },
            ))
        })
        .collect();
    let mut visuals = vec![NodeVisual::default(); visible.len()];
    for (a, b, _, _) in &edges {
        visuals[*a].degree += 1;
        visuals[*b].degree += 1;
    }
    for (i, &n) in visible.iter().enumerate() {
        visuals[i].folder = data.nodes[n]
            .id
            .strip_prefix("path:")
            .and_then(|p| std::path::Path::new(p).parent())
            .map(|p| p.to_string_lossy().into_owned());
    }
    let (positions, frames) = graph_layout::layout(visible.len(), &edges, settings);
    PreparedGraph {
        visible,
        edges,
        positions,
        frames,
        visuals,
    }
}

impl GraphPage {
    fn node_size_metric(&self, visible_index: usize) -> usize {
        if self.tags_only {
            return self.data.as_ref()
                .and_then(|data| self.visible.get(visible_index).and_then(|&i| data.nodes.get(i)))
                .map_or(0, |node| node.weight as usize);
        }
        self.visuals.get(visible_index).map_or(0, |v| v.degree)
    }

    fn node_paints(&self, cx: &App) -> Vec<NodePaint> {
        let Some(data) = &self.data else {
            return vec![];
        };
        let tag_colors: HashMap<_, _> = self
            .tags
            .iter()
            .map(|t| (t.id, t.color.as_deref()))
            .collect();
        let mut neighbors = HashSet::new();
        if let Some(selected) = self.selected {
            neighbors.insert(selected);
            for (a, b, _, _) in &self.edges {
                if *a == selected {
                    neighbors.insert(*b);
                }
                if *b == selected {
                    neighbors.insert(*a);
                }
            }
        }
        self.visible
            .iter()
            .enumerate()
            .map(|(i, &index)| {
                let node = &data.nodes[index];
                let visual = self.visuals.get(i).cloned().unwrap_or_default();
                let tag = node
                    .id
                    .strip_prefix("tag:")
                    .and_then(|s| s.parse::<i64>().ok());
                let base = match self.display.color_mode.as_str() {
                    "tag" => tag.map(|id| {
                        tag_colors.get(&id).copied().flatten()
                            .and_then(|c| super::tag_color(Some(c)))
                            .unwrap_or_else(|| group_color(&format!("tag:{id}"), cx))
                    }),
                    "folder" => visual.folder.as_deref().map(|f| group_color(f, cx)),
                    _ => None,
                }
                .unwrap_or_else(|| super::graph_node_color(&node.node_type, cx));
                let selected = self.selected == Some(i);
                let dim = self.display.highlight_neighbors
                    && self.selected.is_some()
                    && !neighbors.contains(&i);
                let color = if selected {
                    cx.theme().primary
                } else if dim {
                    Hsla { a: 0.28, ..base }
                } else {
                    Hsla {
                        a: if visual.degree <= 1 { 0.65 } else { 1.0 },
                        ..base
                    }
                };
                let diameter = self.display.node_size as f32
                    * (0.8 + 0.28 * (self.node_size_metric(i) as f32).ln_1p()).min(2.8)
                    + if selected { 3. } else { 0. };
                NodePaint {
                    color,
                    diameter,
                    outlined: self.display.color_mode == "type"
                        && node.node_type != "tag"
                        && !selected,
                }
            })
            .collect()
    }

    fn hit_node(&self, position: Point<Pixels>) -> Option<usize> {
        let unit = self
            .viewport
            .width
            .as_f32()
            .min(self.viewport.height.as_f32())
            .max(1.)
            * self.scale;
        let x = (position.x - self.viewport_origin.x).as_f32()
            - self.viewport.width.as_f32() / 2.
            - self.pan.0;
        let y = (position.y - self.viewport_origin.y).as_f32()
            - self.viewport.height.as_f32() / 2.
            - self.pan.1;
        self.positions
            .iter()
            .enumerate()
            .filter_map(|(i, &(px, py))| {
                let distance = (px * unit - x).hypot(py * unit - y);
                let degree = self.node_size_metric(i);
                let radius = (self.display.node_size as f32
                    * (0.8 + 0.28 * (degree as f32).ln_1p()).min(2.8)
                    / 2.)
                    .max(9.);
                (distance <= radius).then_some((i, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }
}

fn node_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    menu_tag: Option<i64>,
    menu_path: Option<String>,
    menu_folder: bool,
    menu_target: WeakEntity<GraphPage>,
) -> gpui_kit::component::menu::PopupMenu {
    if let Some(id) = menu_tag {
        let target = menu_target.clone();
        let include = target.clone();
        let exclude = target.clone();
        menu.item(
            PopupMenuItem::new("Add to tag filters").on_click(move |_, _, cx| {
                let _ = include.update(cx, |page, cx| page.set_filter(id, Some(false), cx));
            }),
        )
        .item(
            PopupMenuItem::new("Exclude from tag filters").on_click(move |_, _, cx| {
                let _ = exclude.update(cx, |page, cx| page.set_filter(id, Some(true), cx));
            }),
        )
        .separator()
        .item(
            PopupMenuItem::new("Show files with this tag").on_click(move |_, _, cx| {
                let _ = target.update(cx, |_, cx| cx.emit(GraphNavigation::Tag(id)));
            }),
        )
    } else if let Some(path) = menu_path.clone() {
        let target = menu_target.clone();
        let open_target = target.clone();
        let open_path = path.clone();
        let default_target = target.clone();
        let default_path = path.clone();
        let menu = menu.item(
            PopupMenuItem::new("Open in New Tab").on_click(move |_, _, cx| {
                let _ = open_target.update(cx, |_, cx| {
                    cx.emit(if menu_folder {
                        GraphNavigation::Folder(open_path.clone())
                    } else {
                        GraphNavigation::File(open_path.clone())
                    });
                });
            }),
        );
        menu.separator()
        .item(PopupMenuItem::new("Open in Default App").on_click(move |_, _, cx| {
            let _ = default_target.update(cx, |page, cx| page.open_file(&default_path, cx));
        }))
        .item(
            PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| {
                let _ = target.update(cx, |page, cx| page.reveal_path(&path, cx));
            }),
        )
    } else {
        menu
    }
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
        let viewport = self.viewport;
        let viewport_target = cx.entity().downgrade();
        let edges = self.edges.clone();
        let selected = self.selected;
        let paints = self.node_paints(cx);
        let canvas_nodes = self.visible.len() > CANVAS_THRESHOLD;
        let menu_positions = positions.clone();
        let menu_radii: Vec<_> = paints.iter().map(|p| (p.diameter / 2.).max(9.)).collect();
        let menu_nodes: Vec<_> = self
            .data
            .as_ref()
            .map(|data| {
                self.visible
                    .iter()
                    .map(|&i| {
                        let node = &data.nodes[i];
                        (
                            node.id
                                .strip_prefix("tag:")
                                .and_then(|s| s.parse::<i64>().ok()),
                            node.id.strip_prefix("path:").map(str::to_owned),
                            node.node_type == "directory",
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let menu_origin = self.viewport_origin;
        let graph_target = cx.entity().downgrade();
        // Place labels in screen space. The node hit target is only 22px wide;
        // labels need their own width and must never wrap inside that target.
        let mut label_widths = HashMap::new();
        if self.display.show_labels && self.scale >= 1.7
            && let Some(data) = &self.data
        {
            let mut candidates: Vec<_> = self.visible.iter().enumerate().filter_map(|(i, &idx)| {
                let &(x, y) = positions.get(i)?;
                (x >= 0. && y >= 0. && x < viewport.width.as_f32()
                    && y < viewport.height.as_f32()).then_some((i, &data.nodes[idx]))
            }).collect();
            candidates.sort_by_key(|(i, _)| (
                self.selected != Some(*i),
                self.hovered != Some(*i),
                std::cmp::Reverse(self.visuals.get(*i).map_or(0, |v| v.degree)),
            ));
            let mut occupied: Vec<(f32, f32, f32, f32)> = Vec::new();
            for (i, node) in candidates {
                if occupied.len() >= 120 { break; }
                let (x, y) = positions[i];
                let left = x + 11. + paints[i].diameter / 2.;
                let top = y - 9.;
                let estimated = node.label.chars().map(|c| if c.is_ascii() { 7. } else { 12. }).sum::<f32>() + 4.;
                let width = estimated.min(180.).min(viewport.width.as_f32() - left);
                if width < 28. || top < 0. || top + 18. > viewport.height.as_f32() { continue; }
                if occupied.iter().any(|&(l, t, r, b)| left < r && left + width > l && top < b && top + 18. > t) {
                    continue;
                }
                occupied.push((left, top, left + width, top + 18.));
                label_widths.insert(i, width);
            }
        }
        let highlight = self.display.highlight_neighbors;
        let opacity = self.display.link_opacity as f32 / 100.;
        let selected_edge = cx.theme().primary;
        let muted = cx.theme().muted_foreground;
        let graph_background = cx.theme().background;
        let line_positions = positions.clone();
        let canvas_paints = paints.clone();
        let lines = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                // Batch links by thickness and selection state into a few paths.
                let mut paths: Vec<_> = (0..6)
                    .map(|i| {
                        PathBuilder::stroke(px(match i {
                            0 => 0.7,
                            1 => 1.,
                            2 => 1.3,
                            3 => 1.6,
                            4 => 1.8,
                            _ => 0.7,
                        }))
                    })
                    .collect();
                let mut used = [false; 6];
                for (a, b, kind, strength) in edges {
                    let (Some(&(ax, ay)), Some(&(bx, by))) =
                        (line_positions.get(a), line_positions.get(b))
                    else {
                        continue;
                    };
                    let active = highlight && (selected == Some(a) || selected == Some(b));
                    let group = if active {
                        4
                    } else if highlight && selected.is_some() {
                        5
                    } else if kind == "tag-cooccurrence" {
                        (1. + strength * 0.7).clamp(1., 3.) as usize
                    } else if kind == "similarity" {
                        (strength * 1.5).clamp(0., 3.) as usize
                    } else {
                        0
                    };
                    paths[group].move_to(point(bounds.origin.x + px(ax), bounds.origin.y + px(ay)));
                    paths[group].line_to(point(bounds.origin.x + px(bx), bounds.origin.y + px(by)));
                    used[group] = true;
                }
                for (i, path) in paths.into_iter().enumerate() {
                    if !used[i] {
                        continue;
                    }
                    if let Ok(path) = path.build() {
                        let color = if i == 4 {
                            selected_edge
                        } else {
                            Hsla {
                                a: if i == 5 { opacity * 0.25 } else { opacity },
                                ..muted
                            }
                        };
                        window.paint_path(path, color);
                    }
                }
                if canvas_nodes {
                    for ((x, y), paint) in line_positions.iter().zip(canvas_paints) {
                        let r = paint.diameter / 2.;
                        if *x + r < 0.
                            || *y + r < 0.
                            || *x - r > viewport.width.as_f32()
                            || *y - r > viewport.height.as_f32()
                        {
                            continue;
                        }
                        let dot = Bounds::new(
                            point(bounds.origin.x + px(x - r), bounds.origin.y + px(y - r)),
                            size(px(r * 2.), px(r * 2.)),
                        );
                        window.paint_quad(fill(dot, paint.color).corner_radii(px(r)));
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
                    .content(
                        ButtonGroup::new("graph-content-mode")
                            .outline().compact().multiple(false)
                            .children([
                                Button::new("all-paths")
                                    .selected(!self.tag_paths && !self.similarity && !self.tags_only)
                                    .icon(Icon::default().path("icons/folders.svg"))
                                    .label("All")
                                    .tooltip("All: show the full folder tree and tag links."),
                                Button::new("tag-paths")
                                    .selected(self.tag_paths && !self.similarity && !self.tags_only)
                                    .icon(Icon::default().path("icons/tags.svg"))
                                    .label("Tag paths")
                                    .tooltip("Tag paths: show tagged files, their folder paths and tag hierarchy."),
                                Button::new("similarity")
                                    .selected(self.similarity)
                                    .icon(Icon::default().path("icons/network.svg"))
                                    .label("Similarity")
                                    .tooltip("Similarity: link files by shared tags, giving rarer tags more weight."),
                                Button::new("tags-only")
                                    .selected(self.tags_only)
                                    .icon(Icon::default().path("icons/tags.svg"))
                                    .label("Tags")
                                    .tooltip("Tags: show hierarchy and shared-file relationships. Size reflects file count or PageRank."),
                            ])
                            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                                if let Some(&index) = selected.first() {
                                    let tag_paths = index == 1;
                                    let similarity = index == 2;
                                    let tags_only = index == 3;
                                    if this.tag_paths != tag_paths || this.similarity != similarity || this.tags_only != tags_only {
                                        this.tag_paths = tag_paths;
                                        this.similarity = similarity;
                                        this.tags_only = tags_only;
                                        this.analyze(cx);
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .content(Separator::vertical().h_5())
                    .content(
                        ButtonGroup::new("graph-analysis-mode")
                            .outline()
                            .compact()
                            .multiple(false)
                            .children([
                                Button::new("degree-mode")
                                    .selected(!self.advanced)
                                    .icon(Icon::default().path("icons/network.svg"))
                                    .accessibility_label("Degree")
                                    .tooltip("Degree: rank nodes by the total weight of their direct connections."),
                                Button::new("pagerank-mode")
                                    .selected(self.advanced)
                                    .icon(Icon::default().path("icons/pagerank.svg"))
                                    .accessibility_label("PageRank")
                                    .tooltip("PageRank: rank nodes by incoming links, giving more weight to links from important nodes."),
                            ])
                            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                                if let Some(&index) = selected.first() {
                                    let advanced = index == 1;
                                    if this.advanced != advanced {
                                        this.advanced = advanced;
                                        this.analyze(cx);
                                        cx.notify();
                                    }
                                }
                            })),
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
                    )
                    .content(Separator::vertical().h_5())
                    .content(Button::new("replay-layout")
                        .ghost().icon(Icon::default().path("icons/activity.svg"))
                        .accessibility_label("Replay layout animation")
                        .tooltip("Replay layout animation")
                        .disabled(self.layout_frames.is_empty())
                        .on_click(cx.listener(|this, _, _, cx| this.replay_layout(cx))))
                    .content(Separator::vertical().h_5())
                    .content(Button::new("graph-settings")
                        .ghost().icon(Icon::default().path("icons/settings.svg"))
                        .accessibility_label("Graph settings").tooltip("Graph settings")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let _ = this;
                            super::graph_settings::open(cx.entity().downgrade(), window, cx);
                        }))),
                cx,
            ))
            .child(
                div()
                    .id("graph-active-tag-filters")
                    .flex()
                    .flex_shrink_0()
                    .min_w_0()
                    .h(px(40.))
                    .overflow_x_scroll()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(super::secondary_section_label("Tag Filters"))
                    .children(
                        self.filters.iter().map(|id| (*id, false))
                            .chain(self.excluded_tags.iter().map(|id| (*id, true)))
                            .filter_map(|(id, excluded)| self.tags.iter().find(|tag| tag.id == id).map(|tag| (tag, excluded)))
                            .map(|(tag, excluded)| {
                                let id = tag.id;
                                div().id(("graph-active-filter", id as u64))
                                    .flex().items_center().gap_1().cursor_pointer()
                                    .on_click(cx.listener(move |page, _, _, cx| page.set_filter(id, None, cx)))
                                    .context_menu({
                                        let page = cx.entity().downgrade();
                                        move |menu, _, _| {
                                            let include = page.clone();
                                            let exclude = page.clone();
                                            let clear = page.clone();
                                            menu.item(PopupMenuItem::new("Include tag").disabled(!excluded)
                                                .on_click(move |_, _, cx| {
                                                    let _ = include.update(cx, |page, cx| page.set_filter(id, Some(false), cx));
                                                }))
                                                .item(PopupMenuItem::new("Exclude tag").disabled(excluded)
                                                    .on_click(move |_, _, cx| {
                                                        let _ = exclude.update(cx, |page, cx| page.set_filter(id, Some(true), cx));
                                                    }))
                                                .separator()
                                                .item(PopupMenuItem::new("Clear tag filter").on_click(move |_, _, cx| {
                                                    let _ = clear.update(cx, |page, cx| page.set_filter(id, None, cx));
                                                }))
                                        }
                                    })
                                    .child(if excluded { "−" } else { "+" })
                                    .child(super::tag_chip(&tag.name, tag.color.as_deref())
                                        .child(div().pl_1().child("×")))
                            }),
                    ),
            )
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
                    .child({
                        let filters = div()
                                    .id("graph-filters")
                                    .w_full()
                                    .h_full()
                                    .min_h_0()
                                    .when(narrow, |el| el.h(px(150.)).flex_shrink_0())
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div().flex().items_center().justify_between().gap_1()
                                            .child(super::tag_section_label("Tag Filters"))
                                            .child(div().flex().items_center()
                                                .child(Button::new("undo-graph-filter").ghost().small().icon(IconName::Undo2)
                                                    .tooltip("Undo tag filter").accessibility_label("Undo tag filter")
                                                    .disabled(!self.filter_history.can_undo())
                                                    .on_click(cx.listener(|page, _, _, cx| page.filter_history(true, cx))))
                                                .child(Button::new("redo-graph-filter").ghost().small().icon(IconName::Redo2)
                                                    .tooltip("Redo tag filter").accessibility_label("Redo tag filter")
                                                    .disabled(!self.filter_history.can_redo())
                                                    .on_click(cx.listener(|page, _, _, cx| page.filter_history(false, cx))))),
                                    )
                                    .child(super::tag_tree_scroll(
                                        "graph-tag-tree-scroll",
                                        &self.tag_scroll,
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
                                        ).collect(),
                                    ));
                        let graph = div()
                                    .on_children_prepainted(move |bounds, _, cx| {
                                        if let Some(bounds) = bounds.first() {
                                            let size = bounds.size;
                                            let origin = bounds.origin;
                                            let target = viewport_target.clone();
                                            cx.defer(move |cx| {
                                                let _ = target.update(cx, |page, cx| {
                                                    if page.viewport != size || page.viewport_origin != origin {
                                                        page.viewport = size;
                                                        page.viewport_origin = origin;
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
                                        if this.visible.len() > CANVAS_THRESHOLD && let Some(index) = this.hit_node(event.position) {
                                            this.begin_node_drag(index, event.position);
                                        } else {
                                            this.drag = Some(GraphDrag::Pan { start: event.position, pan: this.pan });
                                        }
                                    }))
                                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                        if event.dragging() { this.drag_graph(event.position, cx); }
                                        else if this.visible.len() > CANVAS_THRESHOLD {
                                            let hovered = this.hit_node(event.position);
                                            if this.hovered != hovered { this.hovered = hovered; cx.notify(); }
                                        }
                                    }))
                                    .on_mouse_exit(cx.listener(|this, _, _, cx| {
                                        if this.hovered.take().is_some() { cx.notify(); }
                                    }))
                                    .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                                        if this.visible.len() > CANVAS_THRESHOLD && let Some(index) = this.hit_node(event.position()) {
                                            if event.click_count() == 2 {
                                                let path = this.visible.get(index).and_then(|&i| this.data.as_ref()?.nodes.get(i))
                                                    .filter(|n| n.node_type == "file")
                                                    .and_then(|n| n.id.strip_prefix("path:")).map(str::to_owned);
                                                if let Some(path) = path { this.open_file(&path, cx); }
                                            } else { this.select_node(index, cx); }
                                        } else {
                                            this.clear_selection(cx);
                                        }
                                    }))
                                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
                                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_drag(cx)))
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
                                                el.children(self.visible.iter().enumerate()
                                                        .filter(|(i, _)| !canvas_nodes || self.hovered == Some(*i)
                                                        || self.selected == Some(*i)
                                                        || label_widths.contains_key(i))
                                                    .map(
                                                    |(i, &node_idx)| {
                                                        let node = &data.nodes[node_idx];
                                                        let (x, y) = positions[i];
                                                        let label = node.label.clone();
                                                        let preview_path = matches!(node.node_type.as_str(), "file" | "symlink")
                                                            .then(|| node.id.strip_prefix("path:").map(str::to_owned))
                                                            .flatten();
                                                        let preview_core = self.core.clone();
                                                        let open_path = preview_path.clone();
                                                        let menu_path = node.id.strip_prefix("path:").map(str::to_owned);
                                                        let menu_tag = (node.node_type == "tag")
                                                            .then(|| node.id.strip_prefix("tag:")?.parse::<i64>().ok())
                                                            .flatten();
                                                        let menu_folder = node.node_type == "directory";
                                                        let menu_target = cx.entity().downgrade();
                                                        let paint = paints[i];
                                                        let color = paint.color;
                                                        let outlined = paint.outlined;
                                                        let outline_color = cx.theme().muted_foreground;
                                                        let diameter = paint.diameter;
                                                        let label_width = label_widths.get(&i).copied();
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
                                                        this.begin_node_drag(i, event.position);
                                                        cx.stop_propagation();
                                                    }))
                                                    .tooltip(move |window, cx| {
                                                        if let (Some(path), Some(core)) =
                                                            (preview_path.clone(), preview_core.clone())
                                                        {
                                                            cx.new(|cx| super::local_graph::GraphPreview::new(
                                                                label.clone(), path, core, cx,
                                                            )).into()
                                                        } else {
                                                            gpui_kit::component::tooltip::Tooltip::new(label.clone())
                                                                .build(window, cx)
                                                        }
                                                    })
                                                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                                        cx.stop_propagation();
                                                        if event.click_count() == 2 && !event.modifiers().modified() {
                                                            if let Some(path) = &open_path {
                                                                this.open_file(path, cx);
                                                            }
                                                        } else {
                                                            this.select_node(i, cx);
                                                        }
                                                    }))
                                                    .context_menu(move |menu, _, _| node_menu(
                                                        menu, menu_tag, menu_path.clone(), menu_folder, menu_target.clone()
                                                    ))
                                                    .child(
                                                        div()
                                                            .w(px(diameter))
                                                            .h(px(diameter))
                                                            .rounded_full()
                                                            .when(outlined, |el| el.border_1().border_color(outline_color))
                                                            .bg(color),
                                                    )
                                                    .when_some(label_width, |el, width| el.child(
                                                        div().absolute().left(px(22. + diameter / 2.)).top(px(2.))
                                                            .w(px(width)).truncate()
                                                            .text_size(px(if node.node_type == "tag" { super::typography(cx).tag } else { super::typography(cx).filename } as f32)).text_color(cx.theme().foreground)
                                                            .child(node.label.clone())
                                                    ))
                                                    },
                                                ))
                                            }),
                                    )
                                    .context_menu(move |menu, window, _| {
                                        if !canvas_nodes { return menu; }
                                        let p = window.mouse_position();
                                        let x = (p.x - menu_origin.x).as_f32();
                                        let y = (p.y - menu_origin.y).as_f32();
                                        let hit = menu_positions.iter().enumerate().filter_map(|(i, &(nx, ny))| {
                                            let d = (nx - x).hypot(ny - y);
                                            (d <= menu_radii[i]).then_some((i, d))
                                        }).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(i, _)| i);
                                        if let Some((tag, path, folder)) = hit.and_then(|i| menu_nodes.get(i)) {
                                            node_menu(menu, *tag, path.clone(), *folder, graph_target.clone())
                                        } else { menu }
                                    });
                        if narrow {
                            div().flex().flex_col().flex_1().min_h_0().gap_3()
                                .child(filters).child(graph).into_any_element()
                        } else {
                            div().flex_1().min_h_0().min_w_0().child(
                                h_resizable(("graph-content-split", self.filter_split.revision()))
                                    .on_resize({
                                        let target = cx.entity().downgrade();
                                        move |state, _, cx| {
                                            if let Some(&width) = state.read(cx).sizes().first() {
                                                let _ = target.update(cx, |page, cx| {
                                                    page.filter_split.record(width);
                                                    cx.notify();
                                                });
                                            }
                                        }
                                    })
                                    .child(resizable_panel().size(px(self.filter_split.width()))
                                        .size_range(px(140.)..px(420.)).fixed().child(filters))
                                    .child(resizable_panel().child(graph)),
                            ).into_any_element()
                        }
                    }),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{Arc, GraphData, GraphPage, MagnetCore};
    use gpui_kit::{AppContext, TestAppContext, component::Root, test::TestWindowExt};
    use magnet_core::{models::graph::GraphNode, paths::CorePaths};

    #[gpui_kit::test]
    fn resting_nodes_do_not_jitter_and_drag_settles(cx: &mut TestAppContext) {
        let settings = magnet_core::models::settings::GraphDisplaySettings::default();
        let anchors = vec![(0., 0.), (0.2, 0.)];
        let mut positions = anchors.clone();
        let mut velocities = vec![(0., 0.); 2];
        let edges = vec![(0, 1, "similarity".into(), 1.)];
        for _ in 0..10 {
            assert!(!super::graph_layout::deform(
                &mut positions,
                &mut velocities,
                &anchors,
                &edges,
                &settings,
                None
            ));
        }
        assert_eq!(positions, anchors);
        positions[0].0 = 0.1;
        super::graph_layout::deform(
            &mut positions,
            &mut velocities,
            &anchors,
            &edges,
            &settings,
            Some(0),
        );
        assert_eq!(positions[0].0, 0.1);
        assert!(positions[1].0 > anchors[1].0);
        for _ in 0..500 {
            if !super::graph_layout::deform(
                &mut positions,
                &mut velocities,
                &anchors,
                &edges,
                &settings,
                None,
            ) {
                break;
            }
        }
        assert_eq!(positions, anchors);
        cx.update(gpui_kit::init);
    }

    #[gpui_kit::test]
    fn layout_transition_finishes_at_target(cx: &mut TestAppContext) {
        let frames = vec![vec![(0., 0.)], vec![(0.5, 0.25)], vec![(1., 0.5)]];
        let transition = super::LayoutTransition::new(frames, 100).unwrap();
        let mut positions = vec![(0., 0.)];
        assert_eq!(transition.duration, std::time::Duration::from_secs(1));
        assert!(transition.advance_elapsed(&mut positions, transition.duration));
        assert_eq!(positions, vec![(1., 0.5)]);
        let slow = super::LayoutTransition::new(vec![vec![(0., 0.)], vec![(1., 1.)]], 10).unwrap();
        assert_eq!(slow.duration, std::time::Duration::from_secs(3));
        cx.update(gpui_kit::init);
    }

    #[gpui_kit::test]
    fn graph_settings_save_and_limit_links(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Graph settings", vault.to_str().unwrap())
            .unwrap();
        for i in 0..5 {
            let path = vault.join(format!("{i}.txt"));
            std::fs::write(&path, "test").unwrap();
            core.add_tag_to_file(path.to_str().unwrap(), "Shared", None, None)
                .unwrap();
        }
        let mut settings = core.get_settings().unwrap();
        settings.graph_display.max_connections = 1;
        core.update_settings(&settings).unwrap();
        let graph = core
            .analyze_similarity_graph(None, false, &[], &[])
            .unwrap();
        let mut degrees = std::collections::HashMap::new();
        for edge in graph.edges.iter().filter(|e| e.edge_type == "similarity") {
            *degrees.entry(&edge.source).or_insert(0) += 1;
            *degrees.entry(&edge.target).or_insert(0) += 1;
        }
        assert!(!degrees.is_empty());
        assert!(degrees.values().all(|&d| d <= 1));
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| {
                let mut page = GraphPage::new(Some(core.clone()), window, cx);
                page.refresh(cx);
                page
            });
            Root::new(page, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.click("graph-settings", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click(("graph-plus", 0usize), cx));
        cx.run_until_parked();
        assert_eq!(
            core.get_settings().unwrap().graph_display.node_size,
            settings.graph_display.node_size + 1
        );
    }

    #[gpui_kit::test]
    fn graph_forces_move_neighbors_of_pinned_node(cx: &mut TestAppContext) {
        let mut settings = magnet_core::models::settings::GraphDisplaySettings::default();
        settings.repulsion = 0;
        settings.center_force = 0;
        settings.link_strength = 100;
        let mut positions = vec![(0., 0.), (0.9, 0.)];
        let mut velocity = vec![(0., 0.); 2];
        let edges = vec![(0, 1, "similarity".into(), 1.)];
        super::graph_layout::step(
            &mut positions,
            &mut velocity,
            &edges,
            &settings,
            None,
            Some(0),
        );
        assert_eq!(positions[0], (0., 0.));
        assert!(positions[1].0 < 0.9);
        cx.update(gpui_kit::init);
    }

    #[gpui_kit::test]
    fn similarity_prefers_rare_tags(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(&vault).unwrap();
        let core = MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
            .unwrap();
        core.configure_initial_library("Similarity", vault.to_str().unwrap())
            .unwrap();
        for i in 0..12 {
            let path = vault.join(format!("{i}.txt"));
            std::fs::write(&path, "test").unwrap();
            let path = path.to_str().unwrap();
            core.add_tag_to_file(path, "Common", None, None).unwrap();
            if i == 0 {
                core.add_tag_to_file(path, "Rare", None, None).unwrap();
            }
        }
        let rare = vault.join("rare.txt");
        std::fs::write(&rare, "test").unwrap();
        core.add_tag_to_file(rare.to_str().unwrap(), "Rare", None, None)
            .unwrap();
        let center = vault.join("0.txt");
        let local = core.local_graph(center.to_str().unwrap()).unwrap();
        let score = |name: &str| local.nodes.iter().find(|n| n.label == name).unwrap().weight;
        assert!(score("rare.txt") > score("1.txt"));
        let global = core
            .analyze_similarity_graph(None, false, &[], &[])
            .unwrap();
        assert_eq!(global.analysis_mode, "similarity");
        assert!(
            global
                .edges
                .iter()
                .any(|e| e.edge_type == "similarity" && e.weight > 0)
        );
        let ranked = core.analyze_similarity_graph(None, true, &[], &[]).unwrap();
        assert_eq!(ranked.analysis_mode, "similarity-pagerank");
        cx.update(gpui_kit::init);
    }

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
        let paths = core
            .analyze_tag_paths_graph(None, false, &[child.id], &[])
            .unwrap();
        assert_eq!(paths.analysis_mode, "tag-paths");
        assert!(paths.nodes.iter().any(|n| n.label == "b.txt"));
        assert!(!paths.nodes.iter().any(|n| n.label == "a.txt"));
        assert!(
            paths
                .nodes
                .iter()
                .any(|n| n.id == format!("tag:{}", parent.id))
        );
        assert!(paths.edges.iter().any(|e| e.edge_type == "tag-hierarchy"));
        assert!(paths.edges.iter().any(|e| e.edge_type == "tag-file"));
        assert!(paths.edges.iter().any(|e| e.edge_type == "path"));
        let ranked = core.analyze_tag_paths_graph(None, true, &[], &[]).unwrap();
        assert_eq!(ranked.analysis_mode, "tag-paths-pagerank");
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
