use crate::pages::control;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Selectable, Sizable, WindowExt,
    alert::Alert,
    button::{Button, ButtonGroup, ButtonVariants},
    checkbox::Checkbox,
    label::Label,
    menu::{ContextMenuExt, PopupMenuItem},
    popover::Popover,
    resizable::{h_resizable, resizable_panel, v_resizable},
    scroll::{Scrollbar, ScrollbarMode},
    separator::Separator,
    slider::{Slider, SliderEvent, SliderState},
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

impl BrowserView {
    pub(crate) const ALL: [Self; 3] = [Self::Icons, Self::List, Self::Gallery];

    pub(crate) fn setting(self) -> &'static str {
        match self {
            Self::Icons => "icons",
            Self::List => "list",
            Self::Gallery => "gallery",
        }
    }

    pub(crate) fn from_setting(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|view| view.setting() == value)
            .unwrap_or(Self::List)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Icons => "Icons",
            Self::List => "List",
            Self::Gallery => "Gallery",
        }
    }

    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Icons => "icons/view-grid.svg",
            Self::List => "icons/view-list.svg",
            Self::Gallery => "icons/view-gallery.svg",
        }
    }
}

struct RelinkPlan {
    destination: PathBuf,
    total: usize,
    pairs: Vec<(i64, String)>,
}

#[derive(PartialEq, Eq)]
struct BrowserScope {
    db: PathBuf,
    root: Option<PathBuf>,
    location: Option<String>,
    query: String,
    included: Vec<i64>,
    excluded: Vec<i64>,
    include_subfolders: bool,
    media_filter: u8,
}

pub struct BrowserPage {
    core: Option<Arc<MagnetCore>>,
    inspector_only: bool,
    related_only: bool,
    current: Option<String>,
    last_root: Option<std::path::PathBuf>,
    last_db: Option<std::path::PathBuf>,
    back: Vec<Option<String>>,
    forward: Vec<Option<String>>,
    entries: Vec<FileEntry>,
    selected: Vec<String>,
    selected_paths: HashSet<String>,
    selected_drag_files: Arc<Vec<String>>,
    directory_paths: HashSet<String>,
    pending_selection: Option<String>,
    restored_selection: Vec<String>,
    selection_scope: Option<BrowserScope>,
    selection_anchor: Option<String>,
    keyboard_cursor: Option<String>,
    file_focus: FocusHandle,
    gallery_scroll: gpui_kit::base::VirtualListScrollHandle,
    tag_scroll: ScrollHandle,
    list_scroll: UniformListScrollHandle,
    icons_scroll: UniformListScrollHandle,
    icon_columns: usize,
    preview: Option<FilePreview>,
    media_thumbnails: std::collections::HashMap<String, PathBuf>,
    visible_thumbnails: Vec<String>,
    video_player: Option<(String, Entity<gpui_mpv::Player>, Subscription)>,
    video_error: Option<String>,
    file_tags: Vec<Tag>,
    file_tag_counts: BTreeMap<i64, usize>,
    suggestions: Vec<Tag>,
    tags: Vec<Tag>,
    tag_tree: Vec<TagTreeNode>,
    filter: Vec<i64>,
    excluded_tags: Vec<i64>,
    filter_history: super::filter_history::FilterHistory,
    closed_tags: HashSet<i64>,
    show_tag_sidebar: bool,
    include_subfolders: bool,
    // Zero means all types; bits select images, videos and other files.
    media_filter: u8,
    thumbnail_size: f32,
    thumbnail_slider: Entity<SliderState>,
    _thumbnail_subscription: Subscription,
    filter_split: crate::filter_split::FilterSplit,
    narrow_sidebar_open: bool,
    search: Entity<InputState>,
    _search_subscription: Subscription,
    path_input: Entity<InputState>,
    _path_subscription: Subscription,
    editing_path: bool,
    crumb_menu: Option<usize>,
    crumb_hover_generation: u64,
    crumb_folders: Vec<FileEntry>,
    crumb_scroll: ScrollHandle,
    crumb_center_pending: bool,
    path_error: Option<String>,
    query: String,
    error: Option<String>,
    scan: Option<ScanJob>,
    scan_error: Option<String>,
    scan_blink: bool,
    pending_images: u64,
    thumbnail_revision: (i64, i64),
    thumbnail_reload: u64,
    refresh_generation: u64,
    refresh_token: Arc<std::sync::atomic::AtomicU64>,
    scan_polling: bool,
    detail_generation: u64,
    local_graph: Option<GraphData>,
    graph_positions: Vec<(f32, f32)>,
    graph_viewport_side: Pixels,
    graph_loading: bool,
    graph_focus: Option<String>,
    graph_snapshot: bool,
    graph_generation: u64,
    graph_monitor: Option<(PathBuf, magnet_core::services::graph::GraphChangeMonitor)>,
    _depth_subscription: Subscription,
    depth_slider: Entity<SliderState>,
    _depth_slider_subscription: Subscription,
    _bookmarks_subscription: Subscription,
    local_click_generation: u64,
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
#[derive(Clone)]
struct DragLibraryTag {
    id: i64,
    name: String,
    color: Option<String>,
    db: PathBuf,
    cursor_offset: Point<Pixels>,
}

impl Render for DragLibraryTag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .ml(self.cursor_offset.x + px(8.))
            .mt(self.cursor_offset.y + px(12.))
            .child(super::tag_chip(&self.name, self.color.as_deref()))
    }
}

#[derive(Clone)]
struct DragFiles {
    paths: Arc<Vec<String>>,
    label: String,
    db: PathBuf,
}

struct DragFilesPreview {
    label: String,
    cursor_offset: Point<Pixels>,
}

impl Render for DragFilesPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI anchors the drag view to the source's origin. Offset the badge
        // by the original grab position so it follows the cursor.
        div().ml(self.cursor_offset.x + px(8.)).mt(self.cursor_offset.y + px(12.))
            .px_2().py_1().rounded_md().bg(cx.theme().secondary)
            .child(self.label.clone())
    }
}
pub(super) struct RelatedFiltersCleared;
pub(super) struct LocalGraphFilter {
    pub id: i64,
    pub exclude: bool,
}

impl EventEmitter<OpenFileInTab> for BrowserPage {}
impl EventEmitter<LocalGraphFilter> for BrowserPage {}
impl EventEmitter<RelatedFiltersCleared> for BrowserPage {}

fn playback_error_message(error: gpui_mpv::Error) -> String {
    match error {
        gpui_mpv::Error::LibmpvNotFound { .. } => {
            let guidance = if cfg!(target_os = "macos") {
                "Install mpv with `brew install mpv`, then restart Magnet. For a custom installation, set GPUI_MPV_LIBMPV to the libmpv.2.dylib path."
            } else if cfg!(target_os = "windows") {
                "Place libmpv-2.dll and its dependencies beside Magnet.exe, then restart Magnet."
            } else {
                "Install libmpv.so.2, then restart Magnet. You can also set GPUI_MPV_LIBMPV to its absolute path."
            };
            format!("Video playback requires libmpv. {guidance}")
        }
        other => format!("Video playback failed: {other}"),
    }
}

// Wayland presents video beneath the GPUI surface. A separate transparent
// window keeps the application's opaque dock backgrounds from hiding it.
struct VideoWindow {
    player: Option<Entity<gpui_mpv::Player>>,
    _subscription: Option<Subscription>,
    error: Option<String>,
}

impl VideoWindow {
    fn new(path: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let result = gpui_mpv::Player::open(window, cx).and_then(|player| {
            player.read(cx).load(path)?;
            Ok(player)
        });
        match result {
            Ok(player) => Self {
                _subscription: Some(cx.observe(&player, |_, _, cx| cx.notify())),
                player: Some(player),
                error: None,
            },
            Err(error) => Self { player: None, _subscription: None, error: Some(playback_error_message(error)) },
        }
    }
}

impl Render for VideoWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(player) = &self.player else {
            return div().size_full().bg(cx.theme().background)
                .child(self.error.clone().unwrap_or_else(|| "Playback unavailable".into())).into_any_element();
        };
        let state = player.read(cx).state();
        let controls = div().absolute().bottom_2().left_2().flex().items_center().gap_2()
            .p_2().rounded_md().bg(cx.theme().background).occlude()
            .child(Button::new("window-back").ghost().label("−10s").on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = &this.player { p.read(cx).seek_by(-10.); }
            })))
            .child(Button::new("window-play").outline().label(if state.paused || state.ended { "Play" } else { "Pause" })
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(p) = &this.player {
                        let player = p.read(cx);
                        if player.state().ended { player.seek_to(0.); player.play(); }
                        else { player.toggle_pause(); }
                    }
                })))
            .child(Button::new("window-forward").ghost().label("+10s").on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = &this.player { p.read(cx).seek_by(10.); }
            })))
            .child(format!("{} / {}", video_time(state.position.unwrap_or(0.)), video_time(state.duration.unwrap_or(0.))))
            .when_some(state.error.clone(), |el, error| el.child(div().text_color(cx.theme().danger).child(error.to_string())));
        gpui_mpv::VideoView::new(player).child(controls).into_any_element()
    }
}

impl BrowserPage {
    pub(crate) fn refresh_media_filter(&mut self, cx: &mut Context<Self>) {
        if self.media_filter != 0 { self.refresh(cx); }
    }
    pub(crate) fn tag_sidebar_state(&self) -> (bool, bool) {
        (self.show_tag_sidebar, self.narrow_sidebar_open)
    }

    pub(crate) fn restore_tag_sidebar(&mut self, visible: Option<bool>, narrow: Option<bool>, cx: &mut Context<Self>) {
        if let Some(visible) = visible { self.show_tag_sidebar = visible; }
        if let Some(narrow) = narrow { self.narrow_sidebar_open = narrow; }
        cx.notify();
    }
    fn play_video(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_video();
        self.video_error = None;
        if cfg!(target_os = "linux") {
            let bounds = Bounds::centered(None, size(px(800.), px(500.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            cx.open_window(options, move |window, cx| {
                let view = cx.new(|cx| VideoWindow::new(path, window, cx));
                cx.new(|cx| gpui_kit::base::Root::new(view, window, cx).bg(transparent_black()))
            }).detach_and_log_err(cx);
            return;
        }
        let result = (|| -> gpui_mpv::Result<_> {
            let player = gpui_mpv::Player::open(window, cx)?;
            player.read(cx).load(path.clone())?;
            Ok(player)
        })();
        match result {
            Ok(player) => {
                let subscription = cx.observe(&player, |_, _, cx| cx.notify());
                self.video_player = Some((path, player, subscription));
            }
            Err(error) => self.video_error = Some(playback_error_message(error)),
        }
        cx.notify();
    }

    fn stop_video(&mut self) {
        if let Some((_, player, _)) = self.video_player.take() {
            // Dropping the player also releases its native surface.
            drop(player);
        }
    }

    fn video_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some((_, player, _)) = &self.video_player else { return div().into_any_element() };
        let state = player.read(cx).state();
        let paused = state.paused || state.ended;
        let position = state.position.unwrap_or(0.);
        let duration = state.duration.unwrap_or(0.);
        div().flex().items_center().gap_2().p_2()
            .child(Button::new("video-back").ghost().label("−10s")
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some((_, p, _)) = &page.video_player { p.read(cx).seek_by(-10.); }
                })))
            .child(Button::new("video-pause").outline().label(if paused { "Play" } else { "Pause" })
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some((_, p, _)) = &page.video_player {
                        let player = p.read(cx);
                        if player.state().ended { player.seek_to(0.); player.play(); }
                        else { player.toggle_pause(); }
                    }
                })))
            .child(Button::new("video-forward").ghost().label("+10s")
                .on_click(cx.listener(|page, _, _, cx| {
                    if let Some((_, p, _)) = &page.video_player { p.read(cx).seek_by(10.); }
                })))
            .child(format!("{} / {}", video_time(position), video_time(duration)))
            .when_some(state.error.clone(), |el, error| el.child(div().text_color(cx.theme().danger).child(error.to_string())))
            .child(Button::new("video-stop").ghost().label("Stop")
                .on_click(cx.listener(|page, _, _, cx| { page.stop_video(); cx.notify(); })))
            .into_any_element()
    }

    fn video_preview(&self, preview: &FilePreview, cx: &mut Context<Self>) -> AnyElement {
        let player = self.video_player.as_ref().filter(|(path, _, _)| path == &preview.path);
        if let Some((_, player, _)) = player {
            return div().size_full().flex().flex_col().min_h_0()
                .child(div().flex_1().min_h_0().child(gpui_mpv::VideoView::new(player)))
                .child(self.video_controls(cx)).into_any_element();
        }
        let path = preview.path.clone();
        let thumbnail = preview.thumbnail_path.as_ref().map(PathBuf::from);
        div().size_full().relative().flex().items_center().justify_center()
            .when_some(thumbnail, |el, image| el.child(
                img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Contain)
            ))
            .child(div().flex().flex_col().items_center().gap_2()
                .child(Button::new("play-video").outline().label("Play Video")
                    .on_click(cx.listener(move |page, _, window, cx| page.play_video(path.clone(), window, cx))))
                .when_some(self.video_error.clone(), |el, error| el.child(
                    div().w(px(440.)).max_w_full().p_3().rounded_md()
                        .bg(cx.theme().background).text_color(cx.theme().danger).child(error)
                )))
            .into_any_element()
    }

    fn drag_files(&self, path: &str) -> Option<DragFiles> {
        let db = self.last_db.clone()?;
        let paths = if self.selected_paths.contains(path) {
            self.selected_drag_files.clone()
        } else {
            Arc::new(vec![path.to_owned()])
        };
        let label = if paths.len() > 1 {
            format!("{} files", paths.len())
        } else {
            Path::new(path).file_name()?.to_string_lossy().into_owned()
        };
        Some(DragFiles { paths, label, db })
    }

    fn apply_dropped_tag(
        &mut self,
        tag: &DragLibraryTag,
        paths: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.core.as_ref().and_then(|core| core.active_db_path().ok()).as_ref() != Some(&tag.db) {
            return;
        }
        let Some(name) = self.tags.iter().find(|existing| existing.id == tag.id).map(|tag| tag.name.clone()) else {
            return;
        };
        match self.apply_tags(paths, &[name], cx) {
            Ok(()) => {
                let main = window.window_handle();
                cx.defer(move |cx| {
                    crate::app::update_app(main, cx, |root, _, cx| root.tags_changed(cx));
                });
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
    pub(crate) fn menu_state(&self, state: &mut crate::menu::State) {
        state.view = Some(self.view);
        state.can_back = !self.back.is_empty();
        state.can_forward = !self.forward.is_empty();
        state.can_up = self.current.is_some();
        state.selected_files = self.selected_drag_files.len();
        state.has_tag_filters = !self.filter.is_empty() || !self.excluded_tags.is_empty();
        let (library, scanning) = self.scan_controls();
        state.has_library = library;
        state.scanning = scanning;
    }

    pub(crate) fn menu_action(
        &mut self,
        command: crate::menu::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::menu::Command as C;
        if matches!(command, C::ApplyTags | C::MoveFiles | C::TrashFiles)
            && (window.has_active_sheet(cx) || window.has_active_dialog(cx))
        {
            return;
        }
        match command {
            C::ApplyTags => self.open_tag_picker(window, cx),
            C::OpenSelected | C::OpenSelectedTab => {
                let files = self.selected_files();
                if let [path] = files.as_slice() {
                    if command == C::OpenSelected {
                        self.open_in_default_app(path, cx);
                    } else {
                        self.request_file_tab(path.clone(), cx);
                    }
                }
            }
            C::MoveFiles | C::TrashFiles => {
                if let Some(path) = self.selected_files().first() {
                    if command == C::MoveFiles {
                        self.open_move_files(path, window, cx);
                    } else {
                        self.confirm_trash_files(path, window, cx);
                    }
                }
            }
            C::DeselectFiles => {
                self.selected.clear();
                self.selection_anchor = None;
                self.keyboard_cursor = None;
                self.update_detail(cx);
            }
            C::ToggleTagFilters if !self.related_only => {
                if window.viewport_size().width < px(760.) {
                    self.narrow_sidebar_open = !self.narrow_sidebar_open;
                } else {
                    self.show_tag_sidebar = !self.show_tag_sidebar;
                }
                cx.notify();
            }
            C::ClearTagFilters => self.clear_all_tag_filters(cx),
            C::IncludeSubfolders if !self.related_only => {
                self.include_subfolders = !self.include_subfolders;
                self.refresh(cx);
            }
            C::BookmarkFolder if !self.related_only => {
                if let Some(path) = self.current.as_ref().map(PathBuf::from).or_else(|| self.last_root.clone()) {
                    let bookmarked = crate::bookmarks::contains(&path, cx);
                    self.set_bookmark(&path, !bookmarked, cx);
                }
            }
            C::Back => self.history(true, cx),
            C::Forward => self.history(false, cx),
            C::Parent => self.up(cx),
            C::GoToFolder => self.begin_path_edit(window, cx),
            C::Refresh => self.refresh(cx),
            C::ScanLibrary if self.scan_controls() == (true, false) => self.start_scan(cx),
            C::Icons | C::List | C::Gallery => {
                self.view = match command {
                    C::Icons => BrowserView::Icons,
                    C::List => BrowserView::List,
                    _ => BrowserView::Gallery,
                };
                if self.view == BrowserView::Gallery {
                    self.scroll_gallery_to_selection();
                }
                cx.notify();
            }
            C::SelectAll => {
                self.selected = self.entries.iter().map(|entry| entry.path.clone()).collect();
                self.selection_anchor = self.selected.first().cloned();
                self.keyboard_cursor = self.selected.last().cloned();
                self.update_detail(cx);
            }
            C::OpenFolder if self.last_root.is_some() => {
                let receiver = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some("Open folder".into()),
                });
                cx.spawn(async move |this, cx| {
                    let result = receiver.await;
                    let _ = this.update(cx, |this, cx| {
                        match result {
                            Ok(Ok(Some(paths))) => {
                                if let (Some(root), Some(path)) = (&this.last_root, paths.first()) {
                                    match magnet_core::paths::canonicalize_within_root(root, &path.to_string_lossy()) {
                                        Ok(path) => {
                                            let next = (path != *root).then(|| path.to_string_lossy().into_owned());
                                            this.navigate(next, cx);
                                        }
                                        Err(error) => this.error = Some(error.to_string()),
                                    }
                                }
                            }
                            Ok(Err(error)) => this.error = Some(error.to_string()),
                            Err(error) => this.error = Some(error.to_string()),
                            _ => {}
                        }
                        cx.notify();
                    });
                }).detach();
            }
            _ => {}
        }
    }
    pub(super) fn open_in_default_app(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            self.error = core.open_in_default_app(path).err().map(|e| e.to_string());
            cx.notify();
        }
    }

    pub(crate) fn filter_width(&self) -> f32 {
        self.filter_split.width()
    }

    pub(crate) fn restore_filter_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        self.filter_split.restore(width);
        cx.notify();
    }

    pub(super) fn request_local_graph_filter(
        &mut self,
        id: i64,
        exclude: bool,
        cx: &mut Context<Self>,
    ) {
        if self.inspector_only {
            cx.emit(LocalGraphFilter { id, exclude });
        } else {
            self.show_tag_sidebar = true;
            self.set_tag_filter(id, exclude, cx);
        }
    }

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
            filter_width: Some(self.filter_split.width()),
            include_subfolders: self.include_subfolders,
            media_filter: self.media_filter,
            thumbnail_size: Some(self.thumbnail_size),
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
        self.filter_history.clear();
        self.closed_tags = state.closed_tags.iter().copied().collect();
        self.show_tag_sidebar = state.show_tag_sidebar;
        self.include_subfolders = state.include_subfolders;
        self.media_filter = state.media_filter & 7;
        self.thumbnail_size = state.thumbnail_size.filter(|v| v.is_finite()).unwrap_or(68.).clamp(48., 256.);
        self.thumbnail_slider.update(cx, |slider, cx| slider.set_value(self.thumbnail_size, window, cx));
        self.filter_split.restore(state.filter_width);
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
    fn filter_state(&self) -> super::filter_history::FilterState {
        super::filter_history::FilterState::new(&self.filter, &self.excluded_tags)
    }

    fn record_filter_change(&mut self, before: super::filter_history::FilterState) {
        self.filter_history.record(before, &self.filter, &self.excluded_tags);
    }

    pub(crate) fn filter_history(&mut self, undo: bool, cx: &mut Context<Self>) {
        let current = self.filter_state();
        let state = if undo { self.filter_history.undo(current) } else { self.filter_history.redo(current) };
        if let Some(state) = state {
            self.filter = state.included;
            self.excluded_tags = state.excluded;
            self.showing_missing = false;
            if self.related_only && self.filter.is_empty() && self.excluded_tags.is_empty() {
                cx.emit(RelatedFiltersCleared);
            }
            self.refresh(cx);
        }
    }

    pub(crate) fn set_tag_filter(&mut self, id: i64, exclude: bool, cx: &mut Context<Self>) {
        if (exclude && self.excluded_tags.contains(&id)) || (!exclude && self.filter.contains(&id)) { return; }
        let before = self.filter_state();
        self.filter.retain(|tag| *tag != id);
        self.excluded_tags.retain(|tag| *tag != id);
        if exclude {
            self.excluded_tags.push(id);
        } else {
            self.filter.push(id);
        }
        self.record_filter_change(before);
        self.showing_missing = false;
        self.refresh(cx);
    }
    pub(crate) fn clear_tag_filter(&mut self, id: i64, cx: &mut Context<Self>) {
        let before = self.filter_state();
        self.filter.retain(|tag| *tag != id);
        self.excluded_tags.retain(|tag| *tag != id);
        self.record_filter_change(before);
        if self.related_only && self.filter.is_empty() && self.excluded_tags.is_empty() {
            cx.emit(RelatedFiltersCleared);
        }
        self.refresh(cx);
    }
    fn clear_all_tag_filters(&mut self, cx: &mut Context<Self>) {
        let before = self.filter_state();
        self.filter.clear();
        self.excluded_tags.clear();
        self.record_filter_change(before);
        if self.related_only {
            cx.emit(RelatedFiltersCleared);
        }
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
        let core = self.core.clone();
        let nodes = self.tag_tree.clone();
        let drag_tag = self.last_db.clone().map(|db| DragLibraryTag {
            id,
            name: node.tag.name.clone(),
            color: node.tag.color.clone(),
            db,
            cursor_offset: point(px(0.), px(0.)),
        });
        let drop_tag = drag_tag.clone();
        div()
            .id(("sidebar-tag-row", id as u64))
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
            .when(self.is_filtered(id), |row| {
                row.bg(cx.theme().sidebar_accent)
            })
            .child(super::tag_tree_label(
                &name,
                node.tag.color.as_deref(),
                node.has_children.then_some(expanded),
                ("sidebar-tag-toggle", id as u64),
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
            .when_some(drag_tag, |row, tag| {
                row.on_drag(tag, |tag, cursor_offset, _, cx| {
                    cx.new(|_| DragLibraryTag { cursor_offset, ..tag.clone() })
                })
            })
            .when_some(drop_tag, |row, tag| {
                row.drag_over::<DragFiles>(|style, _, _, cx| style.bg(cx.theme().sidebar_accent))
                    .on_drop(cx.listener(move |page, files: &DragFiles, window, cx| {
                        cx.stop_propagation();
                        if files.db == tag.db {
                            page.apply_dropped_tag(&tag, &files.paths, window, cx);
                        }
                    }))
            })
            .on_click(cx.listener(move |page, _, _, cx| page.select_sidebar_tag(id, cx)))
            .context_menu(move |menu, _, _| {
                let include = menu_target.clone();
                let exclude = menu_target.clone();
                let clear = menu_target.clone();
                let created = menu_target.clone();
                let collapse = menu_target.clone();
                let expand = menu_target.clone();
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
                .separator()
                .item(PopupMenuItem::new("Edit tag").on_click(move |_, window, cx| {
                    if let Some(root) = crate::app::app_entity(window, cx) {
                        root.update(cx, |root, cx| root.edit_tag(id, window, cx));
                    }
                }))
                .item(PopupMenuItem::new("Add child tag…").on_click({
                    let core = core.clone();
                    let nodes = nodes.clone();
                    move |_, window, cx| {
                        if let Some(core) = core.clone() {
                            let created = created.clone();
                            super::tags::CreateTag::open(
                                core, nodes.clone(), Some(id), String::new(),
                                move |_, _, cx| {
                                    let _ = created.update(cx, |page, cx| {
                                        page.refresh_tag_metadata(cx);
                                        page.refresh(cx);
                                    });
                                },
                                window, cx,
                            );
                        }
                    }
                }))
                .separator()
                .item(PopupMenuItem::new("Collapse all").on_click(move |_, _, cx| {
                    let _ = collapse.update(cx, |page, cx| {
                        page.closed_tags = page.tag_tree.iter()
                            .filter(|node| node.has_children).map(|node| node.tag.id).collect();
                        cx.notify();
                    });
                }))
                .item(PopupMenuItem::new("Expand all").on_click(move |_, _, cx| {
                    let _ = expand.update(cx, |page, cx| {
                        page.closed_tags.clear();
                        cx.notify();
                    });
                }))
            })
    }

    fn render_tag_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("browser-tag-sidebar")
            .w_full()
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
                    .h(px(40.))
                    .child(super::tag_section_label("Tag Filters"))
                    .child(
                        div().flex().items_center().gap_1()
                        .child(Button::new("undo-browser-filter").ghost().small().icon(IconName::Undo2)
                            .tooltip("Undo tag filter").accessibility_label("Undo tag filter")
                            .disabled(!self.filter_history.can_undo())
                            .on_click(cx.listener(|page, _, _, cx| page.filter_history(true, cx))))
                        .child(Button::new("redo-browser-filter").ghost().small().icon(IconName::Redo2)
                            .tooltip("Redo tag filter").accessibility_label("Redo tag filter")
                            .disabled(!self.filter_history.can_redo())
                            .on_click(cx.listener(|page, _, _, cx| page.filter_history(false, cx))))
                        .child(
                        Button::new("clear-browser-tag-filters")
                            .ghost()
                            .compact()
                            .small()
                            .icon(Icon::default().path("icons/filter-clear.svg"))
                            .accessibility_label("Clear tag filters")
                            .tooltip("Clear tag filters")
                            .disabled(self.filter.is_empty() && self.excluded_tags.is_empty())
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.clear_all_tag_filters(cx);
                            }))),
                    ),
            )
            .child(super::tag_tree_scroll(
                "browser-tag-tree-scroll",
                &self.tag_scroll,
                super::visible_tag_tree(self.tag_tree.clone(), &self.closed_tags)
                    .into_iter()
                    .map(|(node, expanded)| {
                        self.tag_sidebar_row(node, expanded, cx).into_any_element()
                    })
                    .collect(),
            ))
    }
    pub(super) fn open_tag_files(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.filter_state();
        if self.current.is_some() {
            self.back.push(self.current.take());
        }
        self.forward.clear();
        self.filter = vec![id];
        self.excluded_tags.clear();
        if !self.related_only { self.record_filter_change(before); }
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
        let right = if self.loading {
            "Loading…".into()
        } else if self.showing_missing {
            format!("{} missing", self.missing.len())
        } else {
            String::new()
        };
        (left, right)
    }
    pub(crate) fn pending_thumbnails(&self) -> u64 {
        self.pending_images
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
    fn set_bookmark(&mut self, path: &Path, value: bool, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            self.error = crate::bookmarks::set(core, path, value, cx).err().map(|e| e.to_string());
            cx.notify();
        }
    }

    fn open_move_files(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        let Some(files) = self.drag_files(path).map(|files| files.paths.as_ref().clone()) else { return };
        let target = cx.entity().downgrade();
        let picker = match super::move_files::MoveFiles::new(target, &core, files) {
            Ok(picker) => cx.new(|_| picker),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        window.open_sheet(cx, move |sheet, _, _| sheet.title("Move Files").size(px(440.)).child(picker.clone()));
    }

    fn confirm_trash_files(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let Some(files) = self.drag_files(path).map(|files| files.paths.as_ref().clone()) else { return };
        let library = match core.active_db_path() {
            Ok(library) => library,
            Err(error) => { self.error = Some(error.to_string()); cx.notify(); return; }
        };
        let target = cx.entity().downgrade();
        let count = files.len();
        let description = if count == 1 {
            let name = Path::new(&files[0]).file_name().and_then(|s| s.to_str()).unwrap_or(&files[0]);
            format!("Move \"{name}\" to Trash?")
        } else {
            format!("Move {count} selected files to Trash?")
        };
        window.open_dialog(cx, move |dialog, _, cx| {
            let target = target.clone();
            let files = files.clone();
            let library = library.clone();
            dialog.title("Move to Trash").centered().child(
                div().flex().flex_col().gap_3()
                    .child(description.clone())
                    .child(div().text_color(cx.theme().muted_foreground)
                        .child("Files will be moved to the system Trash. Tags are retained for relinking if restored."))
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("cancel-trash-files").label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("confirm-trash-files").danger().label("Move to Trash")
                            .on_click(move |_, window, cx| {
                                let files = files.clone();
                                let library = library.clone();
                                let _ = target.update(cx, |page, cx| page.trash_files(library, files, cx));
                                window.close_dialog(cx);
                            }))),
            )
        });
    }

    fn trash_files(&mut self, library: PathBuf, files: Vec<String>, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        let task = cx.background_executor().spawn(async move {
            let mut moved = 0;
            for file in files {
                if let Err(error) = core.trash_file(&library, &file) {
                    return Err(format!("Moved {moved} file(s) to Trash. Could not move {file}: {error}"));
                }
                moved += 1;
            }
            Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                page.selected.clear();
                page.refresh(cx);
                page.error = result.err();
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn move_files_to(
        &mut self, library: PathBuf, files: Vec<String>, directory: PathBuf, cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else { return };
        let task = cx.background_executor().spawn(async move {
            let destination = directory.to_string_lossy().into_owned();
            let mut moved = 0;
            for file in files {
                if Path::new(&file).parent() == Some(directory.as_path()) { continue; }
                if let Err(error) = core.move_file(&library, &file, &destination) {
                    return Err(format!("Moved {moved} file(s). Could not move {}: {error}", file));
                }
                moved += 1;
            }
            Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |page, cx| {
                page.refresh(cx);
                page.error = result.err();
                cx.notify();
            });
        }).detach();
    }
    pub(super) fn request_file_tab(&mut self, path: String, cx: &mut Context<Self>) {
        cx.emit(OpenFileInTab(path));
    }
    pub(super) fn focus_files(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.file_focus, cx);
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

    pub(crate) fn new_related(core: Option<Arc<MagnetCore>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self::with_mode(core, window, cx, false);
        page.related_only = true;
        page.show_tag_sidebar = false;
        page.view = BrowserView::Icons;
        page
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
        let view = core
            .as_ref()
            .and_then(|core| core.get_settings().ok())
            .map(|settings| BrowserView::from_setting(&settings.default_browser_view))
            .unwrap_or(BrowserView::List);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search file names"));
        let thumbnail_slider = cx.new(|_| SliderState::new().min(48.).max(256.).step(4.).default_value(68.));
        let initial_depth = super::local_graph_depth(cx);
        let depth_slider = cx.new(|_| SliderState::new().min(1.).max(3.).step(1.)
            .default_value(initial_depth as f32));
        let depth_slider_subscription = cx.subscribe(&depth_slider, |page: &mut Self, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                let depth = (value.end().round() as u32).clamp(1, 3);
                if depth != super::local_graph_depth(cx) {
                    page.set_local_graph_depth(depth, cx);
                }
            }
        });
        let thumbnail_subscription = cx.subscribe(&thumbnail_slider, |page: &mut Self, _, event: &SliderEvent, cx| {
            if let SliderEvent::Change(value) = event {
                page.thumbnail_size = value.end();
                cx.notify();
            }
        });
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
        let depth_subscription = cx.observe_global::<super::LocalGraphDepth>(|page: &mut Self, cx| {
            page.graph_generation += 1;
            page.graph_loading = false;
            page.reload_local_graph(cx);
            cx.notify();
        });
        let bookmarks_subscription = crate::bookmarks::observe(cx, |_: &mut Self, cx| cx.notify());
        let mut page = Self {
            core,
            inspector_only,
            related_only: false,
            current: None,
            last_root: None,
            last_db: None,
            back: vec![],
            forward: vec![],
            entries: vec![],
            selected: vec![],
            selected_paths: HashSet::new(),
            selected_drag_files: Arc::new(Vec::new()),
            directory_paths: HashSet::new(),
            pending_selection: None,
            restored_selection: Vec::new(),
            selection_scope: None,
            selection_anchor: None,
            keyboard_cursor: None,
            file_focus: cx.focus_handle(),
            gallery_scroll: gpui_kit::base::VirtualListScrollHandle::new(),
            tag_scroll: ScrollHandle::new(),
            list_scroll: UniformListScrollHandle::new(),
            icons_scroll: UniformListScrollHandle::new(),
            icon_columns: 1,
            preview: None,
            media_thumbnails: Default::default(),
            visible_thumbnails: Vec::new(),
            video_player: None,
            video_error: None,
            file_tags: vec![],
            file_tag_counts: BTreeMap::new(),
            suggestions: vec![],
            tags: vec![],
            tag_tree: vec![],
            filter: vec![],
            excluded_tags: vec![],
            filter_history: Default::default(),
            closed_tags: HashSet::new(),
            show_tag_sidebar: true,
            include_subfolders: false,
            media_filter: 0,
            thumbnail_size: 68.,
            thumbnail_slider,
            _thumbnail_subscription: thumbnail_subscription,
            filter_split: crate::filter_split::FilterSplit::new(220.),
            narrow_sidebar_open: false,
            search,
            _search_subscription: search_subscription,
            path_input,
            _path_subscription: path_subscription,
            editing_path: false,
            crumb_menu: None,
            crumb_hover_generation: 0,
            crumb_folders: Vec::new(),
            crumb_scroll: ScrollHandle::new(),
            crumb_center_pending: false,
            path_error: None,
            query: String::new(),
            error: None,
            scan: None,
            scan_error: None,
            scan_blink: true,
            pending_images: 0,
            thumbnail_revision: (0, 0),
            thumbnail_reload: 0,
            refresh_generation: 0,
            refresh_token: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            scan_polling: false,
            detail_generation: 0,
            local_graph: None,
            graph_positions: vec![],
            graph_viewport_side: px(0.),
            graph_loading: false,
            graph_focus: None,
            graph_snapshot: false,
            graph_generation: 0,
            graph_monitor: None,
            _depth_subscription: depth_subscription,
            depth_slider,
            _depth_slider_subscription: depth_slider_subscription,
            _bookmarks_subscription: bookmarks_subscription,
            local_click_generation: 0,
            graph_error: None,
            loading: false,
            missing: Vec::new(),
            showing_missing: false,
            missing_db: None,
            view,
            expanded_missing: None,
            relink_plan: None,
        };
        if inspector_only {
            return page;
        }
        page.refresh(cx);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let mut tick = 0u32;
            loop {
                executor.timer(std::time::Duration::from_millis(500)).await;
                tick = tick.wrapping_add(1);
                if this
                    .update(cx, |this, cx| {
                        if this.scan.as_ref().is_some_and(|scan| scan.status.is_active()) {
                            this.scan_blink = !this.scan_blink;
                            cx.notify();
                        } else {
                            this.scan_blink = true;
                        }
                        if tick % 2 == 0 {
                            this.poll_scan(cx);
                            this.poll_local_graph(cx);
                        }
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
        let library_changed = root != self.last_root || self.last_db.as_ref() != Some(&db);
        if library_changed {
            self.last_db = Some(db.clone());
            self.last_root = root.clone();
            self.current = None;
            self.back.clear();
            self.forward.clear();
            self.filter.clear();
            self.excluded_tags.clear();
            self.filter_history.clear();
            self.closed_tags.clear();
            self.showing_missing = false;
            self.missing.clear();
            self.scan = None;
            self.scan_error = None;
        }
        if self.showing_missing {
            self.missing = core.missing_files().unwrap_or_default();
        }
        self.refresh_generation += 1;
        self.visible_thumbnails.clear();
        self.detail_generation += 1;
        let generation = self.refresh_generation;
        self.refresh_token.store(generation, std::sync::atomic::Ordering::Relaxed);
        let token = self.refresh_token.clone();
        let scope = BrowserScope {
            db,
            root: root.clone(),
            location: self.current.clone(),
            query: self.query.clone(),
            included: self.filter.clone(),
            excluded: self.excluded_tags.clone(),
            include_subfolders: self.include_subfolders,
            media_filter: self.media_filter,
        };
        if self.selection_scope.as_ref() != Some(&scope) {
            self.selected.clear();
            self.selected_paths.clear();
            self.selected_drag_files = Arc::new(Vec::new());
            self.pending_selection = None;
            self.restored_selection.clear();
            self.selection_anchor = None;
            self.keyboard_cursor = None;
            self.selection_scope = Some(scope);
        }
        self.graph_generation += 1;
        self.local_graph = None;
        self.graph_positions.clear();
        self.graph_loading = false;
        self.graph_focus = None;
        self.graph_snapshot = false;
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
        let include_subfolders = self.include_subfolders;
        let media_filter = self.media_filter;
        let task = cx.background_executor().spawn(async move { blocking::unblock(move || {
            if token.load(std::sync::atomic::Ordering::Relaxed) != generation {
                return Ok((Vec::new(), Vec::new(), Vec::new(), Default::default()));
            }
            if library_changed { core.ensure_initial_scan()?; }
            let tree = core.build_tag_tree()?;
            if token.load(std::sync::atomic::Ordering::Relaxed) != generation {
                return Ok((Vec::new(), Vec::new(), Vec::new(), Default::default()));
            }
            let tags: Vec<_> = tree.iter().map(|node| node.tag.clone()).collect();
            let mut entries = if root.is_none() {
                Vec::new()
            } else if include_subfolders {
                core.browse_subfolders(
                    path.as_deref(), Some(&query), &filter, &excluded, TagFilterMode::And,
                )?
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
            if media_filter != 0 {
                let settings = core.get_settings()?;
                let images = magnet_core::models::settings::extension_set(&settings.image_extensions);
                let videos = magnet_core::models::settings::extension_set(&settings.video_extensions);
                entries.retain(|entry| {
                    if entry.kind == FileKind::Directory { return true; }
                    let extension = Path::new(&entry.name).extension().and_then(|ext| ext.to_str())
                        .unwrap_or_default().to_ascii_lowercase();
                    let kind = if images.contains(&extension) { 1 } else if videos.contains(&extension) { 2 } else { 4 };
                    media_filter & kind != 0
                });
            }
            let media_thumbnails = Default::default();
            Ok::<_, magnet_core::error::CoreError>((tags, tree, entries, media_thumbnails))
        }).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.refresh_generation != generation {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((tags, tree, entries, media_thumbnails)) => {
                        this.tags = tags;
                        this.tag_tree = tree;
                        this.directory_paths = entries.iter()
                            .filter(|entry| entry.kind == FileKind::Directory)
                            .map(|entry| entry.path.clone())
                            .collect();
                        this.entries = entries;
                        this.media_thumbnails = media_thumbnails;
                        let entry_paths: HashSet<&str> =
                            this.entries.iter().map(|entry| entry.path.as_str()).collect();
                        this.selected.retain(|path| entry_paths.contains(path.as_str()));
                        if let Some(path) = this.pending_selection.take()
                            && this.entries.iter().any(|entry| entry.path == path)
                        {
                            this.selected = vec![path];
                            this.selection_anchor = this.selected.first().cloned();
                            this.keyboard_cursor = this.selected.last().cloned();
                            if let Some(index) = this.selected.first().and_then(|path| {
                                this.entries.iter().position(|entry| &entry.path == path)
                            }) {
                                match this.view {
                                    BrowserView::List => this.list_scroll.scroll_to_item(index, ScrollStrategy::Nearest),
                                    BrowserView::Icons => this.icons_scroll.scroll_to_item(
                                        index / this.icon_columns, ScrollStrategy::Nearest,
                                    ),
                                    BrowserView::Gallery => {}
                                }
                            }
                        }
                        if !this.restored_selection.is_empty() {
                            let paths = std::mem::take(&mut this.restored_selection);
                            this.selected = paths
                                .into_iter()
                                .filter(|path| entry_paths.contains(path.as_str()))
                                .collect();
                            this.selection_anchor = this.selected.first().cloned();
                            this.keyboard_cursor = this.selected.last().cloned();
                        }
                        if !this.selected.is_empty() {
                            this.scroll_gallery_to_selection();
                            this.update_detail(cx);
                        } else {
                            this.selected_paths.clear();
                            this.selected_drag_files = Arc::new(Vec::new());
                            this.stop_video();
                        }
                    }
                    Err(e) => {
                        this.entries.clear();
                        this.directory_paths.clear();
                        this.selected_paths.clear();
                        this.selected_drag_files = Arc::new(Vec::new());
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn reload_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else { return };
        let entries: Vec<_> = self.visible_thumbnails.iter().map(|path| FileEntry {
            name: String::new(), path: path.clone(), kind: FileKind::File,
            size: None, modified_unix_secs: None,
        }).collect();
        let generation = self.refresh_generation;
        self.thumbnail_reload += 1;
        let reload = self.thumbnail_reload;
        let task = cx.background_executor().spawn(async move {
            blocking::unblock(move || core.media_thumbnails(&entries)).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.refresh_generation != generation || this.thumbnail_reload != reload { return; }
                if let Ok(thumbnails) = result {
                    if let Some(preview) = &mut this.preview
                        && let Some(path) = thumbnails.get(&preview.path)
                    {
                        preview.thumbnail_path = Some(path.to_string_lossy().into_owned());
                    }
                    this.media_thumbnails.extend(thumbnails);
                    cx.notify();
                }
            });
        }).detach();
    }

    fn poll_scan(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.scan_polling { return; }
        let Ok(db) = core.active_db_path() else { return };
        self.scan_polling = true;
        // SQLite may wait for a writer, especially on a portable library.
        // Never perform these reads on the window thread.
        let source = core.clone();
        let task = cx.background_executor().spawn(async move {
            blocking::unblock(move || (source.thumbnail_activity(), source.latest_scan())).await
        });
        cx.spawn(async move |this, cx| {
            let (activity, scan) = task.await;
            let _ = this.update(cx, |this, cx| {
                this.scan_polling = false;
                if core.active_db_path().ok().as_ref() != Some(&db) { return; }
                if let Ok((count, completed, latest)) = activity {
                    if (completed, latest) != this.thumbnail_revision {
                        this.thumbnail_revision = (completed, latest);
                        this.reload_thumbnails(cx);
                    }
                    if count != this.pending_images {
                        this.pending_images = count;
                        cx.notify();
                    }
                }
                match scan {
                    Ok(scan) => {
                        let finished = scan.as_ref().is_some_and(|new| !new.status.is_active()
                            && this.scan.as_ref().is_none_or(|old| old.id != new.id || old.status.is_active()));
                        if this.scan != scan {
                            this.scan = scan;
                            if finished { this.refresh(cx); }
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        let error = Some(error.to_string());
                        if this.scan_error != error { this.scan_error = error; cx.notify(); }
                    }
                }
            });
        }).detach();
    }

    pub(crate) fn scan_controls(&self) -> (bool, bool) {
        (
            self.last_root.is_some(),
            self.scan.as_ref().is_some_and(|s| s.status.is_active()),
        )
    }

    pub(crate) fn scan_indicator(&self) -> (bool, bool, bool, Option<String>) {
        let active = self.scan.as_ref().is_some_and(|scan| scan.status.is_active());
        let failed = self.scan.as_ref().is_some_and(|scan| scan.status == magnet_core::jobs::ScanStatus::Failed);
        let error = self.scan_error.clone().or_else(|| {
            failed.then(|| self.scan.as_ref().and_then(|scan| scan.error_message.clone())
                .unwrap_or_else(|| "Scan failed".into()))
        });
        (active, failed || self.scan_error.is_some(), self.scan_blink, error)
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
        self.crumb_menu = None;
        self.crumb_hover_generation += 1;
        if self.current != path {
            self.back.push(self.current.clone());
            self.current = path;
            self.forward.clear();
            self.refresh(cx);
        }
    }

    fn hover_crumb(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        self.crumb_hover_generation += 1;
        let generation = self.crumb_hover_generation;
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            timer
                .timer(std::time::Duration::from_millis(if index.is_some() {
                    350
                } else {
                    250
                }))
                .await;
            let _ = this.update(cx, |page, cx| {
                if page.crumb_hover_generation != generation {
                    return;
                }
                let Some(index) = index else {
                    page.crumb_menu = None;
                    cx.notify();
                    return;
                };
                if page.crumb_menu == Some(index) {
                    return;
                }
                let Some((_, path)) = page.path_crumbs().get(index).cloned() else {
                    return;
                };
                let Some(core) = page.core.clone() else {
                    return;
                };
                // The root offers its children; other crumbs offer folders with the same parent.
                let parent = path
                    .as_deref()
                    .and_then(|path| Path::new(path).parent())
                    .filter(|parent| Some(*parent) != page.last_root.as_deref())
                    .map(|parent| parent.to_string_lossy().into_owned());
                page.crumb_menu = Some(index);
                page.crumb_folders.clear();
                page.crumb_scroll = ScrollHandle::new();
                page.crumb_center_pending = false;
                cx.notify();
                let task = cx.background_executor().spawn(async move {
                    core.browse_directory(parent.as_deref(), None, &[], TagFilterMode::And)
                });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |page, cx| {
                        if page.crumb_menu == Some(index) {
                            page.crumb_folders = result
                                .unwrap_or_default()
                                .into_iter()
                                .filter(|entry| entry.kind == FileKind::Directory)
                                .collect();
                            page.crumb_center_pending = page.crumb_folders.iter().any(|folder| {
                                path.as_ref().is_some_and(|path| *path == folder.path)
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            });
        })
        .detach();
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
                        let hover = cx.entity().downgrade();
                        let menu = cx.entity().downgrade();
                        let dismiss = cx.entity().downgrade();
                        let folders = self.crumb_folders.clone();
                        let crumb_scroll = self.crumb_scroll.clone();
                        let open = self.crumb_menu == Some(index);
                        let current_path = path.clone();
                        let center_target = cx.entity().downgrade();
                        let center_pending = open && self.crumb_center_pending;
                        div()
                            .id(("browser-crumb-wrap", index))
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .on_hover(move |hovered, _, cx| {
                                let _ = hover.update(cx, |page, cx| {
                                    page.hover_crumb(hovered.then_some(index), cx);
                                });
                            })
                            .when(index > 0, |el| {
                                el.child(div().text_color(muted).px_1().child("›"))
                            })
                            .child(
                                Popover::new(("browser-crumb-menu", index))
                                    .open(open)
                                    .on_open_change(move |open, _, cx| {
                                        if !*open {
                                            let _ = dismiss.update(cx, |page, cx| {
                                                page.crumb_menu = None;
                                                page.crumb_hover_generation += 1;
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .trigger(
                                        Button::new(("browser-crumb", index))
                                            .ghost()
                                            .compact()
                                            .when(index == 0, |button| {
                                                button
                                                    .icon(Icon::default().path("icons/folders.svg"))
                                                    .accessibility_label(format!(
                                                        "Library root: {name}"
                                                    ))
                                                    .tooltip(format!("Library root: {name}"))
                                            })
                                            .when(index != 0, |button| button.label(name.clone()))
                                            .selected(index == last)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.navigate(path.clone(), cx)
                                            })),
                                    )
                                    .content(move |_, window, _| {
                                        let hover_menu = menu.clone();
                                        let max_height = (window.viewport_size().height.as_f32() * 0.8)
                                            .min(720.).max(1.);
                                        div()
                                            .id(("crumb-folder-container", index))
                                            .relative()
                                            .w(px(244.))
                                            .on_hover(move |hovered, _, cx| {
                                                let _ = hover_menu.update(cx, |page, cx| {
                                                    if *hovered {
                                                        page.crumb_hover_generation += 1;
                                                    } else {
                                                        page.hover_crumb(None, cx);
                                                    }
                                                });
                                            })
                                            .child(div()
                                            .id(("crumb-folders", index))
                                            .w_full()
                                            .max_h(px(max_height))
                                            .p_1()
                                            .pr(px(12.))
                                            .gap_0p5()
                                            .overflow_y_scroll()
                                            .track_scroll(&crumb_scroll)
                                            .flex()
                                            .flex_col()
                                            .when(folders.is_empty(), |el| el.child("No folders"))
                                            .children(folders.iter().enumerate().map(
                                                |(folder_index, folder)| {
                                                    let target = menu.clone();
                                                    let folder_path = folder.path.clone();
                                                    Button::new(("crumb-folder", folder_index))
                                                        .ghost()
                                                        .w_full()
                                                        .justify_start()
                                                        .icon(gpui_kit::component::IconName::Folder)
                                                        .label(folder.name.clone())
                                                        .selected(
                                                            current_path.as_ref()
                                                                == Some(&folder.path),
                                                        )
                                                        .on_click(move |_, _, cx| {
                                                            let _ =
                                                                target.update(cx, |page, cx| {
                                                                    page.navigate(
                                                                        Some(folder_path.clone()),
                                                                        cx,
                                                                    );
                                                                });
                                                        })
                                                },
                                            )))
                                            .child(div().absolute().inset_0().child(
                                                Scrollbar::vertical(&crumb_scroll)
                                                    .id(("crumb-folder-scrollbar", index))
                                                    .viewport_from_layout()
                                                    .mode(ScrollbarMode::Always),
                                            ))
                                            .when(center_pending, |el| {
                                                let center_target = center_target.clone();
                                                let current_path = current_path.clone();
                                                el.child(
                                                canvas(move |_, window, cx| {
                                                    let target = center_target.clone();
                                                    let current_path = current_path.clone();
                                                    window.defer(cx, move |_, cx| {
                                                        let _ = target.update(cx, |page, cx| {
                                                            if page.crumb_menu != Some(index) || !page.crumb_center_pending { return; }
                                                            let Some(row) = page.crumb_folders.iter().position(|folder| {
                                                                current_path.as_ref() == Some(&folder.path)
                                                            }) else { return; };
                                                            let scroll = &page.crumb_scroll;
                                                            let viewport = scroll.bounds();
                                                            if let Some(bounds) = scroll.bounds_for_item(row) {
                                                                let y = viewport.top() - bounds.top()
                                                                    + (viewport.size.height - bounds.size.height) / 2.;
                                                                let offset = scroll.offset();
                                                                scroll.set_offset(point(offset.x, y.clamp(-scroll.max_offset().y, px(0.))));
                                                                page.crumb_center_pending = false;
                                                                cx.notify();
                                                            }
                                                        });
                                                    });
                                                }, |_, _, _, _| {}).absolute().inset_0()
                                                )
                                            })
                                    }),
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
                let mut selected: HashSet<String> = self.selected.iter().cloned().collect();
                for entry in &self.entries[range] {
                    if selected.insert(entry.path.clone()) {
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
        self.scroll_gallery_to_selection();
        self.update_detail(cx);
    }

    fn scroll_gallery_to_selection(&self) {
        if self.view == BrowserView::Gallery
            && self.selected.len() == 1
            && let Some(index) = self
                .selected
                .first()
                .and_then(|path| self.entries.iter().position(|entry| &entry.path == path))
        {
            self.gallery_scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
    }

    fn gallery_pending_image(&self) -> Option<PathBuf> {
        if self.preview.is_some() || self.selected.len() != 1 {
            return None;
        }
        let path = &self.selected[0];
        if self.directory_paths.contains(path) { return None; }
        let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "ico" | "avif" => Some(path.into()),
            "heic" | "heif" => self.media_thumbnails.get(path).cloned(),
            _ => None,
        }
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
        self.gallery_scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.stop_propagation();
    }

    fn selected_files(&self) -> Vec<String> {
        self.selected
            .iter()
            .filter(|path| !self.directory_paths.contains(path.as_str()))
            .cloned()
            .collect()
    }

    fn update_detail(&mut self, cx: &mut Context<Self>) {
        self.selected_paths = self.selected.iter().cloned().collect();
        if self.video_player.as_ref().is_some_and(|(path, _, _)| self.selected.len() != 1 || self.selected[0] != *path) {
            self.stop_video();
        }
        self.video_error = None;
        let files = self.selected_files();
        self.selected_drag_files = Arc::new(files.clone());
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
        if files.is_empty() {
            cx.notify();
            return;
        }
        let selected = files;
        let preview_core = core.clone();
        let preview_path = (selected.len() == 1).then(|| selected[0].clone());
        let preview_task = cx.background_executor().spawn(async move {
            blocking::unblock(move || preview_path.map(|path| preview_core.get_file_preview(&path)).transpose()).await
        });
        cx.spawn(async move |this, cx| {
            let preview = match preview_task.await {
                Ok(preview) => preview,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.detail_generation == generation {
                            this.error = Some(error.to_string());
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            if !matches!(this.update(cx, |this, cx| {
                if this.detail_generation != generation { return false; }
                this.preview = preview.clone();
                cx.notify();
                true
            }), Ok(true)) { return; }
            // Tag suggestions can be expensive. Publish the preview before loading them.
            let task = cx.background_executor().spawn(async move { blocking::unblock(move || {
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
            let limit = core.get_settings()?.suggestions_max_count as usize;
            let suggestions = if selected.is_empty() || limit == 0 {
                Vec::new()
            } else {
                core.suggest_tags("", &contexts, &excluded, limit)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|s| s.tag)
                    .collect()
            };
            Ok::<_, magnet_core::error::CoreError>((tags, suggestions))
            }).await });
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.detail_generation != generation {
                    return;
                }
                match result {
                    Ok((tags, suggestions)) => {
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
        self.local_click_generation += 1;
        self.graph_generation += 1;
        self.graph_focus = path;
        self.graph_snapshot = false;
        self.local_graph = None;
        self.graph_positions.clear();
        self.graph_loading = false;
        self.graph_error = None;
        self.reload_local_graph(cx);
        cx.notify();
    }

    pub(crate) fn inspect_graph_node(&mut self, path: Option<String>, graph: GraphData, tags: Vec<Tag>, cx: &mut Context<Self>) {
        self.inspect_file(path, cx);
        self.graph_generation += 1;
        self.graph_loading = false;
        self.graph_snapshot = true;
        self.tags = tags;
        self.graph_positions = super::local_graph::positions(&graph);
        self.local_graph = Some(graph);
        cx.notify();
    }

    fn set_local_graph_depth(&mut self, depth: u32, cx: &mut Context<Self>) {
        let Some(core) = &self.core else { return };
        let result = (|| {
            let mut settings = core.get_settings()?;
            settings.local_graph_depth = depth;
            core.update_settings(&settings)
        })();
        match result {
            Ok(_) => {
                super::set_local_graph_depth(depth, cx);
                self.graph_error = None;
            }
            Err(error) => self.graph_error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn local_graph_file_click(
        &mut self,
        path: String,
        clicks: usize,
        refocus: bool,
        cx: &mut Context<Self>,
    ) {
        self.local_click_generation += 1;
        let generation = self.local_click_generation;
        if clicks == 2 {
            if let Some(core) = &self.core {
                self.error = core.open_in_default_app(&path).err().map(|e| e.to_string());
                cx.notify();
            }
        } else if clicks == 1 && refocus {
            // Keep the node in place until a possible second click arrives.
            let timer = cx
                .background_executor()
                .timer(std::time::Duration::from_millis(500));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |this, cx| {
                    if this.local_click_generation == generation {
                        this.focus_local_graph(Some(path), cx);
                    }
                });
            })
            .detach();
        }
    }

    fn poll_local_graph(&mut self, cx: &mut Context<Self>) {
        if self.graph_snapshot || self.graph_focus.is_none() {
            return;
        }
        let Some(path) = self.core.as_ref().and_then(|core| core.active_db_path().ok()) else { return };
        let changed = match &mut self.graph_monitor {
            Some((current, monitor)) if *current == path => monitor.changed().unwrap_or(false),
            _ => {
                self.graph_monitor = magnet_core::services::graph::GraphChangeMonitor::open(&path)
                    .ok().map(|monitor| (path, monitor));
                true
            }
        };
        if changed {
            self.reload_local_graph(cx);
        }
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
        if window.has_active_sheet(cx) {
            return;
        }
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
        let picker = cx.new(|cx| {
            super::tag_picker::TagPicker::new(target, self.core.clone(), paths, tags, window, cx)
        });
        let search_focus = picker.read(cx).search_focus(cx);
        window.open_sheet(cx, move |sheet, _, _| {
            sheet
                .title("Apply Tags")
                .size(px(440.))
                .child(picker.clone())
        });
        window.focus(&search_focus, cx);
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

    pub(super) fn apply_tag_changes(
        &mut self,
        paths: &[String],
        additions: &[String],
        removals: &[i64],
        cx: &mut Context<Self>,
    ) -> magnet_core::error::CoreResult<()> {
        let Some(core) = self.core.clone() else {
            return Err(magnet_core::error::CoreError::OperationBlocked(
                "Library is unavailable".into(),
            ));
        };
        let result = (|| {
            if !additions.is_empty() {
                core.add_tags_to_files(paths, additions)?;
            }
            for id in removals {
                core.remove_tag_from_files(paths, *id)?;
            }
            Ok(())
        })();
        // Refresh even if a later change failed after an earlier one succeeded.
        if let Ok(tree) = core.build_tag_tree() {
            self.tags = tree.iter().map(|node| node.tag.clone()).collect();
            self.tag_tree = tree;
        }
        self.update_detail(cx);
        self.error = result.as_ref().err().map(|error: &magnet_core::error::CoreError| error.to_string());
        result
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

    fn apply_partial_tag(
        &mut self, paths: &[String], name: &str, remember: bool, cx: &mut Context<Self>,
    ) -> bool {
        if let Err(error) = self.apply_tags(paths, &[name.to_owned()], cx) {
            self.error = Some(error.to_string());
            cx.notify();
            return false;
        }
        if remember && let Some(core) = &self.core {
            let saved = core.get_settings().and_then(|mut settings| {
                settings.confirm_partial_tag_apply = false;
                core.update_settings(&settings).map(|_| ())
            });
            if let Err(error) = saved {
                self.error = Some(format!("Could not save confirmation preference: {error}"));
            }
        }
        cx.notify();
        true
    }

    fn confirm_apply_tag(&mut self, tag: Tag, window: &mut Window, cx: &mut Context<Self>) {
        let paths = self.selected_files();
        if self.core.as_ref().and_then(|core| core.get_settings().ok())
            .is_some_and(|settings| !settings.confirm_partial_tag_apply)
        {
            self.apply_partial_tag(&paths, &tag.name, false, cx);
            return;
        }
        let count = self.file_tag_counts.get(&tag.id).copied().unwrap_or(0);
        let target = cx.entity().downgrade();
        let name = tag.name;
        let message = format!(
            "Apply \"{name}\" to all {} selected files? It is currently on {count}.",
            paths.len()
        );
        let remember = std::rc::Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            let paths = paths.clone();
            let name = name.clone();
            let remember_change = remember.clone();
            let remember_apply = remember.clone();
            dialog.title("Apply tag to selection").child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(message.clone())
                    .child(
                        Checkbox::new("remember-apply-tag")
                            .label("Don't ask again")
                            .checked(remember.get())
                            .on_change(move |checked: &bool, window, _| {
                                remember_change.set(*checked);
                                window.refresh();
                            }),
                    )
                    .child(div().flex().justify_end().gap_2()
                        .child(Button::new("cancel-apply-tag").label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)))
                        .child(Button::new("confirm-apply-tag").primary().label("Apply")
                            .on_click(move |_, window, cx| {
                                if matches!(target.update(cx, |page, cx|
                                    page.apply_partial_tag(&paths, &name, remember_apply.get(), cx)), Ok(true)) {
                                    window.close_dialog(cx);
                                }
                            }))),
            )
        });
    }

    fn toggle_filter(&mut self, id: i64, cx: &mut Context<Self>) {
        let before = self.filter_state();
        self.excluded_tags.retain(|v| *v != id);
        if self.filter.contains(&id) {
            self.filter.retain(|v| *v != id);
        } else {
            self.filter.push(id);
        }
        self.record_filter_change(before);
        self.refresh(cx);
    }
}

fn local_graph_options(slider: Entity<SliderState>) -> impl IntoElement {
    use gpui_kit::component::tooltip::Tooltip;
    let sync_slider = slider.clone();
    div().flex().justify_end().child(
        Popover::new("local-graph-options")
            .trigger(Button::new("local-graph-options-button").ghost().icon(IconName::Settings)
                .accessibility_label("Local Graph options").tooltip("Local Graph options"))
            .on_open_change(move |open, window, cx| {
                if *open {
                    let depth = super::local_graph_depth(cx);
                    sync_slider.update(cx, |slider, cx| slider.set_value(depth as f32, window, cx));
                }
            })
            .content(move |_, _, _| {
                div().w(px(220.)).p_3().flex().flex_col().gap_2()
                    .child(div().id("link-depth-help")
                        .tooltip(|window, cx| Tooltip::new(
                            "Maximum number of links from the selected file."
                        ).build(window, cx))
                        .child(Label::new("Link Depth")))
                    .child(Slider::new(&slider).accessibility_label("Link Depth"))
                    .child(div().flex().justify_between().text_xs().child("1").child("2").child("3"))
            }),
    )
}

fn media_filter_control(page: WeakEntity<BrowserPage>, active: u8) -> impl IntoElement {
    Popover::new("browser-media-filter")
        .trigger(Button::new("browser-media-filter-button").ghost()
            .icon(Icon::default().path("icons/filter.svg")).selected(active != 0)
            .accessibility_label("File Type Filters").tooltip("File Type Filters"))
        .content(move |_, _, cx| {
            let active = page.upgrade().map(|p| p.read(cx).media_filter).unwrap_or(0);
            let reset = page.clone();
            div().w(px(190.)).p_3().flex().flex_col().gap_2()
                .child(Label::new("File Type Filters"))
                .child(Button::new("all-media").ghost().label("All Files").selected(active == 0)
                    .on_click(move |_, _, cx| {
                        if let Some(page) = reset.upgrade() {
                            page.update(cx, |page, cx| { page.media_filter = 0; page.refresh(cx); });
                        }
                    }))
                .children([(1u8, "Images"), (2, "Videos"), (4, "Other")].into_iter().map(|(bit, label)| {
                    let target = page.clone();
                    Checkbox::new(("media-type", bit as u64)).checked(active & bit != 0)
                        .label(label).on_change(move |checked, _, cx| {
                            if let Some(page) = target.upgrade() {
                                page.update(cx, |page, cx| {
                                    if *checked { page.media_filter |= bit; } else { page.media_filter &= !bit; }
                                    page.refresh(cx);
                                });
                            }
                        })
                }))
        })
}

fn video_time(seconds: f64) -> String {
    let seconds = seconds.max(0.) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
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
    fn request_visible_thumbnails(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let paths: Vec<_> = self.entries.get(range).unwrap_or_default().iter()
            .filter(|entry| entry.kind == FileKind::File)
            .map(|entry| entry.path.clone()).collect();
        if paths == self.visible_thumbnails { return; }
        let page = cx.entity().downgrade();
        let generation = self.refresh_generation;
        cx.defer(move |cx| {
            let _ = page.update(cx, |page, cx| {
                if page.refresh_generation != generation { return; }
                if paths == page.visible_thumbnails { return; }
                if let Some(core) = &page.core {
                    if core.request_thumbnails(paths.clone()).is_ok() {
                        page.visible_thumbnails = paths;
                        page.reload_thumbnails(cx);
                    }
                }
            });
        });
    }

    fn gallery_selection_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected: HashSet<&str> = self.selected.iter().map(String::as_str).collect();
        div()
            .id("gallery-selection-grid")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_wrap()
            .content_start()
            .items_start()
            .gap_2()
            .p_2()
            .children(
                self.entries
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| selected.contains(entry.path.as_str()))
                    .map(|(index, entry)| {
                        let path = entry.path.clone();
                        let directory = entry.kind == FileKind::Directory;
                        let row = div()
                            .id(("gallery-selected", index))
                            .w(px(152.))
                            .flex_shrink_0()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .p_2()
                            .rounded_md()
                            .bg(cx.theme().secondary)
                            .child(if let Some(image) = self.media_thumbnails.get(&entry.path) {
                                img(image.clone()).w_full().h(px(112.)).object_fit(ObjectFit::Contain).into_any_element()
                            } else {
                                div()
                                    .w_full()
                                    .h(px(112.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_3xl()
                                    .child(if directory {
                                        gpui_kit::component::IconName::Folder
                                    } else {
                                        gpui_kit::component::IconName::File
                                    })
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(super::typography(cx).filename as f32))
                                    .child(entry.name.clone()),
                            )
                            .cursor_pointer()
                            .on_click(cx.listener({
                                let path = path.clone();
                                move |this, event: &ClickEvent, window, cx| {
                                window.focus(&this.file_focus, cx);
                                this.select(path.clone(), event.modifiers(), cx);
                                }
                            }));
                        if directory {
                            row
                        } else {
                            let drop_path = path.clone();
                            row.when_some(self.drag_files(&path), |row, files| {
                                row.on_drag(files, |files, cursor_offset, _, cx| {
                                    cx.new(|_| DragFilesPreview { label: files.label.clone(), cursor_offset })
                                })
                            })
                            .drag_over::<DragLibraryTag>(|style, _, _, cx| style.bg(cx.theme().accent))
                            .on_drop(cx.listener(move |page, tag: &DragLibraryTag, window, cx| {
                                cx.stop_propagation();
                                if let Some(files) = page.drag_files(&drop_path) {
                                    page.apply_dropped_tag(tag, &files.paths, window, cx);
                                }
                            }))
                        }
                    }),
            )
    }

    fn render_file_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // List rows have no thumbnails; only the single selection may need a preview.
        let selected = (self.selected.len() == 1).then(|| &self.selected[0])
            .and_then(|path| self.entries.iter().position(|entry| &entry.path == path));
        self.request_visible_thumbnails(selected.map_or(0..0, |i| i..i + 1), cx);
        let scrollbar = self.list_scroll.0.borrow().base_handle.clone();
        let list = uniform_list(
            "browser-file-rows",
            self.entries.len(),
            cx.processor(|page, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|index| {
                    page.entry_button(index, &page.entries[index], false, cx).into_any_element()
                }).collect::<Vec<_>>()
            }),
        ).track_scroll(&self.list_scroll).size_full();
        div().relative().flex_1().min_h_0().min_w_0()
            .child(list)
            .child(div().absolute().inset_0().child(
                Scrollbar::vertical(&scrollbar)
                    .id("browser-file-scrollbar")
                    .viewport_from_layout()
                    .mode(ScrollbarMode::Always),
            ))
    }

    fn render_icon_list(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let columns = self.icon_columns;
        let thumbnail = self.thumbnail_size;
        let target = cx.entity().downgrade();
        let scrollbar = self.icons_scroll.0.borrow().base_handle.clone();
        let list = uniform_list(
            "browser-icon-rows",
            self.entries.len().div_ceil(columns),
            cx.processor(move |page, rows: std::ops::Range<usize>, _, cx| {
                let handle = page.icons_scroll.0.borrow().base_handle.clone();
                let measuring = rows == (0..1) && page.entries.len() > columns
                    && handle.bounds().size.height > px(thumbnail + 28.);
                if !measuring {
                    page.request_visible_thumbnails(
                        (rows.start * columns)..(rows.end * columns).min(page.entries.len()), cx);
                }
                rows.map(|row| {
                    let start = row * columns;
                    let end = (start + columns).min(page.entries.len());
                    div()
                        .h(px(thumbnail + 28.))
                        .pl(px(8.))
                        .pr(px(12.))
                        .flex()
                        .items_start()
                        .gap(px(4.))
                        .children((start..end).map(|index| {
                            page.entry_button(index, &page.entries[index], true, cx).into_any_element()
                        }))
                }).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.icons_scroll)
        .size_full();
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let width = f32::from(bounds.size.width);
                        if width <= 0. { return; }
                        let count = ((width - 20. + 4.) / (thumbnail + 32.))
                            .floor().max(1.) as usize;
                        if count != columns {
                            let target = target.clone();
                            window.defer(cx, move |_, cx| {
                                let _ = target.update(cx, |page, cx| {
                                    if page.icon_columns != count {
                                        page.icon_columns = count;
                                        if let Some(path) = page.selected.first()
                                            && let Some(index) = page.entries.iter().position(|entry| &entry.path == path)
                                        {
                                            page.icons_scroll.scroll_to_item(index / count, ScrollStrategy::Nearest);
                                        }
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                ).w_full().h(px(1.)).flex_shrink_0(),
            )
            .child(
                div().relative().flex_1().min_h_0().min_w_0()
                    .child(list)
                    .child(div().absolute().inset_0().child(
                        Scrollbar::vertical(&scrollbar)
                            .id("browser-icon-scrollbar")
                            .viewport_from_layout()
                            .mode(ScrollbarMode::Always),
                    )),
            )
    }

    fn entry_button(
        &self,
        index: usize,
        entry: &FileEntry,
        tiles: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let path = entry.path.clone();
        let click_path = path.clone();
        let drop_path = path.clone();
        let menu_path = path.clone();
        let page = cx.entity().downgrade();
        let dir = entry.kind == FileKind::Directory;
        let selected = self.selected_paths.contains(&path);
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
                        this.navigate(Some(click_path.clone()), cx);
                    } else if let Some(core) = &this.core {
                        this.error = core.open_in_default_app(&click_path).err().map(|e| e.to_string());
                        cx.notify();
                    }
                } else {
                    this.select(click_path.clone(), modifiers, cx);
                }
            }))
            .when(selected, |el| el.bg(cx.theme().secondary).rounded_md());
        let row = if tiles {
            let thumbnail = if self.view == BrowserView::Icons { self.thumbnail_size } else { 68. };
            row.w(px(thumbnail + 28.))
                .h(px(thumbnail + 24.))
                .flex_shrink_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_1()
                .child(if let Some(image) = self.media_thumbnails.get(&entry.path) {
                    img(image.clone()).w(px(thumbnail)).h(px(thumbnail * 0.8))
                        .object_fit(ObjectFit::Contain).into_any_element()
                } else {
                    div().h(px(thumbnail * 0.8)).items_center().flex().text_3xl().child(icon).into_any_element()
                })
                .child(
                    div()
                        .w_full()
                        .px_1()
                        .text_size(px(super::typography(cx).filename as f32))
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
                            .text_size(px(super::typography(cx).filename as f32))
                                .truncate()
                                .child(entry.name.clone()),
                        ),
                )
                .child(
                    div()
                        .w(px(90.))
                        .text_size(px(super::typography(cx).secondary as f32))
                        .text_color(cx.theme().muted_foreground)
                        .child(size_label(entry.size)),
                )
                .child(
                    div()
                        .w(px(90.))
                        .text_size(px(super::typography(cx).secondary as f32))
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
        let row = if dir {
            row
        } else {
            row.when_some(self.drag_files(&path), |row, files| {
                row.on_drag(files, |files, cursor_offset, _, cx| {
                    cx.new(|_| DragFilesPreview { label: files.label.clone(), cursor_offset })
                })
            })
            .drag_over::<DragLibraryTag>(|style, _, _, cx| style.bg(cx.theme().accent))
            .on_drop(cx.listener(move |page, tag: &DragLibraryTag, window, cx| {
                cx.stop_propagation();
                if let Some(files) = page.drag_files(&drop_path) {
                    page.apply_dropped_tag(tag, &files.paths, window, cx);
                }
            }))
        };
        row.context_menu(move |menu, _, cx| {
            let page = page.clone();
            let path = menu_path.clone();
            let reveal_page = page.clone();
            let reveal_path = path.clone();
            let bookmarked = crate::bookmarks::contains(Path::new(&path), cx);
            let menu = if !dir {
                let tab_page = page.clone();
                let tab_path = path.clone();
                let default_page = page.clone();
                let default_path = path.clone();
                menu.item(PopupMenuItem::new("Open in New Tab").on_click(move |_, window, cx| {
                    let page = tab_page.clone();
                    let path = tab_path.clone();
                    window.defer(cx, move |_, cx| {
                        let _ = page.update(cx, |page, cx| page.request_file_tab(path, cx));
                    });
                }))
                .item(PopupMenuItem::new("Open in Default App").on_click(move |_, _, cx| {
                    let _ = default_page.update(cx, |page, cx| {
                        page.open_in_default_app(&default_path, cx)
                    });
                }))
                .separator()
            } else {
                menu
            };
            let menu = menu.item(
                PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| {
                    let _ = reveal_page.update(cx, |page, cx| page.reveal_path(&reveal_path, cx));
                }),
            );
            if dir {
                menu.item(PopupMenuItem::new(if bookmarked { "Remove Bookmark" } else { "Bookmark Folder" })
                    .icon(Icon::default().path("icons/bookmark.svg"))
                    .on_click(move |_, window, cx| {
                        let page = page.clone();
                        let path = path.clone();
                        window.defer(cx, move |_, cx| {
                            let _ = page.update(cx, |page, cx| page.set_bookmark(Path::new(&path), !bookmarked, cx));
                        });
                    }))
            } else {
                let trash_page = page.clone();
                let trash_path = path.clone();
                menu.item(PopupMenuItem::new("Move to…").on_click(move |_, window, cx| {
                    let page = page.clone();
                    let path = path.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = page.update(cx, |page, cx| page.open_move_files(&path, window, cx));
                    });
                }))
                .separator()
                .item(PopupMenuItem::new("Move to Trash…").on_click(move |_, window, cx| {
                    let page = trash_page.clone();
                    let path = trash_path.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = page.update(cx, |page, cx| page.confirm_trash_files(&path, window, cx));
                    });
                }))
            }
        })
    }

    fn missing_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let groups = self.missing_groups();
        div().id("missing-groups").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_3().p_3()
            .child(div().text_size(px(super::typography(cx).title as f32)).child("Missing files"))
            .child(div().text_size(px(super::typography(cx).secondary as f32)).text_color(cx.theme().muted_foreground)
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
                    .children(plan.pairs.iter().map(|(_, path)| div().text_size(px(super::typography(cx).secondary as f32)).truncate().child(path.clone())))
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
        self.render_inspector_sections(cx, true, true)
    }

    pub(crate) fn render_details(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_inspector_sections(cx, true, false)
            .into_any_element()
    }

    pub(crate) fn render_tags(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.render_inspector_sections(cx, false, true)
            .into_any_element()
    }

    fn render_inspector_sections(
        &mut self,
        cx: &mut Context<Self>,
        show_details: bool,
        show_tags: bool,
    ) -> impl IntoElement {
        let files = self.selected_files();
        let image = self
            .preview
            .as_ref()
            .filter(|p| show_details && (p.preview_kind == PreviewKind::Image ||
                (p.preview_kind == PreviewKind::Video && p.thumbnail_path.is_some())))
            .map(|p| PathBuf::from(p.thumbnail_path.as_ref().unwrap_or(&p.path)));
        let details = div()
            .size_full()
            .id("inspector")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .when(show_details && self.selected.is_empty(), |el| {
                el.child("Select a file to view its details.")
            })
            .when(show_details && self.selected.len() > 1, |el| {
                el.child(format!("{} items selected", self.selected.len()))
            })
            .when(
                show_details && self.selected.len() == 1 && files.is_empty(),
                |el| {
                    el.child(Label::new("Folder"))
                        .child(self.selected[0].clone())
                },
            )
            .when_some(self.preview.as_ref().filter(|_| show_details), |el, p| {
                el.when(p.preview_kind != PreviewKind::Image && p.thumbnail_path.is_none(), |el| {
                    el.child(Separator::horizontal())
                })
                .when(show_tags, |el| el.child(super::tag_section_label("Details")))
                .child(div().text_size(px(super::typography(cx).filename as f32)).child(p.name.clone()))
                .child(
                    div()
                        .text_size(px(super::typography(cx).secondary as f32))
                        .text_color(cx.theme().muted_foreground)
                        .child(p.mime_type.clone().unwrap_or_else(|| "File".into())),
                )
                .child(format!("Size: {}", size_label(p.size)))
                .when_some(p.image_width.zip(p.image_height), |el, (w, h)| {
                    el.child(format!("Dimensions: {w} × {h}"))
                })
                .child(
                    div()
                        .text_size(px(super::typography(cx).secondary as f32))
                        .text_color(cx.theme().muted_foreground)
                        .child(p.path.clone()),
                )
            })
            .when(show_tags && !files.is_empty(), |el| {
                el.when(show_details, |el| el.child(Separator::horizontal()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(super::tag_section_label("Tags"))
                                    .child(
                                        div()
                                            .text_size(px(super::typography(cx).tag as f32))
                                            .text_color(cx.theme().muted_foreground)
                                            .child(self.file_tags.len().to_string()),
                                    ),
                            )
                            .child(
                                Button::new("add-tag")
                                    .ghost()
                                    .icon(IconName::Plus)
                                    .accessibility_label("Apply Tags")
                                    .tooltip("Apply Tags")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_tag_picker(window, cx)
                                    })),
                            ),
                    )
                    .when(self.file_tags.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(super::typography(cx).secondary as f32))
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
                                    .small()
                                    .h_auto()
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
                                        .h_4()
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
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div()
                                .text_size(px(super::typography(cx).secondary as f32))
                                .text_color(cx.theme().muted_foreground)
                                .child("Suggestions"))
                            .when(self.suggestions.is_empty(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(super::typography(cx).secondary as f32))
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
                                            .small()
                                            .h_auto()
                                            .p_0()
                                            .accessibility_label(format!("Add {}", name))
                                            .tooltip("Add tag")
                                            .child(super::tag_chip(&name, tag.color.as_deref()).subdued())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.add_named_tag(&name, cx)
                                            }))
                                    }),
                                ))
                            }),
                    )
            });
        if let Some(image) = image {
            v_resizable("information-preview-split")
                .child(
                    resizable_panel()
                        .size(px(190.))
                        .size_range(px(80.)..px(700.))
                        .child(
                            div()
                                .size_full()
                                .min_h_0()
                                .overflow_hidden()
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(super::section_label("Preview"))
                                .child(
                                    div().relative().flex_1().min_h_0().overflow_hidden().child(
                                        img(image)
                                            .absolute()
                                            .inset_0()
                                            .size_full()
                                            .object_fit(ObjectFit::Contain),
                                    ),
                                ),
                        ),
                )
                .child(resizable_panel().child(details))
                .into_any_element()
        } else {
            details.into_any_element()
        }
    }

    pub(crate) fn render_local_graph(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let files = self.selected_files();
        let slider = self.depth_slider.clone();
        div()
            .id("local-graph-panel")
            .debug_selector(|| "local-graph-panel".to_string())
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .p_3()
            .gap_2()
            .when_some(self.graph_error.clone().filter(|_| self.local_graph.is_some()), |el, error| {
                el.child(div().text_color(cx.theme().danger).child(error))
            })
            .child(super::local_graph::render(
                self.local_graph.as_ref(),
                &self.graph_positions,
                self.graph_viewport_side,
                &self.tags,
                self.core.clone(),
                self.graph_error.as_deref(),
                files.first().filter(|_| self.selected.len() == 1),
                self.graph_focus.as_deref(),
                cx,
            ))
            .when(!self.graph_snapshot, |el| el.child(
                div().absolute().top(px(4.)).right(px(4.))
                    .child(local_graph_options(slider)),
            ))
    }

    pub(super) fn set_graph_viewport_side(&mut self, side: Pixels, cx: &mut Context<Self>) {
        if self.graph_viewport_side != side {
            self.graph_viewport_side = side;
            cx.notify();
        }
    }
}

impl Render for BrowserPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::app::defer_menu_sync(window, cx);
        let narrow = window.viewport_size().width < px(760.);
        let sidebar_visible = !self.related_only && if narrow {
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
                    .flex_shrink_0()
                    .child(super::toolbar_frame(
                        Toolbar::new("browser-navigation-toolbar")
                            .w_full()
                            .min_w_0()
                            .when(self.related_only, |bar| bar.justify_end())
                            .when(!self.related_only, |bar| bar.child(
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
                            ))
                            .when(!portable && !self.related_only, |bar| {
                                bar.child(
                                    Button::new("choose-root")
                                        .icon(Icon::default().path("icons/folder-open.svg"))
                                        .tooltip("Select folder")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.choose_root(cx)),
                                        ),
                                )
                            })
                            .when(!self.related_only, |bar| bar
                                .content(self.render_path_bar(cx))
                                .content({
                                    let path = self.current.as_ref().map(PathBuf::from).or_else(|| self.last_root.clone());
                                    let bookmarked = path.as_deref().is_some_and(|p| crate::bookmarks::contains(p, cx));
                                    Button::new("bookmark-current-folder").ghost()
                                        .icon(Icon::default().path("icons/bookmark.svg")).selected(bookmarked)
                                        .disabled(path.is_none() || self.core.is_none())
                                        .tooltip(if bookmarked { "Remove bookmark" } else { "Bookmark this folder" })
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            if let Some(path) = &path { page.set_bookmark(path, !bookmarked, cx); }
                                        }))
                                })
                                .content(Separator::vertical().h_6()))
                            .when(!self.related_only, |bar| bar.content(
                                Button::new("browser-include-subfolders")
                                    .ghost()
                                    .selected(self.include_subfolders)
                                    .icon(Icon::default().path("icons/folder-tree.svg"))
                                    .accessibility_label("Show files in subfolders")
                                    .tooltip("Show files in subfolders")
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.include_subfolders = !page.include_subfolders;
                                        page.refresh(cx);
                                        cx.notify();
                                    })),
                            ))
                            .content(media_filter_control(cx.weak_entity(), self.media_filter))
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
                                                        this.scroll_gallery_to_selection();
                                                    }
                                                    cx.notify();
                                                }
                                            }
                                        },
                                    )),
                            )
                            .when(self.view == BrowserView::Icons, |bar| {
                                let slider = self.thumbnail_slider.clone();
                                bar.content(
                                    Popover::new("thumbnail-size")
                                        .trigger(
                                            Button::new("thumbnail-size-button")
                                                .ghost()
                                                .icon(Icon::default().path("icons/thumbnail-size.svg"))
                                                .accessibility_label("Thumbnail size")
                                                .tooltip("Thumbnail size"),
                                        )
                                        .content(move |_, _, _| {
                                            div().w(px(220.)).p_3().flex().flex_col().gap_2()
                                                .child(Label::new("Thumbnail size"))
                                                .child(Slider::new(&slider))
                                        }),
                                )
                            })
                            .content(div().w(px(160.)).child(Input::new(&self.search))),
                        cx,
                    )),
            )
            .when_some(self.path_error.clone(), |el, error| {
                el.child(Alert::error("browser-path-error", error))
            })
            .when_some(
                self.error.clone().or_else(|| self.scan_error.clone()),
                |el, error| el.child(Alert::error("browser-error", error)),
            )
            .when(
                !self.related_only || !self.filter.is_empty() || !self.excluded_tags.is_empty(),
                |el| {
                    el.child(
                        div()
                            .id("browser-active-tag-filters")
                            .flex()
                            .flex_shrink_0()
                            .min_w_0()
                            .h(px(40.))
                            .overflow_x_scroll()
                            .items_center()
                            .gap_2()
                            .px_1()
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .when(!self.related_only, |el| el.child(
                                Button::new("toggle-browser-tag-sidebar")
                                    .ghost()
                                    .icon(if sidebar_visible { IconName::PanelLeftClose } else { IconName::PanelLeftOpen })
                                    .accessibility_label(if sidebar_visible { "Hide Tag Filters" } else { "Show Tag Filters" })
                                    .tooltip(if sidebar_visible { "Hide Tag Filters" } else { "Show Tag Filters" })
                                    .on_click(cx.listener(move |page, _, _, cx| {
                                        if narrow {
                                            page.narrow_sidebar_open = !page.narrow_sidebar_open;
                                        } else {
                                            page.show_tag_sidebar = !page.show_tag_sidebar;
                                        }
                                        cx.notify();
                                    })),
                            ))
                            .child(super::secondary_section_label("Tag Filters"))
                            .when(self.related_only, |el| {
                                el.child(
                                    Button::new("clear-related-filters")
                                        .ghost()
                                        .small()
                                        .icon(Icon::default().path("icons/filter-clear.svg"))
                                        .accessibility_label("Clear all tag filters")
                                        .tooltip("Clear all tag filters")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.clear_all_tag_filters(cx);
                                        })),
                                )
                            })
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
                                            .context_menu({
                                                let page = cx.entity().downgrade();
                                                move |menu, _, _| {
                                                    let include = page.clone();
                                                    let exclude = page.clone();
                                                    let clear = page.clone();
                                                    menu.item(PopupMenuItem::new("Include tag").disabled(!excluded)
                                                        .on_click(move |_, _, cx| {
                                                            let _ = include.update(cx, |page, cx| page.set_tag_filter(id, false, cx));
                                                        }))
                                                        .item(PopupMenuItem::new("Exclude tag").disabled(excluded)
                                                            .on_click(move |_, _, cx| {
                                                                let _ = exclude.update(cx, |page, cx| page.set_tag_filter(id, true, cx));
                                                            }))
                                                        .separator()
                                                        .item(PopupMenuItem::new("Clear tag filter").on_click(move |_, _, cx| {
                                                            let _ = clear.update(cx, |page, cx| page.clear_tag_filter(id, cx));
                                                        }))
                                                }
                                            })
                                            .child(if excluded { "−" } else { "+" })
                                            .child(crate::pages::tag_chip(
                                                &tag.name,
                                                tag.color.as_deref(),
                                            ).child(div().pl_1().child("×")))
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child({
                        let el = div()
                            .id("file-browser-content")
                            .key_context("MagnetFileSelection")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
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
                        let content = match self.view {
                            BrowserView::List => el
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .px_3()
                                        .py_1()
                                        .text_size(px(super::typography(cx).secondary as f32))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(div().flex_1().child("Name"))
                                        .child(div().w(px(90.)).child("Size"))
                                        .child(div().w(px(90.)).child("Modified")),
                                )
                                .child(self.render_file_list(cx)),
                            BrowserView::Icons => el.child(self.render_icon_list(cx)),
                            BrowserView::Gallery => el
                                .child(
                                    div()
                                        .id("gallery-preview")
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .when(self.selected.len() == 1 && self.preview.is_some(), |el| {
                                            el.drag_over::<DragLibraryTag>(|style, _, _, cx| style.bg(cx.theme().accent))
                                                .on_drop(cx.listener(|page, tag: &DragLibraryTag, window, cx| {
                                                    cx.stop_propagation();
                                                    let files = page.selected_files();
                                                    page.apply_dropped_tag(tag, &files, window, cx);
                                                }))
                                        })
                                        .child(
                                            div()
                                                .absolute()
                                                .top_0()
                                                .bottom_0()
                                                .left_0()
                                                .right_0()
                                                .p_4()
                                                .flex()
                                                .when(self.selected.len() > 1, |el| {
                                                    el.child(self.gallery_selection_grid(cx))
                                                })
                                                .when(self.selected.len() <= 1, |el| {
                                                    el.items_center().justify_center()
                                                })
                                                .when_some(
                                                    self.preview
                                                        .as_ref()
                                                        .filter(|_| self.selected.len() <= 1),
                                                    |el, p| {
                                                        if p.preview_kind == PreviewKind::Image {
                                                            let is_heif = std::path::Path::new(&p.path)
                                                                .extension().and_then(|ext| ext.to_str())
                                                                .is_some_and(|ext| ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif"));
                                                            let image = if is_heif {
                                                                p.thumbnail_path.as_deref().unwrap_or(&p.path)
                                                            } else {
                                                                &p.path
                                                            };
                                                            el.child(
                                                                img(PathBuf::from(image))
                                                                    .size_full()
                                                                    .object_fit(ObjectFit::Contain),
                                                            )
                                                        } else if p.preview_kind == PreviewKind::Video {
                                                            el.child(self.video_preview(p, cx))
                                                        } else {
                                                            el.child(p.name.clone())
                                                        }
                                                    },
                                                )
                                                .when_some(self.gallery_pending_image(), |el, image| {
                                                    el.child(img(image).size_full().object_fit(ObjectFit::Contain))
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .h(px(112.))
                                        .min_w_0()
                                        .flex_shrink_0()
                                        .border_t_1()
                                        .border_color(cx.theme().border)
                                        .child(
                                            gpui_kit::base::h_virtual_list(
                                                cx.entity(), "gallery-strip",
                                                std::rc::Rc::new(vec![size(px(100.), px(112.)); self.entries.len()]),
                                                |page, range, _, cx| {
                                                    let measuring = range == (0..1) && page.entries.len() > 1
                                                        && page.gallery_scroll.bounds().size.width > px(100.);
                                                    if !measuring {
                                                        page.request_visible_thumbnails(range.clone(), cx);
                                                    }
                                                    range.map(|i| div().w(px(100.)).h_full().flex().items_center()
                                                        .child(page.entry_button(i, &page.entries[i], true, cx))
                                                        .into_any_element()).collect::<Vec<_>>()
                                                },
                                            ).track_scroll(&self.gallery_scroll).size_full(),
                                        )
                                        .child(
                                            div().absolute().inset_0().child(
                                                Scrollbar::horizontal(&self.gallery_scroll)
                                                    .id("gallery-strip-scrollbar")
                                                    .viewport_from_layout()
                                                    .mode(ScrollbarMode::Scrolling),
                                            ),
                                        ),
                                ),
                        };
                        if !narrow && sidebar_visible {
                            h_resizable(("browser-content-split", self.filter_split.revision()))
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
                                .child(
                                    resizable_panel()
                                        .size(px(self.filter_split.width()))
                                        .size_range(px(180.)..px(480.))
                                        .fixed()
                                        .child(self.render_tag_sidebar(cx)),
                                )
                                .child(resizable_panel().child(content))
                                .into_any_element()
                        } else {
                            content.into_any_element()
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
                                .w(px(190.))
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
        let executor = cx.update(|_, cx| cx.background_executor().clone());
        executor.advance_clock(std::time::Duration::from_millis(501));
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
