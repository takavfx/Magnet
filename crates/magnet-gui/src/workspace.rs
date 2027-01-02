use crate::pages::{
    Page, browser::BrowserPage, browser_tabs::BrowserTabs, graph::GraphPage,
    settings::SettingsPage, tags::TagsPage,
};
use crate::tab_inspector::{TabInspector, TabInspectorState};
use gpui_kit::component::dock::{
    BasePanel, DockAreaState, DockPlacement, DockState, Panel, PanelEvent, PanelInfo, PanelState, panel_handle,
    register_panel,
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;

pub struct InspectorContext(pub Page);

#[derive(Clone)]
pub enum WorkspaceContent {
    Browser {
        page: Entity<BrowserPage>,
        tabs: Entity<BrowserTabs>,
    },
    Inspector {
        context: Entity<InspectorContext>,
        tabs: Entity<BrowserTabs>,
        graph: Entity<GraphPage>,
        tags: Entity<TagsPage>,
        settings: Entity<SettingsPage>,
    },
    LocalGraph {
        context: Entity<InspectorContext>,
        tabs: Entity<BrowserTabs>,
        graph: Entity<GraphPage>,
    },
    Graph(Entity<GraphPage>),
    Tags(Entity<TagsPage>),
    Settings(Entity<SettingsPage>),
}

pub struct WorkspacePanel {
    content: WorkspaceContent,
    inspector_visible: bool,
    inspector_animating: bool,
    inspector_animation_pending: bool,
    inspector_animation_id: u64,
    inspector_width: Option<Pixels>,
    inspector: Option<TabInspector>,
    pending_layout: Option<DockAreaState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WorkspacePanel {
    fn filter_width(&self, cx: &App) -> Option<f32> {
        match &self.content {
            WorkspaceContent::Browser { page, .. } => Some(page.read(cx).filter_width()),
            WorkspaceContent::Graph(page) => Some(page.read(cx).filter_width()),
            _ => None,
        }
    }

    fn restore_filter_width(content: &WorkspaceContent, width: Option<f32>, cx: &mut App) {
        if width.is_none() {
            return;
        }
        match content {
            WorkspaceContent::Browser { page, .. } => {
                page.update(cx, |page, cx| page.restore_filter_width(width, cx));
            }
            WorkspaceContent::Graph(page) => {
                page.update(cx, |page, cx| page.restore_filter_width(width, cx));
            }
            _ => {}
        }
    }

    pub(crate) fn inspector_state(&self, cx: &App) -> Option<TabInspectorState> {
        let sidebar = self.tag_sidebar_state(cx);
        Some(TabInspectorState {
            layout: Some(self.inspector_layout(cx)?),
            visible: self.inspector_visible,
            filter_width: self.filter_width(cx),
            sidebar_collapsed: None,
            tag_sidebar_visible: sidebar.map(|s| s.0),
            narrow_tag_sidebar_visible: sidebar.map(|s| s.1),
        })
    }

    fn tag_sidebar_state(&self, cx: &App) -> Option<(bool, bool)> {
        match &self.content {
            WorkspaceContent::Browser { page, .. } => Some(page.read(cx).tag_sidebar_state()),
            _ => None,
        }
    }

    fn inspector_layout(&self, cx: &App) -> Option<DockAreaState> {
        let mut layout = self.inspector.as_ref()?.dump(cx);
        if self.inspector_animating {
            if let Some(width) = self.inspector_width
                && let Some(dock) = layout.right_dock.take()
            {
                layout.right_dock = Some(DockState::new(
                    dock.panel().clone(), DockPlacement::Right, width, self.inspector_visible,
                ));
            }
        }
        Some(layout)
    }

    pub(crate) fn apply_inspector_state(
        &mut self,
        state: TabInspectorState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(inspector) = self.inspector.as_ref() else {
            return false;
        };
        let Some(layout) = state.layout else {
            return false;
        };
        if !inspector.load(layout, window, cx) {
            return false;
        }
        self.inspector_visible = state.visible;
        self.inspector_animation_id = self.inspector_animation_id.wrapping_add(1);
        self.inspector_animation_pending = false;
        self.inspector_animating = false;
        self.inspector_width = None;
        if !state.visible {
            inspector.area.update(cx, |area, cx| {
                if area.is_dock_open(DockPlacement::Right) {
                    area.toggle_dock(DockPlacement::Right, window, cx);
                }
            });
        }
        Self::restore_filter_width(&self.content, state.filter_width, cx);
        if let WorkspaceContent::Browser { page, .. } = &self.content {
            page.update(cx, |page, cx| page.restore_tag_sidebar(
                state.tag_sidebar_visible, state.narrow_tag_sidebar_visible, cx,
            ));
        }
        cx.notify();
        true
    }

    /// Apply a preset before the inspector has been rendered, or to an existing inspector.
    pub(crate) fn set_new_tab_layout(&mut self, state: TabInspectorState, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.is_some() {
            self.apply_inspector_state(state, window, cx);
            return;
        }
        self.pending_layout = state.layout;
        self.inspector_visible = state.visible;
        Self::restore_filter_width(&self.content, state.filter_width, cx);
        if let WorkspaceContent::Browser { page, .. } = &self.content {
            page.update(cx, |page, cx| page.restore_tag_sidebar(
                state.tag_sidebar_visible, state.narrow_tag_sidebar_visible, cx,
            ));
        }
        cx.notify();
    }

    pub fn new(content: WorkspaceContent, cx: &mut Context<Self>) -> Self {
        let subscriptions = match &content {
            WorkspaceContent::Browser { page, .. } => {
                vec![cx.observe(page, |_, _, cx| cx.notify())]
            }
            WorkspaceContent::Inspector {
                context,
                tabs,
                graph,
                tags,
                settings,
            } => {
                vec![
                    cx.observe(context, |_, _, cx| cx.notify()),
                    cx.observe(tabs, |_, _, cx| cx.notify()),
                    cx.observe(graph, |_, _, cx| cx.notify()),
                    cx.observe(tags, |_, _, cx| cx.notify()),
                    cx.observe(settings, |_, _, cx| cx.notify()),
                ]
            }
            WorkspaceContent::LocalGraph {
                context,
                tabs,
                graph,
            } => vec![
                cx.observe(context, |_, _, cx| cx.notify()),
                cx.observe(tabs, |_, _, cx| cx.notify()),
                cx.observe(graph, |_, _, cx| cx.notify()),
            ],
            WorkspaceContent::Graph(page) => vec![cx.observe(page, |_, _, cx| cx.notify())],
            WorkspaceContent::Tags(page) => vec![cx.observe(page, |_, _, cx| cx.notify())],
            WorkspaceContent::Settings(page) => vec![cx.observe(page, |_, _, cx| cx.notify())],
        };
        Self {
            content,
            inspector_visible: true,
            inspector_animating: false,
            inspector_animation_pending: false,
            inspector_animation_id: 0,
            inspector_width: None,
            inspector: None,
            pending_layout: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        if self.inspector_visible && !self.inspector_animating {
            self.inspector_width = self.inspector.as_ref().and_then(|inspector| {
                inspector.area.read(cx).dock_size(DockPlacement::Right)
            });
        }
        self.inspector_visible = !self.inspector_visible;
        self.inspector_animation_id = self.inspector_animation_id.wrapping_add(1);
        self.inspector_animation_pending = true;
        self.inspector_animating = true;
        cx.notify();
    }

    fn animate_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.inspector_animation_pending {
            return;
        }
        self.inspector_animation_pending = false;
        let Some(area) = self.inspector.as_ref().map(|inspector| inspector.area.clone()) else {
            self.inspector_animating = false;
            return;
        };
        let Some(width) = area.read(cx).dock_size(DockPlacement::Right) else {
            self.inspector_animating = false;
            return;
        };
        let visible = self.inspector_visible;
        let full_width = *self.inspector_width.get_or_insert(width);
        let open = area.read(cx).is_dock_open(DockPlacement::Right);
        let from = if open { width.as_f32() } else { 0. };
        let to = if visible { full_width.as_f32() } else { 0. };
        let id = self.inspector_animation_id;
        cx.spawn_in(window, async move |panel, cx| {
            let start = std::time::Instant::now();
            loop {
                let t = (start.elapsed().as_secs_f32() / 0.2).min(1.);
                let eased = if t < 0.5 { 4. * t * t * t } else { 1. - (-2. * t + 2.).powi(3) / 2. };
                let result = panel.update_in(cx, |panel, window, cx| {
                    if panel.inspector_animation_id != id {
                        return false;
                    }
                    area.update(cx, |area, cx| {
                        if visible && !area.is_dock_open(DockPlacement::Right) {
                            area.set_dock_size(DockPlacement::Right, px(1.), window, cx);
                            area.toggle_dock(DockPlacement::Right, window, cx);
                        }
                        if t >= 1. && !visible {
                            if area.is_dock_open(DockPlacement::Right) {
                                area.toggle_dock(DockPlacement::Right, window, cx);
                            }
                            area.set_dock_size(DockPlacement::Right, full_width, window, cx);
                        } else {
                            area.set_dock_size(DockPlacement::Right, px(from + (to - from) * eased), window, cx);
                        }
                    });
                    if t >= 1. {
                        panel.inspector_animating = false;
                        cx.notify();
                    }
                    true
                });
                if !matches!(result, Ok(true)) || t >= 1. {
                    break;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            }
        }).detach();
    }

    pub(crate) fn inspector_visible(&self) -> bool {
        self.inspector_visible
    }

    fn title_text(&self, cx: &App) -> String {
        match self.content {
            WorkspaceContent::Browser { ref page, .. } => {
                return format!("Browser · {}", page.read(cx).tab_title());
            }
            WorkspaceContent::Inspector { .. } => "Information",
            WorkspaceContent::LocalGraph { .. } => "Local Graph",
            WorkspaceContent::Graph(_) => "Graph",
            WorkspaceContent::Tags(_) => "Tag Manager",
            WorkspaceContent::Settings(_) => "Settings",
        }
        .to_string()
    }
}

impl EventEmitter<PanelEvent> for WorkspacePanel {}
impl Focusable for WorkspacePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for WorkspacePanel {
    fn dump(&self, cx: &App) -> PanelState {
        let name = if let WorkspaceContent::Browser { page, tabs } = &self.content {
            tabs.read(cx)
                .pages()
                .into_iter()
                .find(|(_, p)| p.entity_id() == page.entity_id())
                .map(|(id, _)| format!("MagnetBrowser-{id}"))
                .unwrap_or_else(|| self.panel_name().into())
        } else {
            self.panel_name().into()
        };
        TabInspectorState {
            layout: self
                .inspector_layout(cx)
                .or_else(|| self.pending_layout.clone()),
            visible: self.inspector_visible,
            filter_width: self.filter_width(cx),
            sidebar_collapsed: None,
            tag_sidebar_visible: self.tag_sidebar_state(cx).map(|s| s.0),
            narrow_tag_sidebar_visible: self.tag_sidebar_state(cx).map(|s| s.1),
        }
        .into_panel_state(PanelState::new(name))
    }
    fn panel_name(&self) -> &'static str {
        match self.content {
            WorkspaceContent::Browser { .. } => "MagnetBrowser",
            WorkspaceContent::Inspector { .. } => "MagnetInspector",
            WorkspaceContent::LocalGraph { .. } => "MagnetLocalGraph",
            WorkspaceContent::Graph(_) => "MagnetGraph",
            WorkspaceContent::Tags(_) => "MagnetTags",
            WorkspaceContent::Settings(_) => "MagnetSettings",
        }
    }
    fn closable(&self, cx: &App) -> bool {
        match &self.content {
            WorkspaceContent::Browser { tabs, .. } => tabs.read(cx).count() > 1,
            WorkspaceContent::Graph(_)
            | WorkspaceContent::Tags(_)
            | WorkspaceContent::Settings(_) => true,
            _ => false,
        }
    }
}
impl Panel for WorkspacePanel {
    fn dropdown_menu(
        &mut self,
        menu: gpui_kit::component::menu::PopupMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::menu::PopupMenu {
        use gpui_kit::component::{IconName, menu::PopupMenuItem};
        let Some(root) = crate::app::app_entity(window, cx) else {
            return menu;
        };
        let inspector_root = root.downgrade();
        if matches!(
            self.content,
            WorkspaceContent::Browser { .. }
                | WorkspaceContent::Graph(_)
                | WorkspaceContent::Tags(_)
                | WorkspaceContent::Settings(_)
        ) {
            menu.item(
                PopupMenuItem::new(if self.inspector_visible {
                    "Hide information"
                } else {
                    "Show information"
                })
                .icon(IconName::PanelRight)
                .on_click(move |_, window, cx| {
                    let root = inspector_root.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = root.update(cx, |root, cx| root.toggle_current_inspector(cx));
                    });
                }),
            )
        } else {
            menu
        }
    }

    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.title_text(cx)
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        matches!(
            self.content,
            WorkspaceContent::Browser { .. }
                | WorkspaceContent::Graph(_)
                | WorkspaceContent::Tags(_)
                | WorkspaceContent::Settings(_)
        )
        .then(|| {
            div()
                .flex()
                .items_center()
                .when(
                    matches!(
                        self.content,
                        WorkspaceContent::Browser { .. } | WorkspaceContent::Graph(_)
                    ),
                    |el| {
                        let context = if matches!(self.content, WorkspaceContent::Graph(_)) {
                            crate::layout_presets::LayoutContext::Graph
                        } else {
                            crate::layout_presets::LayoutContext::Browser
                        };
                        el.child(crate::layout_presets::layout_button(context, cx))
                    },
                )
                .child(crate::workspace_dock::add_tab_button(cx))
                .into_any_element()
        })
    }
}

pub(crate) fn register_workspace_panel(name: &str, panel: Entity<WorkspacePanel>, cx: &mut App) {
    let weak = panel.downgrade();
    register_panel(cx, name, move |build, _, cx| {
        let panel = weak
            .upgrade()
            .expect("workspace panel must exist during restore");
        if let PanelInfo::Panel(value) = &build.state().info {
            if let Ok(state) = serde_json::from_value::<TabInspectorState>(value.clone()) {
                panel.update(cx, |panel, _| {
                    panel.pending_layout = state.layout;
                    panel.inspector_visible = state.visible;
                });
                let content = panel.read(cx).content.clone();
                WorkspacePanel::restore_filter_width(&content, state.filter_width, cx);
            }
        }
        panel_handle(panel)
    });
}

fn tab_with_inspector(
    content: AnyElement,
    inspector: Entity<gpui_kit::component::dock::DockArea>,
    visible: bool,
) -> AnyElement {
    if !visible {
        return content;
    }
    inspector.into_any_element()
}

impl Render for WorkspacePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::app::defer_menu_sync(window, cx);
        let content = match &self.content {
            WorkspaceContent::Browser { page, .. } => Some(page.clone().into_any_element()),
            WorkspaceContent::Graph(page) => Some(page.clone().into_any_element()),
            WorkspaceContent::Tags(page) => Some(page.clone().into_any_element()),
            WorkspaceContent::Settings(page) => Some(page.clone().into_any_element()),
            _ => None,
        };
        if let Some(content) = content {
            let id = format!("tab-{:?}", cx.entity_id());
            if self.inspector.is_none() {
                self.inspector = Some(TabInspector::new(
                    self.content.clone(),
                    format!("{id}-inspector"),
                    self.pending_layout.take(),
                    window,
                    cx,
                ));
                if !self.inspector_visible && !self.inspector_animation_pending {
                    self.inspector.as_ref().unwrap().area.update(cx, |area, cx| {
                        if area.is_dock_open(DockPlacement::Right) {
                            area.toggle_dock(DockPlacement::Right, window, cx);
                        }
                    });
                }
            }
            self.animate_inspector(window, cx);
            return tab_with_inspector(
                content,
                self.inspector.as_ref().unwrap().area.clone(),
                self.inspector_visible || self.inspector_animating,
            );
        }
        match &self.content {
            WorkspaceContent::Inspector {
                context,
                tabs,
                graph,
                tags,
                settings,
            } => match context.read(cx).0 {
                Page::Browser => tabs
                    .read(cx)
                    .inspector()
                    .update(cx, |page, cx| page.render_inspector(cx).into_any_element()),
                Page::Graph => graph.update(cx, |page, cx| page.render_inspector(cx)),
                Page::Tags => tags.update(cx, |page, cx| page.render_inspector(cx)),
                Page::Settings => settings.update(cx, |page, cx| page.render_inspector(cx)),
            },
            WorkspaceContent::LocalGraph {
                context,
                tabs,
                graph,
            } => {
                let page = match context.read(cx).0 {
                    Page::Browser => tabs.read(cx).inspector(),
                    Page::Graph => graph.read(cx).inspector(),
                    _ => {
                        return div()
                            .child("Local graph is available in Browser and Graph.")
                            .into_any_element();
                    }
                };
                page.update(cx, |page, cx| {
                    page.render_local_graph(cx).into_any_element()
                })
            }
            _ => unreachable!(),
        }
    }
}

pub fn panel_for(page: Page) -> usize {
    match page {
        Page::Browser => 0,
        Page::Graph => 1,
        Page::Tags => 2,
        Page::Settings => 3,
    }
}
