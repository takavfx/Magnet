use crate::pages::{
    Page, browser::BrowserPage, browser_tabs::BrowserTabs, graph::GraphPage,
    settings::SettingsPage, tags::TagsPage,
};
use gpui_kit::component::dock::{
    BasePanel, Panel, PanelEvent, PanelState, panel_handle, register_panel,
};
use gpui_kit::gpui::*;

pub enum WorkspaceContent {
    Browser {
        page: Entity<BrowserPage>,
        tabs: Entity<BrowserTabs>,
    },
    Inspector {
        tabs: Entity<BrowserTabs>,
        graph: Entity<GraphPage>,
    },
    LocalGraph {
        tabs: Entity<BrowserTabs>,
        graph: Entity<GraphPage>,
    },
    Graph(Entity<GraphPage>),
    Tags(Entity<TagsPage>),
    Settings(Entity<SettingsPage>),
}

pub struct WorkspacePanel {
    content: WorkspaceContent,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl WorkspacePanel {
    pub fn new(content: WorkspaceContent, cx: &mut Context<Self>) -> Self {
        let subscriptions = match &content {
            WorkspaceContent::Browser { page, .. } => {
                vec![cx.observe(page, |_, _, cx| cx.notify())]
            }
            WorkspaceContent::Inspector { tabs, graph } => {
                vec![
                    cx.observe(tabs, |_, _, cx| cx.notify()),
                    cx.observe(graph, |_, _, cx| cx.notify()),
                ]
            }
            WorkspaceContent::LocalGraph { tabs, graph } => vec![
                cx.observe(tabs, |_, _, cx| cx.notify()),
                cx.observe(graph, |_, _, cx| cx.notify()),
            ],
            _ => vec![],
        };
        Self {
            content,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    fn title_text(&self, cx: &App) -> String {
        match self.content {
            WorkspaceContent::Browser { ref page, .. } => {
                return format!("Browser · {}", page.read(cx).tab_title());
            }
            WorkspaceContent::Inspector { .. } => "Information",
            WorkspaceContent::LocalGraph { .. } => "Local graph",
            WorkspaceContent::Graph(_) => "Graph",
            WorkspaceContent::Tags(_) => "Tag manager",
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
        if let WorkspaceContent::Browser { page, tabs } = &self.content {
            if let Some((id, _)) = tabs
                .read(cx)
                .pages()
                .into_iter()
                .find(|(_, p)| p.entity_id() == page.entity_id())
            {
                return PanelState::new(format!("MagnetBrowser-{id}"));
            }
        }
        PanelState::new(self.panel_name())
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
            WorkspaceContent::Tags(_) | WorkspaceContent::Settings(_) => true,
            _ => false,
        }
    }
}
impl Panel for WorkspacePanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.title_text(cx)
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

pub(crate) fn register_workspace_panel(name: &str, panel: Entity<WorkspacePanel>, cx: &mut App) {
    let weak = panel.downgrade();
    register_panel(cx, name, move |_, _, _| {
        panel_handle(
            weak.upgrade()
                .expect("workspace panel must exist during restore"),
        )
    });
}
impl Render for WorkspacePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.content {
            WorkspaceContent::Browser { page, .. } => page.clone().into_any_element(),
            WorkspaceContent::Inspector { tabs, graph } => {
                let page = if graph.read(cx).is_active() {
                    graph.read(cx).inspector()
                } else {
                    tabs.read(cx).inspector()
                };
                page.update(cx, |page, cx| page.render_inspector(cx).into_any_element())
            }
            WorkspaceContent::LocalGraph { tabs, graph } => {
                let page = if graph.read(cx).is_active() {
                    graph.read(cx).inspector()
                } else {
                    tabs.read(cx).inspector()
                };
                page.update(cx, |page, cx| {
                    page.render_local_graph(cx).into_any_element()
                })
            }
            WorkspaceContent::Graph(view) => view.clone().into_any_element(),
            WorkspaceContent::Tags(view) => view.clone().into_any_element(),
            WorkspaceContent::Settings(view) => view.clone().into_any_element(),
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
