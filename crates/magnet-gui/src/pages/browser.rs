use crate::pages::control;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, Selectable, Sizable, WindowExt,
    alert::Alert,
    button::{Button, ButtonGroup, ButtonVariants},
    label::Label,
    menu::{ContextMenuExt, PopupMenuItem},
    separator::Separator,
    toolbar::{Toolbar, ToolbarGroup},
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::{
    MagnetCore,
    jobs::ScanJob,
    models::{
        file::{FileEntry, FileKind, FilePreview, MissingFile, PreviewKind},
        graph::GraphData,
        tag::{Tag, TagFilterMode, TagTreeNode},
    },
    services::suggestions::SuggestionContext,
};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum BrowserView {
    Icons,
    List,
    Gallery,
}

struct RelinkPlan {
    destination: PathBuf,
    total: usize,
    pairs: Vec<(i64, String)>,
}

pub struct BrowserPage {
    core: Option<Arc<MagnetCore>>,
    current: Option<String>,
    last_root: Option<std::path::PathBuf>,
    last_db: Option<std::path::PathBuf>,
    back: Vec<Option<String>>,
    forward: Vec<Option<String>>,
    entries: Vec<FileEntry>,
    selected: Vec<String>,
    pending_selection: Option<String>,
    restored_selection: Vec<String>,
    selection_anchor: Option<String>,
    keyboard_cursor: Option<String>,
    file_focus: FocusHandle,
    gallery_scroll: ScrollHandle,
    preview: Option<FilePreview>,
    file_tags: Vec<Tag>,
    file_tag_counts: BTreeMap<i64, usize>,
    suggestions: Vec<Tag>,
    tags: Vec<Tag>,
    tag_tree: Vec<TagTreeNode>,
    filter: Vec<i64>,
    excluded_tags: Vec<i64>,
    closed_tags: HashSet<i64>,
    show_tag_sidebar: bool,
    narrow_sidebar_open: bool,
    search: Entity<InputState>,
    _search_subscription: Subscription,
    path_input: Entity<InputState>,
    _path_subscription: Subscription,
    editing_path: bool,
    path_error: Option<String>,
    query: String,
    error: Option<String>,
    scan: Option<ScanJob>,
    scan_error: Option<String>,
    pending_images: u64,
    refresh_generation: u64,
    detail_generation: u64,
    local_graph: Option<GraphData>,
    graph_positions: Vec<(f32, f32)>,
    graph_loading: bool,
    graph_focus: Option<String>,
    graph_generation: u64,
    graph_error: Option<String>,
    loading: bool,
    missing: Vec<MissingFile>,
    showing_missing: bool,
    missing_db: Option<PathBuf>,
    view: BrowserView,
    expanded_missing: Option<String>,
    relink_plan: Option<RelinkPlan>,
}

pub(super) struct OpenFileInTab(pub String);
pub(crate) struct OpenBrowserTab;

impl EventEmitter<OpenFileInTab> for BrowserPage {}
impl EventEmitter<OpenBrowserTab> for BrowserPage {}

impl BrowserPage {
    pub(crate) fn saved_tab(&self, id: u64) -> crate::workspace_state::BrowserTabState {
        let mut closed_tags: Vec<_> = self.closed_tags.iter().copied().collect();
        closed_tags.sort_unstable();
        crate::workspace_state::BrowserTabState {
            id,
            location: self.current.clone(),
            view: self.view,
            query: self.query.clone(),
            included: self.filter.clone(),
            excluded: self.excluded_tags.clone(),
            selected: self.selected.clone(),
            closed_tags,
            show_tag_sidebar: self.show_tag_sidebar,
        }
    }

    pub(crate) fn restore_tab(
        &mut self,
        state: &crate::workspace_state::BrowserTabState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self
            .core
            .as_ref()
            .and_then(|core| core.get_root_directory().ok().flatten());
        self.current = state.location.clone().filter(|path| {
            root.as_ref()
                .is_some_and(|root| Path::new(path).starts_with(root))
        });
        self.view = state.view;
        self.query = state.query.clone();
        self.filter = state.included.clone();
        self.excluded_tags = state.excluded.clone();
        self.closed_tags = state.closed_tags.iter().copied().collect();
        self.show_tag_sidebar = state.show_tag_sidebar;
        self.search.update(cx, |input, cx| {
            input.set_value(self.query.clone(), window, cx)
        });
        self.refresh(cx);
        self.restored_selection = state.selected.clone();
    }
    pub(crate) fn is_filtered(&self, id: i64) -> bool {
        self.filter.contains(&id) || self.excluded_tags.contains(&id)
    }
    pub(crate) fn is_excluded(&self, id: i64) -> bool {
        self.excluded_tags.contains(&id)
    }
    pub(crate) fn set_tag_filter(&mut self, id: i64, exclude: bool, cx: &mut Context<Self>) {
        self.filter.retain(|tag| *tag != id);
        self.excluded_tags.retain(|tag| *tag != id);
        if exclude {
            self.excluded_tags.push(id);
        } else {
            self.filter.push(id);
        }
        self.showing_missing = false;
        self.refresh(cx);
    }
    pub(crate) fn clear_tag_filter(&mut self, id: i64, cx: &mut Context<Self>) {
        self.filter.retain(|tag| *tag != id);
        self.excluded_tags.retain(|tag| *tag != id);
        self.refresh(cx);
    }
    pub(crate) fn select_sidebar_tag(&mut self, id: i64, cx: &mut Context<Self>) {
        self.showing_missing = false;
        self.toggle_filter(id, cx);
    }

    fn tag_sidebar_row(
        &self,
        node: TagTreeNode,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = node.tag.id;
        let excluded = self.is_excluded(id);
        let name = if excluded {
            format!("− {}", node.tag.name)
        } else {
            node.tag.name.clone()
        };
        let target = cx.entity().downgrade();
        let menu_target = target.clone();
        div()
            .id(("sidebar-tag-row", id as u64))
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
            .when(self.is_filtered(id), |row| {
                row.bg(cx.theme().sidebar_accent)
            })
            .child(super::tag_tree_label(
                &name,
                node.tag.color.as_deref(),
                node.has_children.then_some(expanded),
                ("sidebar-tag-toggle", id as u64),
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
            .on_click(cx.listener(move |page, _, _, cx| page.select_sidebar_tag(id, cx)))
            .context_menu(move |menu, _, _| {
                let include = menu_target.clone();
                let exclude = menu_target.clone();
                let clear = menu_target.clone();
                menu.item(PopupMenuItem::new("Include tag").on_click(move |_, _, cx| {
                    let _ = include.update(cx, |page, cx| page.set_tag_filter(id, false, cx));
                }))
                .item(PopupMenuItem::new("Exclude tag").on_click(move |_, _, cx| {
                    let _ = exclude.update(cx, |page, cx| page.set_tag_filter(id, true, cx));
                }))
                .item(
                    PopupMenuItem::new("Clear tag filter").on_click(move |_, _, cx| {
                        let _ = clear.update(cx, |page, cx| page.clear_tag_filter(id, cx));
                    }),
                )
            })
    }

    fn render_tag_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("browser-tag-sidebar")
            .w(px(190.))
            .h_full()
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .h_8()
                    .child(Label::new("Tag filters"))
                    .child(
                        Button::new("clear-browser-tag-filters")
                            .ghost()
                            .compact()
                            .xsmall()
                            .label("Clear")
                            .disabled(self.filter.is_empty() && self.excluded_tags.is_empty())
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.filter.clear();
                                page.excluded_tags.clear();
                                page.refresh(cx);
                            })),
                    ),
            )
            .child(
                div()
                    .id("browser-tag-tree-scroll")
                    .debug_selector(|| "sidebar-tags-scroll".to_string())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb_2()
                    .children(
                        super::visible_tag_tree(self.tag_tree.clone(), &self.closed_tags)
                            .into_iter()
                            .map(|(node, expanded)| {
                                self.tag_sidebar_row(node, expanded, cx).into_any_element()
                            }),
                    ),
            )
    }
    pub(super) fn open_tag_files(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.current.is_some() {
            self.back.push(self.current.take());
        }
        self.forward.clear();
        self.filter = vec![id];
        self.excluded_tags.clear();
        self.query.clear();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.showing_missing = false;
        self.refresh(cx);
    }
    pub(crate) fn open_missing(&mut self, cx: &mut Context<Self>) {
        self.showing_missing = true;
        self.missing_db = self
            .core
            .as_ref()
            .and_then(|core| core.active_db_path().ok());
        self.relink_plan = None;
        self.expanded_missing = None;
        if let Some(core) = &self.core {
            match core.missing_files() {
                Ok(files) => {
                    self.missing = files;
                    self.error = None;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        cx.notify();
    }
    pub(crate) fn tab_title(&self) -> String {
        self.current
            .as_deref()
            .or_else(|| self.last_root.as_deref().and_then(Path::to_str))
            .and_then(|p| Path::new(p).file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Library".into())
    }
    pub(crate) fn status_summary(&self) -> (String, String) {
        let left = if self.selected.is_empty() {
            format!("{} items", self.entries.len())
        } else {
            format!("{} selected", self.selected.len())
        };
        let right = if self.showing_missing {
            format!("{} missing", self.missing.len())
        } else if self.pending_images > 0 {
            format!("{} images pending", self.pending_images)
        } else if let Some(scan) = &self.scan {
            format!("Scan: {:?}", scan.status)
        } else {
            "Ready".into()
        };
        (left, right)
    }
    pub(crate) fn refresh_tab(&mut self, cx: &mut Context<Self>) {
        self.refresh(cx);
    }
    pub(crate) fn refresh_tag_metadata(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            match core.build_tag_tree() {
                Ok(tree) => {
                    self.tags = tree.iter().map(|node| node.tag.clone()).collect();
                    self.tag_tree = tree;
                }
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        if !self.selected.is_empty() {
            self.update_detail(cx);
        }
        cx.notify();
    }
    pub(crate) fn refresh_if_library_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(core) = &self.core
            && (core.active_db_path().ok() != self.last_db
                || core.get_root_directory().ok().flatten() != self.last_root)
        {
            self.refresh(cx);
        }
    }
    pub(crate) fn location(&self) -> Option<String> {
        self.current.clone()
    }
    pub(crate) fn open_location(&mut self, location: Option<String>, cx: &mut Context<Self>) {
        self.navigate(location, cx);
    }
    pub(super) fn request_file_tab(&mut self, path: String, cx: &mut Context<Self>) {
        cx.emit(OpenFileInTab(path));
    }
    pub(super) fn open_file_location(&mut self, path: String, cx: &mut Context<Self>) {
        let Some(parent) = Path::new(&path).parent() else {
            return;
        };
        self.current = if self.last_root.as_deref() == Some(parent) {
            None
        } else {
            Some(parent.to_string_lossy().into_owned())
        };
        self.refresh(cx);
        self.pending_selection = Some(path);
    }
    pub(crate) fn inspect_file(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.selected = path.into_iter().collect();
        self.update_detail(cx);
    }
    #[cfg(test)]
    pub(crate) fn preview_path(&self) -> Option<&str> {
        self.preview.as_ref().map(|preview| preview.path.as_str())
    }
    pub fn new(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_mode(core, window, cx, false)
    }

    pub(crate) fn new_inspector(
        core: Option<Arc<MagnetCore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with_mode(core, window, cx, true)
    }

    fn with_mode(
        core: Option<Arc<MagnetCore>>,
        window: &mut Window,
        cx: &mut Context<Self>,
        inspector_only: bool,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search file names"));
        let search_subscription = cx.subscribe(&search, |_: &mut Self, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = input.read(cx).value().to_string();
                let timer = cx
                    .background_executor()
                    .timer(std::time::Duration::from_millis(200));
                cx.spawn(async move |this, cx| {
                    timer.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.search.read(cx).value().as_ref() == query && this.query != query {
                            this.query = query;
                            this.refresh(cx);
                        }
                    });
                })
                .detach();
            }
        });
        let path_input = cx.new(|cx| InputState::new(window, cx).placeholder("Directory path"));
        let path_subscription = cx.subscribe_in(
            &path_input,
            window,
            |this: &mut Self, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } if this.editing_path => this.submit_path(window, cx),
                InputEvent::Blur if this.editing_path => {
                    this.editing_path = false;
                    this.path_error = None;
                    cx.notify();
                }
                _ => {}
            },
        );
        let mut page = Self {
            core,
            current: None,
            last_root: None,
            last_db: None,
            back: vec![],
            forward: vec![],
            entries: vec![],
            selected: vec![],
            pending_selection: None,
            restored_selection: Vec::new(),
            selection_anchor: None,
            keyboard_cursor: None,
            file_focus: cx.focus_handle(),
            gallery_scroll: ScrollHandle::new(),
            preview: None,
            file_tags: vec![],
            file_tag_counts: BTreeMap::new(),
            suggestions: vec![],
            tags: vec![],
            tag_tree: vec![],
            filter: vec![],
            excluded_tags: vec![],
            closed_tags: HashSet::new(),
            show_tag_sidebar: true,
            narrow_sidebar_open: false,
            search,
            _search_subscription: search_subscription,
            path_input,
            _path_subscription: path_subscription,
            editing_path: false,
            path_error: None,
            query: String::new(),
            error: None,
            scan: None,
            scan_error: None,
            pending_images: 0,
            refresh_generation: 0,
            detail_generation: 0,
            local_graph: None,
            graph_positions: vec![],
            graph_loading: false,
            graph_focus: None,
            graph_generation: 0,
            graph_error: None,
            loading: false,
            missing: Vec::new(),
            showing_missing: false,
            missing_db: None,
            view: BrowserView::List,
            expanded_missing: None,
            relink_plan: None,
        };
        if inspector_only {
            return page;
        }
        page.refresh(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                executor.timer(std::time::Duration::from_secs(1)).await;
                if this
                    .update(cx, |this, cx| {
                        this.poll_scan(cx);
                        this.reload_local_graph(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        page
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let root = match core.get_root_directory() {
            Ok(root) => root,
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        let db = match core.active_db_path() {
            Ok(db) => db,
            Err(e) => {
                self.error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        if root != self.last_root || self.last_db.as_ref() != Some(&db) {
            self.last_db = Some(db.clone());
            self.last_root = root.clone();
            self.current = None;
            self.back.clear();
            self.forward.clear();
            self.filter.clear();
            self.excluded_tags.clear();
            self.closed_tags.clear();
            self.showing_missing = false;
            self.missing.clear();
            self.scan = None;
            self.scan_error = core.ensure_initial_scan().err().map(|e| e.to_string());
        }
        if self.showing_missing {
            self.missing = core.missing_files().unwrap_or_default();
        }
        self.refresh_generation += 1;
        self.detail_generation += 1;
        let generation = self.refresh_generation;
        self.selected.clear();
        self.pending_selection = None;
        self.restored_selection.clear();
        self.selection_anchor = None;
        self.keyboard_cursor = None;
        self.graph_generation += 1;
        self.local_graph = None;
        self.graph_positions.clear();
        self.graph_loading = false;
        self.graph_focus = None;
        self.graph_error = None;
        self.preview = None;
        self.file_tags.clear();
        self.file_tag_counts.clear();
        self.suggestions.clear();
        self.error = None;
        self.loading = true;
        let path = self.current.clone();
        let query = self.query.clone();
        let filter = self.filter.clone();
        let excluded = self.excluded_tags.clone();
        let task = cx.background_executor().spawn(async move {
            let tree = core.build_tag_tree()?;
            let tags: Vec<_> = tree.iter().map(|node| node.tag.clone()).collect();
            let entries = if root.is_none() {
                Vec::new()
            } else if !query.trim().is_empty() || !filter.is_empty() || !excluded.is_empty() {
                core.search_index_excluding(
                    path.as_deref(),
                    Some(&query),
                    &filter,
                    &excluded,
                    TagFilterMode::And,
                )?
            } else {
                core.browse_directory(path.as_deref(), None, &[], TagFilterMode::And)?
            };
            Ok::<_, magnet_core::error::CoreError>((tags, tree, entries))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.refresh_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((tags, tree, entries)) => {
                        this.tags = tags;
                        this.tag_tree = tree;
                        this.entries = entries;
                        if let Some(path) = this.pending_selection.take()
                            && this.entries.iter().any(|entry| entry.path == path)
                        {
                            this.select(path, Modifiers::default(), cx);
                        }
                        if !this.restored_selection.is_empty() {
                            let paths = std::mem::take(&mut this.restored_selection);
                            this.selected = paths
                                .into_iter()
                                .filter(|path| this.entries.iter().any(|entry| &entry.path == path))
                                .collect();
                            this.selection_anchor = this.selected.first().cloned();
                            this.keyboard_cursor = this.selected.last().cloned();
                            this.update_detail(cx);
                        }
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn poll_scan(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if let Ok(count) = core.pending_image_analysis()
            && count != self.pending_images
        {
            let completed = count == 0 && self.pending_images > 0;
            self.pending_images = count;
            if completed && self.selected.len() == 1 {
                self.update_detail(cx);
            }
            cx.notify();
        }
        match core.latest_scan() {
            Ok(scan) => {
                let finished = scan.as_ref().is_some_and(|new| {
                    !new.status.is_active()
                        && self
                            .scan
                            .as_ref()
                            .is_none_or(|old| old.id != new.id || old.status.is_active())
                });
                if self.scan != scan {
                    self.scan = scan;
                    if finished {
                        self.refresh(cx);
                    }
                    cx.notify();
                }
            }
            Err(e) => {
                let error = Some(e.to_string());
                if self.scan_error != error {
                    self.scan_error = error;
                    cx.notify();
                }
            }
        }
    }

    pub(crate) fn scan_controls(&self) -> (bool, bool) {
        (
            self.last_root.is_some(),
            self.scan.as_ref().is_some_and(|s| s.status.is_active()),
        )
    }

    pub(crate) fn start_scan(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        self.scan_error = core.start_scan().err().map(|e| e.to_string());
        self.poll_scan(cx);
        cx.notify();
    }

    pub(crate) fn cancel_scan(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(scan)) = (&self.core, &self.scan) else {
            return;
        };
        self.scan_error = core.cancel_scan(scan.id).err().map(|e| e.to_string());
        self.poll_scan(cx);
        cx.notify();
    }

    fn choose_root(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select library directory".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let (Some(core), Some(path)) = (&this.core, paths.first()) {
                            match core.set_root_directory(&path.to_string_lossy()) {
                                Ok(_) => {
                                    this.current = None;
                                    this.back.clear();
                                    this.forward.clear();
                                    this.refresh(cx);
                                }
                                Err(e) => this.error = Some(e.to_string()),
                            }
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn navigate(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.current != path {
            self.back.push(self.current.clone());
            self.current = path;
            self.forward.clear();
            self.refresh(cx);
        }
    }

    fn path_crumbs(&self) -> Vec<(String, Option<String>)> {
        let Some(root) = &self.last_root else {
            return Vec::new();
        };
        let current = self.current.as_deref().map(Path::new).unwrap_or(root);
        let mut crumbs = vec![(
            root.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string()),
            None,
        )];
        let Ok(relative) = current.strip_prefix(root) else {
            return crumbs;
        };
        let mut path = root.clone();
        for component in relative.components() {
            path.push(component.as_os_str());
            crumbs.push((
                component.as_os_str().to_string_lossy().into_owned(),
                Some(path.to_string_lossy().into_owned()),
            ));
        }
        crumbs
    }

    fn begin_path_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = &self.last_root else { return };
        let path = self
            .current
            .clone()
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        self.editing_path = true;
        self.path_error = None;
        self.path_input.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.select_all(window, cx);
        });
        let focus = self.path_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn submit_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = &self.last_root else { return };
        let raw = self.path_input.read(cx).value();
        let result = (|| {
            let path = magnet_core::paths::resolve_user_path(&raw)?;
            let base = self.current.as_deref().map(Path::new).unwrap_or(root);
            let path = if path.is_absolute() {
                path
            } else {
                base.join(path)
            };
            let path = magnet_core::paths::canonicalize_dir(&path.to_string_lossy())?;
            magnet_core::paths::canonicalize_within_root(root, &path.to_string_lossy())
        })();
        match result {
            Ok(path) => {
                let next = (path != *root).then(|| path.to_string_lossy().into_owned());
                self.editing_path = false;
                self.path_error = None;
                self.navigate(next, cx);
                window.focus(&self.file_focus, cx);
            }
            Err(error) => self.path_error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn render_path_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.editing_path {
            return div()
                .flex_1()
                .min_w_0()
                .id("browser-path-editor")
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.editing_path = false;
                        this.path_error = None;
                        window.focus(&this.file_focus, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(Input::new(&self.path_input))
                .into_any_element();
        }
        let crumbs = self.path_crumbs();
        let last = crumbs.len().saturating_sub(1);
        let muted = cx.theme().muted_foreground;
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .child(
                div()
                    .id("browser-breadcrumb-scroll")
                    .min_w_0()
                    .overflow_x_scroll()
                    .flex()
                    .items_center()
                    .children(crumbs.into_iter().enumerate().map(|(index, (name, path))| {
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .when(index > 0, |el| {
                                el.child(div().text_color(muted).px_1().child("›"))
                            })
                            .child(
                                Button::new(("browser-crumb", index))
                                    .ghost()
                                    .compact()
                                    .xsmall()
                                    .label(name)
                                    .selected(index == last)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.navigate(path.clone(), cx)
                                    })),
                            )
                    })),
            )
            .child(
                div()
                    .id("browser-path-blank")
                    .debug_selector(|| "browser-path-blank".to_string())
                    .flex_1()
                    .min_w(px(16.))
                    .h_8()
                    .cursor_text()
                    .on_click(cx.listener(|this, _, window, cx| this.begin_path_edit(window, cx))),
            )
            .when(last == 0 && self.last_root.is_none(), |el| {
                el.child("No library")
            })
            .into_any_element()
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        let Some(current) = &self.current else { return };
        let Some(core) = &self.core else { return };
        let Ok(Some(root)) = core.get_root_directory() else {
            return;
        };
        let Some(parent) = std::path::Path::new(current).parent() else {
            return;
        };
        if parent == root {
            self.navigate(None, cx);
        } else if parent.starts_with(&root) {
            self.navigate(Some(parent.to_string_lossy().into_owned()), cx);
        }
    }

    fn history(&mut self, back: bool, cx: &mut Context<Self>) {
        let next = if back {
            self.back.pop()
        } else {
            self.forward.pop()
        };
        if let Some(path) = next {
            let old = std::mem::replace(&mut self.current, path);
            if back {
                self.forward.push(old);
            } else {
                self.back.push(old);
            }
            self.refresh(cx);
        }
    }

    fn select(&mut self, path: String, modifiers: Modifiers, cx: &mut Context<Self>) {
        self.keyboard_cursor = Some(path.clone());
        let additive = if cx.platform_info().is_mac() {
            modifiers.platform
        } else {
            modifiers.control
        };
        if modifiers.shift {
            let end = self.entries.iter().position(|e| e.path == path);
            let start = self
                .selection_anchor
                .as_ref()
                .and_then(|anchor| self.entries.iter().position(|e| &e.path == anchor));
            if let (Some(start), Some(end)) = (start, end) {
                let range = start.min(end)..=start.max(end);
                if !additive {
                    self.selected.clear();
                }
                for entry in &self.entries[range] {
                    if !self.selected.contains(&entry.path) {
                        self.selected.push(entry.path.clone());
                    }
                }
            } else {
                if !additive {
                    self.selected.clear();
                }
                if !self.selected.contains(&path) {
                    self.selected.push(path.clone());
                }
                self.selection_anchor = Some(path);
            }
        } else if additive {
            if let Some(index) = self.selected.iter().position(|p| p == &path) {
                self.selected.remove(index);
            } else {
                self.selected.push(path.clone());
            }
            self.selection_anchor = Some(path);
        } else {
            self.selected = vec![path.clone()];
            self.selection_anchor = Some(path);
        }
        self.update_detail(cx);
    }

    fn gallery_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let direction = match event.keystroke.key.as_str() {
            "left" => -1isize,
            "right" => 1isize,
            _ => return,
        };
        if self.entries.is_empty()
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.control
        {
            return;
        }
        let current = self
            .keyboard_cursor
            .as_ref()
            .and_then(|path| self.entries.iter().position(|entry| &entry.path == path));
        let index = match current {
            Some(index) => {
                (index as isize + direction).clamp(0, self.entries.len() as isize - 1) as usize
            }
            None if direction < 0 => self.entries.len() - 1,
            None => 0,
        };
        let path = self.entries[index].path.clone();
        if self.keyboard_cursor.as_ref() != Some(&path) {
            self.select(path, event.keystroke.modifiers, cx);
        }
        self.gallery_scroll.scroll_to_item(index);
        cx.stop_propagation();
    }

    fn selected_files(&self) -> Vec<String> {
        self.selected
            .iter()
            .filter(|path| {
                !self
                    .entries
                    .iter()
                    .any(|e| e.path.as_str() == path.as_str() && e.kind == FileKind::Directory)
            })
            .cloned()
            .collect()
    }

    fn update_detail(&mut self, cx: &mut Context<Self>) {
        let files = self.selected_files();
        let focus = (self.selected.len() == 1 && files.len() == 1).then(|| files[0].clone());
        self.focus_local_graph(focus, cx);
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.preview = None;
        self.file_tags.clear();
        self.file_tag_counts.clear();
        self.suggestions.clear();
        let Some(core) = self.core.clone() else {
            return;
        };
        let selected = files;
        let task = cx.background_executor().spawn(async move {
            let preview = if selected.len() == 1 {
                Some(core.get_file_preview(&selected[0])?)
            } else {
                None
            };
            let tags = core.list_tag_coverage(&selected)?;
            let excluded = tags
                .iter()
                .map(|(tag, _)| tag.name.to_lowercase())
                .collect();
            let contexts: Vec<_> = selected
                .iter()
                .map(|path| SuggestionContext {
                    path: Some(path),
                    name: std::path::Path::new(path)
                        .file_name()
                        .and_then(|n| n.to_str()),
                    mime_type: preview.as_ref().and_then(|p| p.mime_type.as_deref()),
                })
                .collect();
            let suggestions = if selected.is_empty() {
                Vec::new()
            } else {
                core.suggest_tags("", &contexts, &excluded, 20)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| s.tag)
                    .collect()
            };
            Ok::<_, magnet_core::error::CoreError>((preview, tags, suggestions))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                match result {
                    Ok((preview, tags, suggestions)) => {
                        this.preview = preview;
                        this.file_tag_counts =
                            tags.iter().map(|(tag, count)| (tag.id, *count)).collect();
                        this.file_tags = tags.into_iter().map(|(tag, _)| tag).collect();
                        this.suggestions = suggestions;
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn focus_local_graph(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.graph_generation += 1;
        self.graph_focus = path;
        self.local_graph = None;
        self.graph_positions.clear();
        self.graph_loading = false;
        self.graph_error = None;
        self.reload_local_graph(cx);
        cx.notify();
    }

    fn reload_local_graph(&mut self, cx: &mut Context<Self>) {
        if self.graph_loading {
            return;
        }
        let (Some(core), Some(path)) = (self.core.clone(), self.graph_focus.clone()) else {
            return;
        };
        self.graph_loading = true;
        let generation = self.graph_generation;
        let task = cx
            .background_executor()
            .spawn(async move { core.local_graph(&path) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.graph_generation != generation {
                    return;
                }
                this.graph_loading = false;
                match result {
                    Ok(graph) => {
                        if this.local_graph.as_ref() != Some(&graph) {
                            this.graph_positions = super::local_graph::positions(&graph);
                            this.local_graph = Some(graph);
                            cx.notify();
                        }
                        this.graph_error = None;
                    }
                    Err(error) => {
                        let error = Some(error.to_string());
                        if this.graph_error != error {
                            this.graph_error = error;
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn open_tag_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_files();
        if paths.is_empty() {
            return;
        }
        let target = cx.entity().downgrade();
        let tags = self
            .core
            .as_ref()
            .and_then(|core| core.build_tag_tree().ok())
            .unwrap_or_else(|| {
                self.tags
                    .iter()
                    .cloned()
                    .map(|tag| magnet_core::models::tag::TagTreeNode {
                        tag,
                        parent_tag_id: None,
                        depth: 0,
                        has_children: false,
                    })
                    .collect()
            });
        let picker =
            cx.new(|cx| super::tag_picker::TagPicker::new(target, paths, tags, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Add tags")
                .centered()
                .width(px(440.))
                .overlay_closable(false)
                .child(picker.clone())
        });
    }

    pub(super) fn apply_tags(
        &mut self,
        paths: &[String],
        names: &[String],
        cx: &mut Context<Self>,
    ) -> magnet_core::error::CoreResult<()> {
        let Some(core) = &self.core else {
            return Err(magnet_core::error::CoreError::OperationBlocked(
                "Library is unavailable".into(),
            ));
        };
        core.add_tags_to_files(paths, names)?;
        self.tag_tree = core.build_tag_tree()?;
        self.tags = self.tag_tree.iter().map(|node| node.tag.clone()).collect();
        self.error = None;
        self.update_detail(cx);
        Ok(())
    }

    pub(super) fn reveal_path(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            self.error = core
                .reveal_in_file_manager(path)
                .err()
                .map(|e| e.to_string());
            cx.notify();
        }
    }

    fn missing_groups(&self) -> BTreeMap<String, Vec<MissingFile>> {
        let mut groups = BTreeMap::new();
        for file in &self.missing {
            let parent = Path::new(&file.path)
                .parent()
                .unwrap_or(Path::new(""))
                .to_string_lossy()
                .into_owned();
            groups
                .entry(parent)
                .or_insert_with(Vec::new)
                .push(file.clone());
        }
        groups
    }

    fn plan_group(&self, parent: &str, path: &Path) -> magnet_core::error::CoreResult<RelinkPlan> {
        let core = self
            .core
            .as_ref()
            .ok_or(magnet_core::error::CoreError::RootNotSelected)?;
        let root = core
            .get_root_directory()?
            .ok_or(magnet_core::error::CoreError::RootNotSelected)?;
        let destination =
            magnet_core::paths::canonicalize_within_root(&root, &path.to_string_lossy())?;
        if !destination.is_dir() {
            return Err(magnet_core::error::CoreError::InvalidPath(
                "Select a directory".into(),
            ));
        }
        let files = self.missing_groups().remove(parent).unwrap_or_default();
        let pairs = files
            .iter()
            .filter_map(|file| {
                let candidate = destination.join(Path::new(&file.path).file_name()?);
                let target =
                    magnet_core::paths::canonical_file_in_root(&root, &candidate.to_string_lossy())
                        .ok()?;
                (target != Path::new(&file.path))
                    .then(|| (file.id, target.to_string_lossy().into_owned()))
            })
            .collect();
        Ok(RelinkPlan {
            destination,
            total: files.len(),
            pairs,
        })
    }

    fn locate_group(&mut self, parent: String, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select the folder containing the moved files".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            match this.plan_group(&parent, path) {
                                Ok(plan) => {
                                    this.relink_plan = Some(plan);
                                    this.error = None;
                                }
                                Err(e) => this.error = Some(e.to_string()),
                            }
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirm_group(&mut self, cx: &mut Context<Self>) {
        if !self.missing_library_current() {
            self.error =
                Some("The active library changed. Reopen Missing files from Settings.".into());
            cx.notify();
            return;
        }
        let (Some(core), Some(plan)) = (&self.core, &self.relink_plan) else {
            return;
        };
        match core.relink_missing_files(&plan.pairs) {
            Ok(()) => {
                self.relink_plan = None;
                self.missing = core.missing_files().unwrap_or_default();
                self.error = None;
                self.refresh(cx);
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        cx.notify();
    }

    fn relink(&mut self, id: i64, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Select the new location of the missing file".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |this, cx| {
                if !this.missing_library_current() {
                    this.error = Some(
                        "The active library changed. Reopen Missing files from Settings.".into(),
                    );
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let (Some(core), Some(path)) = (&this.core, paths.first()) {
                            match core.relink_missing_file(id, &path.to_string_lossy()) {
                                Ok(()) => {
                                    this.missing = core.missing_files().unwrap_or_default();
                                    this.error = None;
                                    this.refresh(cx);
                                }
                                Err(e) => this.error = Some(e.to_string()),
                            }
                        }
                    }
                    Ok(Err(e)) => this.error = Some(e.to_string()),
                    Err(e) => this.error = Some(e.to_string()),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn missing_library_current(&self) -> bool {
        self.missing_db.is_some()
            && self
                .core
                .as_ref()
                .and_then(|core| core.active_db_path().ok())
                == self.missing_db
    }

    fn add_named_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            match core.add_tag_to_files(&self.selected_files(), name.trim(), None, None) {
                Ok(_) => {
                    self.refresh_tag_metadata(cx);
                    self.error = None;
                    self.update_detail(cx);
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        cx.notify();
    }

    fn remove_tag(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            match core.remove_tag_from_files(&self.selected_files(), id) {
                Ok(_) => {
                    self.error = None;
                    self.update_detail(cx);
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        cx.notify();
    }

    fn confirm_apply_tag(&mut self, tag: Tag, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_files();
        let count = self.file_tag_counts.get(&tag.id).copied().unwrap_or(0);
        let target = cx.entity().downgrade();
        let name = tag.name;
        let message = format!(
            "Apply \"{name}\" to all {} selected files? It is currently on {count}.",
            paths.len()
        );
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            let paths = paths.clone();
            let name = name.clone();
            dialog.title("Apply tag to selection").child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(message.clone())
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("cancel-apply-tag")
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("confirm-apply-tag")
                                    .primary()
                                    .label("Apply to all")
                                    .on_click(move |_, window, cx| {
                                        let result = target.update(cx, |page, cx| {
                                            let result = page.apply_tags(
                                                &paths,
                                                std::slice::from_ref(&name),
                                                cx,
                                            );
                                            if let Err(error) = &result {
                                                page.error = Some(error.to_string());
                                                cx.notify();
                                            }
                                            result
                                        });
                                        if matches!(result, Ok(Ok(()))) {
                                            window.close_dialog(cx);
                                        }
                                    }),
                            ),
                    ),
            )
        });
    }

    fn toggle_filter(&mut self, id: i64, cx: &mut Context<Self>) {
        self.excluded_tags.retain(|v| *v != id);
        if self.filter.contains(&id) {
            self.filter.retain(|v| *v != id);
        } else {
            self.filter.push(id);
        }
        self.refresh(cx);
    }
}

fn is_image(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp"
            )
        })
}

fn size_label(size: Option<u64>) -> String {
    match size {
        Some(n) if n >= 1_048_576 => format!("{:.1} MB", n as f64 / 1_048_576.),
        Some(n) if n >= 1024 => format!("{:.1} KB", n as f64 / 1024.),
        Some(n) => format!("{n} B"),
        None => "—".into(),
    }
}

impl BrowserPage {
    fn entry_button(
        &self,
        index: usize,
        entry: &FileEntry,
        tiles: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path = entry.path.clone();
        let menu_path = path.clone();
        let page = cx.entity().downgrade();
        let dir = entry.kind == FileKind::Directory;
        let selected = self.selected.contains(&path);
        let icon = if dir {
            gpui_kit::component::IconName::Folder
        } else {
            gpui_kit::component::IconName::File
        };
        let row = div()
            .id(("entry", index))
            .debug_selector(move || format!("file-entry-{index}"))
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.file_focus, cx);
                let modifiers = event.modifiers();
                if event.click_count() == 2 && !modifiers.modified() {
                    if dir {
                        this.navigate(Some(path.clone()), cx);
                    } else if let Some(core) = &this.core {
                        this.error = core.open_in_default_app(&path).err().map(|e| e.to_string());
                        cx.notify();
                    }
                } else {
                    this.select(path.clone(), modifiers, cx);
                }
            }))
            .when(selected, |el| el.bg(cx.theme().secondary).rounded_md());
        let row = if tiles {
            row.w(px(96.))
                .h(px(92.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_1()
                .child(if !dir && is_image(&entry.path) {
                    img(PathBuf::from(&entry.path))
                        .w(px(68.))
                        .h(px(54.))
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                } else {
                    div().h(px(54.)).text_3xl().child(icon).into_any_element()
                })
                .child(
                    div()
                        .w_full()
                        .px_1()
                        .text_sm()
                        .truncate()
                        .child(entry.name.clone()),
                )
        } else {
            row.w_full()
                .min_w_0()
                .min_h(px(30.))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(entry.name.clone()),
                        ),
                )
                .child(
                    div()
                        .w(px(90.))
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(size_label(entry.size)),
                )
                .child(
                    div()
                        .w(px(90.))
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(
                            entry
                                .modified_unix_secs
                                .and_then(|n| i64::try_from(n).ok())
                                .and_then(|n| time::OffsetDateTime::from_unix_timestamp(n).ok())
                                .map(|d| d.date().to_string())
                                .unwrap_or_else(|| "—".into()),
                        ),
                )
        };
        row.context_menu(move |menu, _, _| {
            let page = page.clone();
            let path = menu_path.clone();
            menu.item(
                PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| {
                    let _ = page.update(cx, |page, cx| page.reveal_path(&path, cx));
                }),
            )
        })
    }

    fn missing_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.missing_groups();
        div().id("missing-groups").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3().p_3()
            .child(div().text_lg().child("Missing files"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("Files missing after a scan are grouped by their original folder. Choose a destination to review matching names."))
            .when(groups.is_empty(), |el| el.child("No missing files."))
            .children(groups.into_iter().filter(|_| self.relink_plan.is_none()).enumerate().map(|(index, (parent, files))| {
                let expanded = self.expanded_missing.as_ref() == Some(&parent);
                let toggle = parent.clone();
                let locate = parent.clone();
                div().flex().flex_col().gap_2().p_2().border_1().border_color(cx.theme().border).rounded_md()
                    .child(div().flex().items_center().gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(parent.clone()))
                        .child(format!("{} files", files.len()))
                        .child(Button::new(("expand-missing", index)).ghost().label(if expanded { "Hide" } else { "Show" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_missing = if this.expanded_missing.as_ref() == Some(&toggle) { None } else { Some(toggle.clone()) };
                                cx.notify();
                            })))
                        .child(Button::new(("locate-group", index)).label("Locate folder…")
                            .on_click(cx.listener(move |this, _, _, cx| this.locate_group(locate.clone(), cx)))))
                    .when(expanded, |el| el.children(files.into_iter().map(|file| {
                        let id = file.id;
                        div().flex().items_center().gap_2()
                            .child(div().flex_1().min_w_0().truncate().child(file.path))
                            .child(control!(("relink", id as u64), "Relink…", cx.listener(move |this, _, _, cx| this.relink(id, cx))))
                    })))
            }))
            .when_some(self.relink_plan.as_ref(), |el, plan| {
                el.child(div().flex().flex_col().gap_2().p_3().border_1().border_color(cx.theme().border).rounded_md()
                    .child(Label::new("Review matches"))
                    .child(plan.destination.display().to_string())
                    .child(format!("{} of {} filenames match. Confirm only if these are the original files.", plan.pairs.len(), plan.total))
                    .children(plan.pairs.iter().map(|(_, path)| div().text_sm().truncate().child(path.clone())))
                    .child(div().flex().gap_2()
                        .child(Button::new("confirm-group").label("Relink matches").disabled(plan.pairs.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_group(cx))))
                        .child(Button::new("cancel-group").label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                            this.relink_plan = None; cx.notify();
                        })))))
            })
    }

    pub(crate) fn render_missing_manager(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().flex().items_center().justify_end().p_2().child(
                    Button::new("refresh-missing")
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.open_missing(cx))),
                ),
            )
            .when_some(self.error.clone(), |el, error| {
                el.child(Alert::error("missing-error", error))
            })
            .child(self.missing_view(cx))
    }

    pub(crate) fn render_inspector(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.selected_files();
        div()
            .size_full()
            .id("inspector")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .when(self.selected.is_empty(), |el| {
                el.child("Select a file to view its details.")
            })
            .when(self.selected.len() > 1, |el| {
                el.child(format!("{} items selected", self.selected.len()))
            })
            .when(self.selected.len() == 1 && files.is_empty(), |el| {
                el.child(Label::new("Folder"))
                    .child(self.selected[0].clone())
            })
            .when_some(self.preview.as_ref(), |el, p| {
                el.when(p.preview_kind == PreviewKind::Image, |el| {
                    el.child(Label::new("Preview")).child(
                        img(PathBuf::from(p.thumbnail_path.as_ref().unwrap_or(&p.path)))
                            .w_full()
                            .h(px(140.))
                            .object_fit(ObjectFit::Contain),
                    )
                })
                .child(Separator::horizontal())
                .child(Label::new("Details"))
                .child(div().text_lg().child(p.name.clone()))
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(p.mime_type.clone().unwrap_or_else(|| "File".into())),
                )
                .child(format!("Size: {}", size_label(p.size)))
                .when_some(p.image_width.zip(p.image_height), |el, (w, h)| {
                    el.child(format!("Dimensions: {w} × {h}"))
                })
                .child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child(p.path.clone()),
                )
            })
            .when(!files.is_empty(), |el| {
                el.child(Separator::horizontal())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(Label::new("Tags"))
                            .child(
                                Button::new("add-tag")
                                    .ghost()
                                    .icon(gpui_kit::component::IconName::Plus)
                                    .accessibility_label("Add tags")
                                    .tooltip("Add tags")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_tag_picker(window, cx)
                                    })),
                            ),
                    )
                    .when(self.file_tags.is_empty(), |el| {
                        el.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child("No tags"),
                        )
                    })
                    .child(div().flex().flex_wrap().items_center().gap_1().children(
                        self.file_tags.iter().map(|tag| {
                            let id = tag.id;
                            let count = self.file_tag_counts.get(&id).copied().unwrap_or(0);
                            if count < files.len() {
                                let tag = tag.clone();
                                return Button::new(("apply-partial-tag", id as u64))
                                    .ghost()
                                    .compact()
                                    .xsmall()
                                    .p_0()
                                    .accessibility_label(format!("Apply {} to all", tag.name))
                                    .tooltip(format!("On {count} of {} files", files.len()))
                                    .child(
                                        super::tag_chip(&tag.name, tag.color.as_deref()).outline(),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.confirm_apply_tag(tag.clone(), window, cx)
                                    }))
                                    .into_any_element();
                            }
                            let color = super::tag_color(tag.color.as_deref())
                                .unwrap_or(cx.theme().muted_foreground);
                            super::tag_chip(&tag.name, tag.color.as_deref())
                                .child(
                                    Button::new(("remove-tag", id as u64))
                                        .ghost()
                                        .xsmall()
                                        .compact()
                                        .ml_1()
                                        .h_3()
                                        .min_w_0()
                                        .p_0()
                                        .child(div().text_color(color).child("×"))
                                        .accessibility_label(format!("Remove {}", tag.name))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.remove_tag(id, cx)
                                        })),
                                )
                                .into_any_element()
                        }),
                    ))
                    .child(
                        div()
                            .mt_1()
                            .p_2()
                            .rounded_md()
                            .bg(cx.theme().secondary)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(Label::new("Suggestions"))
                            .when(self.suggestions.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("No suggestions"),
                                )
                            })
                            .when(!self.suggestions.is_empty(), |el| {
                                el.child(div().flex().flex_wrap().gap_1().children(
                                    self.suggestions.iter().map(|tag| {
                                        let name = tag.name.clone();
                                        Button::new(("suggestion", tag.id as u64))
                                            .ghost()
                                            .compact()
                                            .xsmall()
                                            .p_0()
                                            .accessibility_label(format!("Add {}", name))
                                            .tooltip("Add tag")
                                            .child(super::tag_chip(&name, tag.color.as_deref()))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.add_named_tag(&name, cx)
                                            }))
                                    }),
                                ))
                            }),
                    )
            })
    }

    pub(crate) fn render_local_graph(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.selected_files();
        div()
            .id("local-graph-panel")
            .debug_selector(|| "local-graph-panel".to_string())
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .p_3()
            .child(super::local_graph::render(
                self.local_graph.as_ref(),
                &self.graph_positions,
                &self.tags,
                self.core.clone(),
                self.graph_error.as_deref(),
                files.first().filter(|_| self.selected.len() == 1),
                self.graph_focus.as_deref(),
                cx,
            ))
    }
}

impl Render for BrowserPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width < px(760.);
        let sidebar_visible = if narrow {
            self.narrow_sidebar_open
        } else {
            self.show_tag_sidebar
        };
        let portable = self
            .core
            .as_ref()
            .is_some_and(|core| core.is_portable_library().unwrap_or(false));
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .debug_selector(|| "browser-toolbar".to_string())
                    .min_w_0()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        Toolbar::new("browser-navigation-toolbar")
                            .w_full()
                            .min_w_0()
                            .child(
                                Button::new("new-browser-tab")
                                    .ghost()
                                    .icon(gpui_kit::component::IconName::Plus)
                                    .tooltip("New browser tab")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenBrowserTab))),
                            )
                            .child(
                                ToolbarGroup::new("browser-navigation")
                                    .label("Navigation")
                                    .child(
                                        Button::new("back")
                                            .icon(gpui_kit::component::IconName::ArrowLeft)
                                            .tooltip("Back")
                                            .disabled(self.back.is_empty())
                                            .on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.history(true, cx)
                                                }),
                                            ),
                                    )
                                    .child(
                                        Button::new("forward")
                                            .icon(gpui_kit::component::IconName::ArrowRight)
                                            .tooltip("Forward")
                                            .disabled(self.forward.is_empty())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.history(false, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("up")
                                            .icon(gpui_kit::component::IconName::ArrowUp)
                                            .tooltip("Parent folder")
                                            .disabled(self.current.is_none())
                                            .on_click(cx.listener(|this, _, _, cx| this.up(cx))),
                                    ),
                            )
                            .when(!portable, |bar| {
                                bar.child(
                                    Button::new("choose-root")
                                        .icon(Icon::default().path("icons/folder-open.svg"))
                                        .tooltip("Select folder")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.choose_root(cx)),
                                        ),
                                )
                            })
                            .content(self.render_path_bar(cx))
                            .content(Separator::vertical().h_5())
                            .content(
                                Button::new("toggle-browser-tag-sidebar")
                                    .ghost()
                                    .selected(sidebar_visible)
                                    .icon(Icon::default().path("icons/tags.svg"))
                                    .accessibility_label("Toggle tag filters")
                                    .tooltip("Toggle tag filters")
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        if narrow {
                                            page.narrow_sidebar_open = !page.narrow_sidebar_open;
                                        } else {
                                            page.show_tag_sidebar = !page.show_tag_sidebar;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .content(
                                ButtonGroup::new("browser-view-mode")
                                    .outline()
                                    .compact()
                                    .multiple(false)
                                    .children(
                                        [
                                            (BrowserView::Icons, "Icons", "icons/view-grid.svg"),
                                            (BrowserView::List, "List", "icons/view-list.svg"),
                                            (
                                                BrowserView::Gallery,
                                                "Gallery",
                                                "icons/view-gallery.svg",
                                            ),
                                        ]
                                        .into_iter()
                                        .map(
                                            |(view, label, icon)| {
                                                Button::new(("view", view as u64))
                                                    .selected(self.view == view)
                                                    .icon(Icon::default().path(icon))
                                                    .tooltip(label)
                                                    .accessibility_label(label)
                                            },
                                        ),
                                    )
                                    .on_click(cx.listener(
                                        |this, selected: &Vec<usize>, window, cx| {
                                            if let Some(&index) = selected.first() {
                                                if let Some(view) = [
                                                    BrowserView::Icons,
                                                    BrowserView::List,
                                                    BrowserView::Gallery,
                                                ]
                                                .get(index)
                                                {
                                                    this.view = *view;
                                                    if *view == BrowserView::Gallery {
                                                        window.focus(&this.file_focus, cx);
                                                    }
                                                    cx.notify();
                                                }
                                            }
                                        },
                                    )),
                            )
                            .content(div().w(px(160.)).child(Input::new(&self.search))),
                    ),
            )
            .when_some(self.path_error.clone(), |el, error| {
                el.child(Alert::error("browser-path-error", error))
            })
            .when_some(
                self.error.clone().or_else(|| self.scan_error.clone()),
                |el, error| el.child(Alert::error("browser-error", error)),
            )
            .when(
                !self.filter.is_empty() || !self.excluded_tags.is_empty(),
                |el| {
                    el.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("Tag filters"),
                            )
                            .children(
                                self.filter
                                    .iter()
                                    .map(|id| (*id, false))
                                    .chain(self.excluded_tags.iter().map(|id| (*id, true)))
                                    .filter_map(|(id, excluded)| {
                                        self.tags
                                            .iter()
                                            .find(|tag| tag.id == id)
                                            .map(|tag| (tag, excluded))
                                    })
                                    .map(|(tag, excluded)| {
                                        let id = tag.id;
                                        div()
                                            .id(("tag-filter", id as u64))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.clear_tag_filter(id, cx)
                                            }))
                                            .child(if excluded { "−" } else { "+" })
                                            .child(crate::pages::tag_chip(
                                                &tag.name,
                                                tag.color.as_deref(),
                                            ))
                                            .child("×")
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                    )
                },
            )
            .when(self.loading, |el| el.child("Loading…"))
            .child(
                div()
                    .flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .when(!narrow && sidebar_visible, |el| {
                        el.child(self.render_tag_sidebar(cx))
                    })
                    .child({
                        let el = div()
                            .id("file-browser-content")
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .track_focus(&self.file_focus)
                            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                let modifiers = event.keystroke.modifiers;
                                let command = if cx.platform_info().is_mac() {
                                    modifiers.platform
                                } else {
                                    modifiers.control
                                };
                                if command
                                    && !modifiers.shift
                                    && !modifiers.alt
                                    && event.keystroke.key.eq_ignore_ascii_case("a")
                                {
                                    this.selected = this
                                        .entries
                                        .iter()
                                        .map(|entry| entry.path.clone())
                                        .collect();
                                    this.selection_anchor = this.selected.first().cloned();
                                    this.keyboard_cursor = this.selected.last().cloned();
                                    this.update_detail(cx);
                                    cx.stop_propagation();
                                } else if this.view == BrowserView::Gallery {
                                    this.gallery_key(event, cx);
                                }
                            }));
                        match self.view {
                            BrowserView::List => el
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .px_3()
                                        .py_1()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(div().flex_1().child("Name"))
                                        .child(div().w(px(90.)).child("Size"))
                                        .child(div().w(px(90.)).child("Modified")),
                                )
                                .child(
                                    div()
                                        .id("entries")
                                        .debug_selector(|| "browser-list".to_string())
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .children(
                                            self.entries
                                                .iter()
                                                .enumerate()
                                                .map(|(i, e)| {
                                                    self.entry_button(i, e, false, cx)
                                                        .into_any_element()
                                                })
                                                .collect::<Vec<_>>(),
                                        ),
                                ),
                            BrowserView::Icons => el.child(
                                div()
                                    .id("entries")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_wrap()
                                    .content_start()
                                    .items_start()
                                    .gap(px(4.))
                                    .p_2()
                                    .children(
                                        self.entries
                                            .iter()
                                            .enumerate()
                                            .map(|(i, e)| {
                                                self.entry_button(i, e, true, cx).into_any_element()
                                            })
                                            .collect::<Vec<_>>(),
                                    ),
                            ),
                            BrowserView::Gallery => el
                                .child(
                                    div()
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_hidden()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .p_4()
                                        .when_some(self.preview.as_ref(), |el, p| {
                                            if p.preview_kind == PreviewKind::Image {
                                                el.child(
                                                    img(PathBuf::from(&p.path))
                                                        .size_full()
                                                        .object_fit(ObjectFit::Contain),
                                                )
                                            } else {
                                                el.child(p.name.clone())
                                            }
                                        })
                                        .when(self.preview.is_none(), |el| {
                                            el.child("Select a file to preview")
                                        }),
                                )
                                .child(
                                    div()
                                        .id("gallery-strip")
                                        .track_scroll(&self.gallery_scroll)
                                        .h(px(112.))
                                        .flex_shrink_0()
                                        .overflow_x_scroll()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .children(
                                            self.entries
                                                .iter()
                                                .enumerate()
                                                .map(|(i, e)| {
                                                    self.entry_button(i, e, true, cx)
                                                        .into_any_element()
                                                })
                                                .collect::<Vec<_>>(),
                                        ),
                                ),
                        }
                    })
                    .when(narrow && sidebar_visible, |el| {
                        el.child(
                            div()
                                .absolute()
                                .occlude()
                                .top_0()
                                .bottom_0()
                                .left_0()
                                .bg(cx.theme().background)
                                .border_l_1()
                                .border_color(cx.theme().border)
                                .child(self.render_tag_sidebar(cx)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{BrowserPage, BrowserView};
    use gpui_kit::gpui::{
        Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent,
        ParentElement, Render, Styled, Window, div, px, size,
    };
    use gpui_kit::{AppContext, TestAppContext};
    use gpui_kit::{component::Root, test::TestWindowExt};
    use magnet_core::MagnetCore;
    use magnet_core::paths::CorePaths;
    use std::fs;
    use std::sync::Arc;

    struct BrowserHarness {
        page: Entity<BrowserPage>,
    }

    #[gpui_kit::test]
    fn breadcrumb_navigation_and_path_entry(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        std::fs::create_dir_all(vault.join("one/two")).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Paths", vault.to_str().unwrap())
            .unwrap();
        let root_path = core.get_root_directory().unwrap().unwrap();
        let nested = root_path.join("one/two").to_string_lossy().into_owned();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core), window, cx));
            Root::new(cx.new(|_| BrowserHarness { page }), window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        let blank = cx.debug_bounds("browser-path-blank").unwrap().center();
        cx.simulate_click(blank, Modifiers::none());
        cx.run_until_parked();
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                assert!(page.editing_path);
                page.path_input
                    .update(cx, |input, cx| input.set_value(nested.clone(), window, cx));
            })
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(page.read(cx).current.as_deref(), Some(nested.as_str()));
            assert!(!page.read(cx).editing_path);
            window.click(("browser-crumb", 1usize), cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(
                page.read(cx).current.as_deref(),
                root_path.join("one").to_str()
            );
            window.click(("browser-crumb", 0usize), cx);
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert!(page.read(cx).current.is_none()));
    }
    impl Render for BrowserHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let inspector = self
                .page
                .update(cx, |page, cx| page.render_inspector(cx).into_any_element());
            let graph = self.page.update(cx, |page, cx| {
                page.render_local_graph(cx).into_any_element()
            });
            div()
                .size_full()
                .flex()
                .child(div().flex_1().min_w_0().child(self.page.clone()))
                .child(
                    div()
                        .w(px(230.))
                        .flex()
                        .flex_col()
                        .child(div().flex_1().child(inspector))
                        .child(div().h(px(300.)).child(graph)),
                )
        }
    }

    #[gpui_kit::test]
    fn suggestions_follow_folders_and_existing_tags(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        let folder = vault.join("collection/one");
        let cousin = vault.join("collection/two");
        let other = vault.join("other");
        for dir in [&folder, &cousin, &other] {
            fs::create_dir_all(dir).unwrap();
        }
        let selected = folder.join("selected.txt");
        let sibling = folder.join("sibling.txt");
        let nearby = cousin.join("nearby.txt");
        let related = other.join("related.txt");
        for file in [&selected, &sibling, &nearby, &related] {
            fs::write(file, "test").unwrap();
        }
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Suggestions", vault.to_str().unwrap())
            .unwrap();
        let add = |file: &std::path::Path, tag: &str| {
            core.add_tag_to_file(file.to_str().unwrap(), tag, None, None)
                .unwrap();
        };
        add(&selected, "Seed");
        add(&sibling, "Sibling");
        add(&nearby, "Cousin");
        add(&related, "Seed");
        add(&related, "Related");
        let root_tag = core.create_tag("Root choice", None, None).unwrap();
        core.create_tag_with_parent("Child choice", None, None, Some(root_tag.id))
            .unwrap();
        for i in 0..12 {
            core.create_tag(&format!("Unrelated {i}"), None, None)
                .unwrap();
        }
        let selected = selected
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let harness = cx.new(|_| BrowserHarness { page });
            Root::new(harness, window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        cx.update(|_, cx| page.update(cx, |page, cx| page.open_file_location(selected, cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let suggestions = &page.read(cx).suggestions;
            assert!(suggestions.len() > 5);
            let pos = |name: &str| suggestions.iter().position(|tag| tag.name == name).unwrap();
            assert!(pos("Sibling") < pos("Unrelated 0"));
            assert!(pos("Cousin") < pos("Unrelated 0"));
            assert!(pos("Related") < pos("Unrelated 0"));
            assert!(!suggestions.iter().any(|tag| tag.name == "Seed"));
        });
        let mut settings = core.get_settings().unwrap();
        settings.suggestions_include_root_tags = false;
        core.update_settings(&settings).unwrap();
        cx.update(|_, cx| page.update(cx, |page, cx| page.update_detail(cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let suggestions = &page.read(cx).suggestions;
            assert_eq!(suggestions.len(), 1);
            assert_eq!(suggestions[0].name, "Child choice");
        });
    }

    #[gpui_kit::test]
    fn finder_selection_uses_modifiers(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        fs::create_dir_all(&vault).unwrap();
        for name in ["a.txt", "b.txt", "c.txt", "d.txt"] {
            fs::write(vault.join(name), name).unwrap();
        }
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Selection", vault.to_str().unwrap())
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let harness = cx.new(|_| BrowserHarness { page });
            Root::new(harness, window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        let p0 = cx.debug_bounds("file-entry-0").unwrap().center();
        let p1 = cx.debug_bounds("file-entry-1").unwrap().center();
        let p2 = cx.debug_bounds("file-entry-2").unwrap().center();
        let p3 = cx.debug_bounds("file-entry-3").unwrap().center();
        cx.simulate_click(p0, Modifiers::none());
        cx.simulate_click(p2, Modifiers::none());
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 1));
        let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
        cx.simulate_click(p0, secondary);
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 2));
        cx.simulate_click(p0, secondary);
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 1));
        cx.simulate_click(
            p3,
            Modifiers {
                shift: true,
                ..Modifiers::none()
            },
        );
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 4));
        cx.simulate_click(p1, Modifiers::none());
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 1));
        cx.simulate_keystrokes("cmd-a");
        cx.update(|_, cx| assert_eq!(page.read(cx).selected.len(), 4));
        cx.update(|window, cx| window.click(("view", BrowserView::Icons as u64), cx));
        cx.simulate_resize(size(px(500.), px(800.)));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let first = cx.debug_bounds("file-entry-0").unwrap();
        let third = cx.debug_bounds("file-entry-2").unwrap();
        assert!(third.origin.y > first.origin.y);
        assert!(third.origin.y - first.origin.y <= px(100.));
        cx.update(|window, cx| window.click(("view", BrowserView::Gallery as u64), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let first = cx.debug_bounds("file-entry-0").unwrap().center();
        cx.simulate_click(first, Modifiers::none());
        cx.simulate_keystrokes("right");
        cx.update(|_, cx| {
            let page = page.read(cx);
            assert_eq!(page.selected, vec![page.entries[1].path.clone()]);
        });
        cx.simulate_keystrokes("left");
        cx.update(|_, cx| {
            let page = page.read(cx);
            assert_eq!(page.selected, vec![page.entries[0].path.clone()]);
        });
    }

    #[gpui_kit::test]
    fn partial_tags_require_confirmation(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        fs::create_dir_all(&vault).unwrap();
        let paths: Vec<_> = ["a.txt", "b.txt"]
            .into_iter()
            .map(|name| {
                let path = vault.join(name);
                fs::write(&path, "test").unwrap();
                path.canonicalize().unwrap().to_string_lossy().into_owned()
            })
            .collect();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Coverage", vault.to_str().unwrap())
            .unwrap();
        let partial = core
            .add_tag_to_file(&paths[0], "Partial", None, None)
            .unwrap()
            .into_iter()
            .find(|tag| tag.name == "Partial")
            .unwrap();
        for path in &paths {
            core.add_tag_to_file(path, "Shared", None, None).unwrap();
        }
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let harness = cx.new(|_| BrowserHarness { page });
            Root::new(harness, window, cx)
        });
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        cx.update(|_, cx| {
            page.update(cx, |page, cx| {
                page.selected = paths.clone();
                page.update_detail(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(page.read(cx).file_tag_counts[&partial.id], 1);
            assert!(
                page.read(cx)
                    .file_tag_counts
                    .values()
                    .any(|count| *count == 2)
            );
            window.click(("apply-partial-tag", partial.id as u64), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            core.list_tag_coverage(&paths)
                .unwrap()
                .iter()
                .find(|(tag, _)| tag.id == partial.id)
                .unwrap()
                .1,
            1
        );
        cx.update(|window, cx| window.click("cancel-apply-tag", cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click(("apply-partial-tag", partial.id as u64), cx));
        cx.run_until_parked();
        cx.update(|window, cx| window.click("confirm-apply-tag", cx));
        cx.run_until_parked();
        assert_eq!(
            core.list_tag_coverage(&paths)
                .unwrap()
                .iter()
                .find(|(tag, _)| tag.id == partial.id)
                .unwrap()
                .1,
            2
        );
    }

    #[gpui_kit::test]
    fn local_graph_follows_file_and_shared_tags(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        fs::create_dir_all(&vault).unwrap();
        let a = vault.join("a.txt");
        let b = vault.join("b.txt");
        let c = vault.join("c.txt");
        for path in [&a, &b, &c] {
            fs::write(path, "test").unwrap();
        }
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Graph test", vault.to_str().unwrap())
            .unwrap();
        let a = a.canonicalize().unwrap().to_string_lossy().into_owned();
        let b = b.canonicalize().unwrap().to_string_lossy().into_owned();
        let c = c.canonicalize().unwrap().to_string_lossy().into_owned();
        for path in [&a, &b] {
            core.add_tag_to_file(path, "Shared", None, None).unwrap();
        }
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let harness = cx.new(|_| BrowserHarness { page });
            Root::new(harness, window, cx)
        });
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        cx.update(|_, cx| {
            page.update(cx, |page, cx| page.select(a.clone(), Modifiers::none(), cx))
        });
        cx.run_until_parked();
        let related = cx.update(|_, cx| {
            let graph = page.read(cx).local_graph.as_ref().unwrap();
            assert_eq!(graph.nodes.len(), 3);
            assert_eq!(graph.edges.len(), 2);
            assert!(!graph.nodes.iter().any(|n| n.id.ends_with(&c)));
            graph.nodes.iter().position(|n| n.id.ends_with(&b)).unwrap()
        });
        assert_eq!(related, 2);
        let point = cx.debug_bounds("local-graph-node-2").unwrap().center();
        cx.simulate_click(point, Modifiers::none());
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).graph_focus.as_deref(), Some(b.as_str()));
            assert_eq!(
                page.read(cx).local_graph.as_ref().unwrap().nodes[0].label,
                "b.txt"
            );
        });
        cx.update(|window, cx| window.click("graph-return", cx));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(page.read(cx).graph_focus.as_deref(), Some(a.as_str())));
        core.add_tag_to_file(&a, "New tag", None, None).unwrap();
        cx.update(|_, cx| page.update(cx, |page, cx| page.reload_local_graph(cx)));
        cx.run_until_parked();
        cx.update(|_, cx| {
            let page = page.read(cx);
            assert!(
                page.local_graph
                    .as_ref()
                    .unwrap()
                    .nodes
                    .iter()
                    .any(|n| n.label == "New tag")
            );
            assert!(
                page.graph_positions
                    .iter()
                    .all(|(x, y)| x.is_finite() && y.is_finite())
            );
            assert_eq!(
                page.graph_positions.len(),
                page.local_graph.as_ref().unwrap().nodes.len()
            );
        });
    }

    #[gpui_kit::test]
    fn browse_select_and_tag_with_kit_controls(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let vault = temp.path().join("vault");
        let folder = vault.join("Documents");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("notes.txt"), "Notes").unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("UI test", vault.to_str().unwrap())
            .unwrap();

        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| BrowserPage::new(Some(core.clone()), window, cx));
            let harness = cx.new(|_| BrowserHarness { page });
            Root::new(harness, window, cx)
        });

        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<BrowserHarness>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        let point = cx.debug_bounds("file-entry-0").unwrap().center();
        cx.simulate_event(MouseDownEvent {
            position: point,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: point,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count: 2,
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).entries.len(), 1);
            assert!(page.read(cx).current.is_some());
        });
        let point = cx.debug_bounds("file-entry-0").unwrap().center();
        cx.simulate_click(point, Default::default());
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).selected.len(), 1);
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert!(page.read(cx).preview.is_some());
            page.update(cx, |page, cx| page.add_named_tag("Research", cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(page.read(cx).file_tags[0].name, "Research");
            window.click("back", cx);
            assert!(page.read(cx).current.is_none());
            window.click("forward", cx);
            assert!(page.read(cx).current.is_some());
        });
    }

    #[gpui_kit::test]
    fn review_and_relink_missing_folder(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let root_dir = temp.path().join("files");
        let old = root_dir.join("old");
        let moved = root_dir.join("moved");
        fs::create_dir_all(&old).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Workspace", root_dir.to_str().unwrap())
            .unwrap();
        for name in ["one.txt", "two.txt"] {
            let path = old.join(name);
            fs::write(&path, name).unwrap();
            core.add_tag_to_file(path.to_str().unwrap(), "Saved", None, None)
                .unwrap();
        }
        fs::rename(&old, &moved).unwrap();
        core.start_scan().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let scan = core.latest_scan().unwrap().unwrap();
            if !scan.status.is_active() {
                assert_eq!(scan.status, magnet_core::jobs::ScanStatus::Completed);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "scan timed out");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let page = cx.new(|cx| {
                super::super::missing_files::MissingFilesWindow::new(core.clone(), window, cx)
            });
            Root::new(page, window, cx)
        });
        cx.run_until_parked();
        let page = cx.update(|_, cx| {
            root.read(cx)
                .view()
                .clone()
                .downcast::<super::super::missing_files::MissingFilesWindow>()
                .unwrap()
                .read(cx)
                .page
                .clone()
        });
        cx.update(|_, cx| {
            assert_eq!(page.read(cx).missing.len(), 2);
            page.update(cx, |page, cx| {
                let parent = page.missing_groups().into_keys().next().unwrap();
                let plan = page.plan_group(&parent, &moved).unwrap();
                assert_eq!(plan.pairs.len(), 2);
                page.relink_plan = Some(plan);
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("confirm-group", cx);
            assert!(page.read(cx).missing.is_empty());
        });
        for name in ["one.txt", "two.txt"] {
            let tags = core
                .list_tags_for_file(moved.join(name).to_str().unwrap())
                .unwrap();
            assert_eq!(tags[0].name, "Saved");
        }
    }
}
