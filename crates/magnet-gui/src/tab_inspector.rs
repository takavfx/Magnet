use crate::workspace::WorkspaceContent;
use gpui_kit::component::dock::{
    BasePanel, DockArea, DockAreaState, DockLayout, DockPlacement, DockSkin, DockState, Panel,
    PanelEvent, PanelInfo, PanelState, panel_handle, register_panel,
};
use gpui_kit::gpui::*;
use std::rc::Rc;

fn remove_legacy_node_details(layout: &mut DockAreaState) -> bool {
    fn contains_legacy(node: &PanelState) -> bool {
        node.panel_name == "TabNodeDetails" || node.children.iter().any(contains_legacy)
    }
    if !contains_legacy(&layout.center)
        && ![&layout.left_dock, &layout.right_dock, &layout.bottom_dock]
            .into_iter()
            .flatten()
            .any(|dock| contains_legacy(dock.panel()))
    {
        return true;
    }
    fn prune(mut node: PanelState) -> Option<PanelState> {
        if matches!(node.info, PanelInfo::Panel(_)) {
            return (node.panel_name != "TabNodeDetails").then_some(node);
        }
        let children = std::mem::take(&mut node.children);
        let mut kept = Vec::new();
        for (index, child) in children.into_iter().enumerate() {
            if let Some(child) = prune(child) {
                kept.push((index, child));
            }
        }
        if kept.is_empty() {
            return None;
        }
        match &mut node.info {
            PanelInfo::Stack { sizes, .. } => {
                *sizes = kept
                    .iter()
                    .map(|(index, _)| sizes.get(*index).copied().unwrap_or(px(1.)))
                    .collect();
            }
            PanelInfo::Tabs { active_index } => {
                *active_index = kept
                    .iter()
                    .position(|(index, _)| *index == *active_index)
                    .unwrap_or_else(|| {
                        kept.iter()
                            .rposition(|(index, _)| *index < *active_index)
                            .unwrap_or(0)
                    });
            }
            PanelInfo::Panel(_) => unreachable!(),
        }
        node.children = kept.into_iter().map(|(_, child)| child).collect();
        Some(node)
    }

    let Some(center) = prune(std::mem::take(&mut layout.center)) else {
        return false;
    };
    layout.center = center;
    for dock in [
        &mut layout.left_dock,
        &mut layout.right_dock,
        &mut layout.bottom_dock,
    ] {
        if let Some(old) = dock.take() {
            *dock = prune(old.panel().clone())
                .map(|panel| DockState::new(panel, old.placement(), old.size(), old.open()));
        }
    }
    true
}

#[derive(Clone, Copy)]
enum Kind {
    Main,
    Details,
    Tags,
    LocalGraph,
    RelatedFiles,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Main => "TabContent",
            Self::Details => "TabDetails",
            Self::Tags => "TabTags",
            Self::LocalGraph => "TabLocalGraph",
            Self::RelatedFiles => "TabRelatedFiles",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Main => "Content",
            Self::Details => "Details",
            Self::Tags => "Tags",
            Self::LocalGraph => "Local Graph",
            Self::RelatedFiles => "Related Files",
        }
    }
}

struct InspectorPane {
    source: WorkspaceContent,
    kind: Kind,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl InspectorPane {
    fn new(source: WorkspaceContent, kind: Kind, cx: &mut Context<Self>) -> Self {
        let subscription = match &source {
            WorkspaceContent::Browser { page, .. } => cx.observe(page, |_, _, cx| cx.notify()),
            WorkspaceContent::Graph(page) => cx.observe(page, |_, _, cx| cx.notify()),
            WorkspaceContent::Tags(page) => cx.observe(page, |_, _, cx| cx.notify()),
            WorkspaceContent::Settings(page) => cx.observe(page, |_, _, cx| cx.notify()),
            _ => unreachable!(),
        };
        Self {
            source,
            kind,
            focus: cx.focus_handle(),
            _subscription: subscription,
        }
    }
}

impl EventEmitter<PanelEvent> for InspectorPane {}
impl Focusable for InspectorPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for InspectorPane {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }
    fn closable(&self, _: &App) -> bool {
        false
    }
    fn zoomable(&self, _: &App) -> bool {
        false
    }
}
impl Panel for InspectorPane {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if matches!((&self.source, self.kind), (WorkspaceContent::Tags(_), Kind::Main)) {
            "Tag Tree"
        } else {
            self.kind.title()
        }
    }
    fn inner_padding(&self, _: &App) -> bool {
        false
    }
    fn title_bar(&self, _: &App) -> bool {
        !matches!(self.kind, Kind::Main) || matches!(self.source, WorkspaceContent::Tags(_))
    }
}
impl Render for InspectorPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match (&self.source, self.kind) {
            (WorkspaceContent::Browser { page, .. }, Kind::Main) => page.clone().into_any_element(),
            (WorkspaceContent::Graph(page), Kind::Main) => page.clone().into_any_element(),
            (WorkspaceContent::Tags(page), Kind::Main) => page.clone().into_any_element(),
            (WorkspaceContent::Settings(page), Kind::Main) => page.clone().into_any_element(),
            (WorkspaceContent::Browser { page, .. }, Kind::Details) => {
                page.update(cx, |p, cx| p.render_details(cx))
            }
            (WorkspaceContent::Browser { page, .. }, Kind::Tags) => {
                page.update(cx, |p, cx| p.render_tags(cx))
            }
            (WorkspaceContent::Browser { page, .. }, Kind::LocalGraph) => {
                page.update(cx, |p, cx| p.render_local_graph(cx).into_any_element())
            }
            (WorkspaceContent::Graph(page), Kind::Details) => {
                page.update(cx, |p, cx| p.render_file_details(cx))
            }
            (WorkspaceContent::Graph(page), Kind::Tags) => page
                .read(cx)
                .inspector()
                .update(cx, |p, cx| p.render_tags(cx)),
            (WorkspaceContent::Graph(page), Kind::LocalGraph) => page
                .read(cx)
                .inspector()
                .update(cx, |p, cx| p.render_local_graph(cx).into_any_element()),
            (WorkspaceContent::Tags(page), Kind::RelatedFiles) => page.update(cx, |p, cx| p.render_related(cx)),
            (WorkspaceContent::Tags(page), Kind::Details) => page.update(cx, |p, cx| p.render_inspector(cx)),
            (WorkspaceContent::Settings(page), _) => {
                page.update(cx, |p, cx| p.render_inspector(cx))
            }
            _ => div().into_any_element(),
        }
    }
}

pub(crate) struct TabInspector {
    pub area: Entity<DockArea>,
    panes: Vec<(Kind, Entity<InspectorPane>)>,
    _skin: Rc<DockSkin>,
}

impl TabInspector {
    pub fn new(
        source: WorkspaceContent,
        id: String,
        saved: Option<DockAreaState>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let (area, skin) = DockSkin::dock_area(id, None, window, cx);
        skin.set_close_button_visible(false, cx);
        skin.set_split_divider_line_visible(true, cx);
        let has_related = matches!(
            source,
            WorkspaceContent::Browser { .. } | WorkspaceContent::Graph(_)
        );
        let tag_manager = matches!(source, WorkspaceContent::Tags(_));
        let kinds = if tag_manager {
            vec![Kind::Main, Kind::Details, Kind::RelatedFiles]
        } else if has_related {
            vec![Kind::Main, Kind::Details, Kind::Tags, Kind::LocalGraph]
        } else {
            vec![Kind::Main, Kind::Details]
        };
        let panes: Vec<_> = kinds
            .into_iter()
            .map(|kind| {
                let pane = cx.new(|cx| InspectorPane::new(source.clone(), kind, cx));
                (kind, pane)
            })
            .collect();
        area.update(cx, |area, cx| {
            if tag_manager {
                area.set_center(
                    DockLayout::tabs().panel_view(panel_handle(panes[2].1.clone()), cx), window, cx,
                );
                area.set_dock(
                    DockPlacement::Left,
                    DockLayout::tabs().panel_view(panel_handle(panes[0].1.clone()), cx), window, cx,
                );
                area.set_dock_size(DockPlacement::Left, px(280.), window, cx);
                area.set_dock(
                    DockPlacement::Right,
                    DockLayout::tabs().panel_view(panel_handle(panes[1].1.clone()), cx), window, cx,
                );
                area.set_dock_size(DockPlacement::Right, px(300.), window, cx);
                return;
            }
            area.set_center(
                DockLayout::tabs().panel_view(panel_handle(panes[0].1.clone()), cx),
                window,
                cx,
            );
            let sidebar = panes
                .iter()
                .skip(1)
                .fold(DockLayout::v_split(), |layout, (_, pane)| {
                    layout.child(
                        DockLayout::tabs().panel_view(panel_handle(pane.clone()), cx),
                        None,
                    )
                });
            area.set_dock(DockPlacement::Right, sidebar, window, cx);
            area.set_dock_size(DockPlacement::Right, px(260.), window, cx);
        });
        let inspector = Self {
            area,
            panes,
            _skin: skin,
        };
        if let Some(saved) = saved {
            inspector.load(saved, window, cx);
        }
        inspector
    }

    pub fn dump(&self, cx: &App) -> DockAreaState {
        self.area.read(cx).dump(cx)
    }

    pub fn load(&self, mut layout: DockAreaState, window: &mut Window, cx: &mut App) -> bool {
        if !remove_legacy_node_details(&mut layout) {
            return false;
        }
        fn collect(node: &PanelState, names: &mut Vec<String>) {
            if matches!(node.info, gpui_kit::component::dock::PanelInfo::Panel(_)) {
                names.push(node.panel_name.clone());
            } else {
                for child in &node.children {
                    collect(child, names);
                }
            }
        }
        let mut names = Vec::new();
        collect(&layout.center, &mut names);
        for dock in [&layout.left_dock, &layout.right_dock, &layout.bottom_dock]
            .into_iter()
            .flatten()
        {
            collect(dock.panel(), &mut names);
        }
        let unique: std::collections::HashSet<_> = names.iter().collect();
        // Older tag layouts have no related-files pane; use the new default layout.
        if self.panes.iter().any(|(kind, _)| matches!(kind, Kind::RelatedFiles))
            && !names.iter().any(|name| name == Kind::RelatedFiles.name())
        {
            return false;
        }
        if unique.len() != names.len()
            || !names.iter().any(|name| name == Kind::Main.name())
            || names
                .iter()
                .any(|name| !self.panes.iter().any(|(kind, _)| kind.name() == name))
        {
            return false;
        }
        for (kind, pane) in &self.panes {
            let weak = pane.downgrade();
            register_panel(cx, kind.name(), move |_, _, _| {
                panel_handle(
                    weak.upgrade()
                        .expect("inspector pane must exist during restore"),
                )
            });
        }
        self.area
            .update(cx, |area, cx| area.load(layout, window, cx).is_ok())
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct TabInspectorState {
    pub layout: Option<DockAreaState>,
    pub visible: bool,
    #[serde(default)]
    pub filter_width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_collapsed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag_sidebar_visible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub narrow_tag_sidebar_visible: Option<bool>,
}

impl TabInspectorState {
    pub fn into_panel_state(self, mut panel: PanelState) -> PanelState {
        if let Ok(value) = serde_json::to_value(self) {
            panel.info = gpui_kit::component::dock::PanelInfo::Panel(value);
        }
        panel
    }
}
