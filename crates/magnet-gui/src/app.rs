use gpui_kit::base::{Side, h_flex};
use gpui_kit::component::{
    ActiveTheme, Icon, IconName, Root, Sizable as _, Theme, ThemeMode, TitleBar, WindowExt,
    alert::Alert,
    button::{Button, ButtonVariants as _},
    dock::{
        DockArea, DockEvent, DockLayout, DockPlacement, DockSkin, PaneRef, PanelId, panel_handle,
    },
    menu::PopupMenuItem,
    notification::Notification,
    sidebar::*,
    status_bar::StatusBar,
};
use gpui_kit::gpui::*;
use gpui_kit::prelude::FluentBuilder;
use magnet_core::MagnetCore;
use std::{collections::HashMap, sync::Arc};

use crate::appearance::ThemePreference;
use crate::assets::AppAssets;
use crate::menu;
use crate::pages::browser_tabs::BrowserTabs;
use crate::pages::control;
use crate::pages::graph::{GraphNavigation, GraphPage};
use crate::pages::settings::SettingsPage;
use crate::pages::tags::TagsPage;
use crate::pages::*;
use crate::wizard::{LibraryWizard, WizardMode};
use crate::workspace::{
    InspectorContext, WorkspaceContent, WorkspacePanel, panel_for, register_workspace_panel,
};
use crate::workspace_state::{SavedWindow, WorkspaceState};

pub fn run() {
    application().with_assets(AppAssets).run(|cx| {
        crate::dock_icon::set();
        init(cx);
        menu::set_menu(cx);

        let mut options = TitleBar::window_options();
        if let Ok(paths) = magnet_core::paths::CorePaths::resolve_default() {
            ThemePreference::load(&paths.data_dir).apply(cx);
            options.window_bounds =
                WorkspaceState::load(&paths.data_dir).and_then(|state| state.window.bounds());
        } else {
            ThemePreference::default().apply(cx);
        }
        gpui_kit::open_window(options, cx, |window, cx| {
            cx.new(|cx| AppRoot::new(window, cx))
        })
        .detach_and_log_err(cx);
    });
}

struct AppSettings {
    sidebar_collapsed: bool,
}

enum ClosedTab {
    Browser(crate::workspace_state::BrowserTabState),
    Page(Page),
}

pub(crate) struct AppRoot {
    core: Option<Arc<MagnetCore>>,
    startup_error: Option<String>,
    settings: AppSettings,
    mcp_endpoint: Option<String>,
    current_page: Page,
    inspector_context: Entity<InspectorContext>,
    browser_page: Entity<BrowserTabs>,
    _browser_subscription: Subscription,
    tags_page: Entity<TagsPage>,
    settings_page: Entity<SettingsPage>,
    settings_window: Option<AnyWindowHandle>,
    settings_opening: bool,
    graph_page: Entity<GraphPage>,
    _graph_subscription: Subscription,
    _graph_navigation_subscription: Subscription,
    _quit_subscription: Subscription,
    _appearance_subscription: Subscription,
    _bookmarks_subscription: Subscription,
    dock: Entity<DockArea>,
    panels: [Entity<WorkspacePanel>; 4],
    browser_panels: HashMap<u64, Entity<WorkspacePanel>>,
    closed_tabs: Vec<ClosedTab>,
    open_aux_pages: Vec<Page>,
    active_panels: Vec<PanelId>,
    _dock_subscription: Subscription,
    _skin: std::rc::Rc<DockSkin>,
    compact_sidebar: bool,
    sidebar_before_compact: Option<bool>,
}

pub(crate) fn app_entity(window: &Window, cx: &App) -> Option<Entity<AppRoot>> {
    Root::read(window, cx)
        .view()
        .clone()
        .downcast::<AppRoot>()
        .ok()
}

pub(crate) fn update_app(
    main: AnyWindowHandle,
    cx: &mut App,
    f: impl FnOnce(&mut AppRoot, &mut Window, &mut Context<AppRoot>),
) {
    if let Some(handle) = main.downcast::<Root>() {
        let _ = handle.update(cx, |root, window, cx| {
            if let Ok(app) = root.view().clone().downcast::<AppRoot>() {
                app.update(cx, |app, cx| f(app, window, cx));
            }
        });
    }
}

pub(crate) fn dispatch_menu(cx: &mut App, command: menu::Command) {
    use menu::Command as C;
    match command {
        C::Hide => return cx.hide(),
        C::HideOthers => return cx.hide_other_apps(),
        C::ShowAll => return cx.unhide_other_apps(),
        C::BringAllToFront => return bring_windows_forward(cx),
        _ => {}
    }
    let Some(handle) = cx.active_window() else { return };
    let Some(root) = handle.downcast::<Root>() else { return };
    // Global actions can run while the window is on GPUI's update stack.
    // Retry after that update has returned rather than dropping the command.
    cx.defer(move |cx| {
        let _ = root.update(cx, |root, window, cx| {
            let view = root.view().clone();
            if let Ok(app) = view.clone().downcast::<AppRoot>() {
                app.update(cx, |app, cx| app.handle_menu(command, window, cx));
            } else if view.downcast::<SettingsWindow>().is_ok() {
                match command {
                    C::CloseTab => window.remove_window(),
                    C::Minimize => window.minimize_window(),
                    C::Zoom => window.zoom_window(),
                    C::About | C::Help | C::Shortcuts => show_menu_dialog(command, None, window, cx),
                    _ => {}
                }
            }
        });
    });
}

pub(crate) fn defer_menu_sync(window: &Window, cx: &mut App) {
    if !window.is_window_active() {
        return;
    }
    let handle = window.window_handle();
    cx.defer(move |cx| {
        update_app(handle, cx, |root, window, cx| {
            if window.is_window_active() {
                menu::sync(root.menu_state(cx), cx);
            }
        });
    });
}

pub(crate) fn show_menu_dialog(command: menu::Command, library: Option<String>, window: &mut Window, cx: &mut App) {
    use menu::Command as C;
    let (title, content) = match command {
        C::About => ("About Magnet", format!("Magnet {}", env!("CARGO_PKG_VERSION"))),
        C::Help => ("Magnet Help", "Browse your library, organize files with tags, and explore connections in Graph.".into()),
        C::Shortcuts => ("Keyboard Shortcuts", menu::shortcuts::summary(cx)),
        C::LibraryInfo => ("About Library", library.unwrap_or_else(|| "No library".into())),
        _ => return,
    };
    if !window.has_active_dialog(cx) {
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title).centered().child(
                div().id("menu-dialog-content").max_h(px(420.)).overflow_y_scroll().child(content.clone()),
            )
        });
    }
}

fn bring_windows_forward(cx: &mut App) {
    let active = cx.active_window();
    let mut windows = cx.windows();
    if let Some(active) = active {
        windows.retain(|window| *window != active);
        windows.push(active);
    }
    for window in windows {
        let _ = cx.update_window(window, |_, window, _| window.activate_window());
    }
}

struct SettingsWindow {
    page: Entity<SettingsPage>,
    _subscription: Subscription,
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.is_window_active() {
            menu::sync(menu::State { settings_window: true, can_close: true, ..Default::default() }, cx);
        }
        menu::settings_actions(div())
            .size_full()
            .text_size(px(crate::pages::typography(cx).ui as f32))
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .child(TitleBar::new().child("Settings"))
            .child(div().flex_1().min_h_0().child(self.page.clone()))
    }
}

impl AppRoot {
    fn poll_mcp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use magnet_mcp::UiCommand;
        let endpoint = crate::mcp::listening_endpoint();
        if self.mcp_endpoint != endpoint {
            self.mcp_endpoint = endpoint;
            cx.notify();
        }
        for command in crate::mcp::commands() {
            match command {
                UiCommand::CreateTab { library, filter, reply } => {
                    let valid = crate::mcp::accepts(&library, true)
                        && self.core.as_ref().and_then(|c| c.active_db_path().ok()).as_ref() == Some(&library);
                    if !valid || reply.is_closed() {
                        let _ = reply.send(Err("MCP or active library changed".into()));
                        continue;
                    }
                    let id = self.browser_page.update(cx, |tabs, cx| tabs.create_filtered(filter, window, cx));
                    self.sync_browser_panels(window, cx);
                    self.set_page(Page::Browser, window, cx);
                    window.activate_window();
                    let _ = reply.send(Ok(id));
                }
                UiCommand::Refresh { library } => {
                    if crate::mcp::accepts(&library, false)
                        && self.core.as_ref().and_then(|c| c.active_db_path().ok()).as_ref() == Some(&library) {
                        self.browser_page.update(cx, |tabs, cx| {
                            tabs.refresh_tag_metadata(cx);
                            tabs.refresh(cx);
                        });
                        self.tags_page.update(cx, |page, cx| page.refresh(cx));
                    }
                }
                UiCommand::Confirm { library, lines, reply } => {
                    let valid = crate::mcp::accepts_tag_writes(&library)
                        && self.core.as_ref().and_then(|c| c.active_db_path().ok()).as_ref() == Some(&library);
                    if !valid || reply.is_closed() || window.has_active_dialog(cx) {
                        let _ = reply.send(false);
                        continue;
                    }
                    let reply = std::sync::Arc::new(std::sync::Mutex::new(Some(reply)));
                    let scroll = ScrollHandle::new();
                    window.activate_window();
                    window.open_dialog(cx, move |dialog, _, _| {
                        let cancel = reply.clone();
                        let approve = reply.clone();
                        dialog.title("Review MCP tag changes").centered().child(
                            div().flex().flex_col().gap_3()
                                .child("A connected client requested these changes:")
                                .child(div().max_h(px(360.)).id("mcp-review-scroll").track_scroll(&scroll).overflow_y_scroll()
                                    .children(lines.iter().map(|line| div().child(line.clone()))))
                                .child(div().flex().justify_end().gap_2()
                                    .child(Button::new("cancel-mcp-tags").label("Cancel").on_click(move |_, window, cx| {
                                        if let Ok(mut tx) = cancel.lock() { if let Some(tx) = tx.take() { let _ = tx.send(false); } }
                                        window.close_dialog(cx);
                                    }))
                                    .child(Button::new("approve-mcp-tags").label("Apply").on_click(move |_, window, cx| {
                                        if let Ok(mut tx) = approve.lock() { if let Some(tx) = tx.take() { let _ = tx.send(true); } }
                                        window.close_dialog(cx);
                                    })))
                        )
                    });
                }
            }
        }
        crate::mcp::publish(self.browser_page.read(cx).mcp_tabs(cx));
    }
    fn menu_state(&self, cx: &App) -> menu::State {
        let panel = if self.current_page == Page::Browser {
            self.browser_panels.get(&self.browser_page.read(cx).active_id()).cloned()
        } else {
            Some(self.panels[panel_for(self.current_page)].clone())
        };
        let mut state = menu::State {
            page: Some(self.current_page),
            sidebar: !self.settings.sidebar_collapsed,
            information: panel.as_ref().is_some_and(|panel| panel.read(cx).inspector_visible()),
            has_library: self.core.as_ref().and_then(|core| core.get_root_directory().ok().flatten()).is_some(),
            browser_tabs: self.browser_page.read(cx).count(),
            can_reopen: !self.closed_tabs.is_empty(),
            selected_tag: self.current_page == Page::Tags && self.tags_page.read(cx).has_selection(),
            can_close: match self.current_page {
                Page::Browser => self.browser_page.read(cx).count() > 1,
                Page::Graph | Page::Tags => self.browser_page.read(cx).count() > 0,
                Page::Settings => false,
            },
            ..Default::default()
        };
        state.scanning = self.browser_page.read(cx).inspector().read(cx).scan_controls().1;
        if self.current_page == Page::Browser {
            self.browser_page.read(cx).inspector().read(cx).menu_state(&mut state);
        }
        state
    }

    pub(crate) fn handle_menu(&mut self, command: menu::Command, window: &mut Window, cx: &mut Context<Self>) {
        use menu::Command as C;
        match command {
            C::Hide => cx.hide(),
            C::HideOthers => cx.hide_other_apps(),
            C::ShowAll => cx.unhide_other_apps(),
            C::Settings => self.open_settings(window, cx),
            C::NewTab => self.open_new_browser_tab(window, cx),
            C::ReopenClosedTab => self.reopen_closed_tab(window, cx),
            C::TagManager => self.set_page(Page::Tags, window, cx),
            C::Graph => self.set_page(Page::Graph, window, cx),
            C::OpenFolder | C::GoToFolder => {
                if self.current_page != Page::Browser {
                    self.set_page(Page::Browser, window, cx);
                }
                self.browser_page.read(cx).inspector().update(cx, |page, cx| {
                    page.menu_action(command, window, cx);
                });
            }
            C::ScanLibrary => {
                self.browser_page.read(cx).inspector().update(cx, |page, cx| {
                    page.menu_action(command, window, cx);
                });
            }
            C::NextBrowserTab | C::PreviousBrowserTab => {
                let tabs = self.browser_page.read(cx).pages();
                if tabs.len() > 1 {
                    let active = self.browser_page.read(cx).active_id();
                    if let Some(index) = tabs.iter().position(|(id, _)| *id == active) {
                        let next = if command == C::NextBrowserTab {
                            (index + 1) % tabs.len()
                        } else {
                            (index + tabs.len() - 1) % tabs.len()
                        };
                        let id = tabs[next].0;
                        self.browser_page.update(cx, |tabs, cx| tabs.select_id(id, cx));
                        self.set_page(Page::Browser, window, cx);
                    }
                }
            }
            C::GraphZoomIn | C::GraphZoomOut | C::GraphResetZoom if self.current_page == Page::Graph => {
                self.graph_page.update(cx, |page, cx| page.menu_zoom(command, cx));
            }
            C::CreateTag | C::CreateChildTag | C::DeleteTag | C::ExpandTags | C::CollapseTags
                if self.current_page == Page::Tags => {
                self.tags_page.update(cx, |page, cx| page.menu_command(command, window, cx));
            }
            C::ToggleSidebar => self.toggle_sidebar(cx),
            C::ToggleInformation => self.toggle_current_inspector(cx),
            C::CloseTab => {
                let panel = match self.current_page {
                    Page::Browser if self.browser_page.read(cx).count() > 1 =>
                        self.browser_panels.get(&self.browser_page.read(cx).active_id()).cloned(),
                    Page::Graph | Page::Tags => Some(self.panels[panel_for(self.current_page)].clone()),
                    _ => None,
                };
                if let Some(panel) = panel {
                    self.dock.update(cx, |dock, cx| dock.remove_panel(panel, window, cx));
                    self.sync_dock(window, cx);
                }
            }
            C::Undo | C::Redo if self.current_page == Page::Tags => {
                self.tags_page.update(cx, |page, cx| page.menu_history(command == C::Undo, cx));
            }
            C::Undo | C::Redo if self.current_page == Page::Browser => {
                self.browser_page.read(cx).inspector().update(cx, |page, cx| {
                    page.filter_history(command == C::Undo, cx)
                });
            }
            C::Undo | C::Redo if self.current_page == Page::Graph => {
                self.graph_page.update(cx, |page, cx| page.filter_history(command == C::Undo, cx));
            }
            C::Refresh if self.current_page == Page::Graph => {
                self.graph_page.update(cx, |page, cx| page.refresh(cx));
            }
            C::Refresh if self.current_page == Page::Tags => {
                self.tags_page.update(cx, |page, cx| page.refresh(cx));
            }
            C::Layouts => {
                let (context, panel) = match self.current_page {
                    Page::Browser => (crate::layout_presets::LayoutContext::Browser,
                        self.browser_panels.get(&self.browser_page.read(cx).active_id()).cloned()),
                    Page::Graph => (crate::layout_presets::LayoutContext::Graph,
                        Some(self.panels[panel_for(Page::Graph)].clone())),
                    _ => return,
                };
                if let (Some(panel), Some(dir)) = (panel, self.layout_storage_dir()) {
                    crate::layout_presets::open(context, panel.downgrade(), dir, window, cx);
                }
            }
            C::Minimize => window.minimize_window(),
            C::Zoom => window.zoom_window(),
            C::BringAllToFront => bring_windows_forward(cx),
            C::About | C::Help | C::Shortcuts | C::LibraryInfo => {
                let library = self.core.as_ref().and_then(|core| core.get_root_directory().ok().flatten())
                    .map(|path| path.display().to_string());
                show_menu_dialog(command, library, window, cx);
            }
            _ if self.current_page == Page::Browser => {
                let page = self.browser_page.read(cx).inspector();
                page.update(cx, |page, cx| page.menu_action(command, window, cx));
            }
            _ => {}
        }
        cx.notify();
    }
    pub(crate) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.settings_window {
            if cx
                .update_window(handle, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.settings_window = None;
        }
        if self.settings_opening {
            return;
        }
        self.settings_opening = true;
        let core = self.core.clone();
        let main = window.window_handle();
        let bounds = Bounds::centered(None, size(px(920.), px(680.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind: WindowKind::Floating,
            is_minimizable: false,
            ..TitleBar::window_options()
        };
        let task = gpui_kit::open_window(options, cx, move |window, cx| {
            let page = cx.new(|cx| {
                let mut page = SettingsPage::new(core, window, cx);
                page.set_main_window(main);
                page
            });
            cx.new(|cx| SettingsWindow {
                _subscription: cx.observe(&page, |_, _, cx| cx.notify()),
                page,
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.settings_opening = false;
                match result {
                    Ok((handle, _)) => this.settings_window = Some(handle),
                    Err(error) => eprintln!("Failed to open settings: {error}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn settings_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::bookmarks::refresh(self.core.as_deref(), cx);
        self.settings_page
            .update(cx, |page, cx| page.refresh(window, cx));
        self.browser_page.update(cx, |tabs, cx| {
            tabs.refresh_if_library_changed(cx);
            tabs.refresh_tag_metadata(cx);
        });
        self.tags_page.update(cx, |page, cx| page.refresh(cx));
        self.graph_page.update(cx, |page, cx| page.refresh(cx));
        cx.notify();
    }

    pub(crate) fn preferences_changed(&mut self, cx: &mut Context<Self>) {
        self.browser_page
            .update(cx, |tabs, cx| tabs.refresh_tag_metadata(cx));
        self.graph_page.update(cx, |_, cx| cx.notify());
        self.tags_page.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(crate) fn media_filters_changed(&mut self, cx: &mut Context<Self>) {
        self.browser_page.update(cx, |tabs, cx| tabs.refresh_media_filters(cx));
        cx.notify();
    }
    pub(crate) fn tags_changed(&mut self, cx: &mut Context<Self>) {
        self.browser_page.update(cx, |tabs, cx| tabs.refresh(cx));
        self.tags_page.update(cx, |page, cx| page.refresh(cx));
        self.graph_page.update(cx, |page, cx| page.refresh(cx));
        cx.notify();
    }

    pub(crate) fn thumbnails_changed(&mut self, cx: &mut Context<Self>) {
        self.browser_page.update(cx, |tabs, cx| tabs.refresh(cx));
        cx.notify();
    }
    pub(crate) fn layout_storage_dir(&self) -> Option<std::path::PathBuf> {
        self.core.as_ref().map(|core| core.data_dir().to_path_buf())
    }

    fn update_scan_icon(&self) {
        #[cfg(target_os = "macos")]
        {
            let scanning = self
                .core
                .as_ref()
                .and_then(|core| core.latest_scan().ok().flatten())
                .is_some_and(|scan| scan.status.is_active());
            crate::dock_icon::set_scanning(scanning);
        }
    }

    fn save_workspace(&self, window: &Window, cx: &App) {
        let Some(core) = self.core.as_ref() else {
            return;
        };
        if core.get_root_directory().ok().flatten().is_none() {
            return;
        }
        let tabs = self.browser_page.read(cx);
        let state = WorkspaceState::new(
            self.dock.read(cx).dump(cx),
            tabs.saved_tabs(cx),
            tabs.active_id(),
            self.current_page,
            self.settings.sidebar_collapsed,
            SavedWindow::capture(window),
        );
        if let Err(error) = state.save(core.data_dir()) {
            eprintln!("Failed to save workspace: {error}");
        }
    }

    pub(crate) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
        cx.notify();
    }

    fn open_bookmark(&mut self, path: std::path::PathBuf, new_tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_string_lossy().into_owned();
        self.browser_page.update(cx, |tabs, cx| {
            if new_tab { tabs.open_folder_tab(path, window, cx); }
            else { tabs.open_bookmark(path, cx); }
        });
        self.sync_browser_panels(window, cx);
        self.set_page(Page::Browser, window, cx);
        cx.notify();
    }

    fn bookmark_group(&self, cx: &mut Context<Self>) -> SidebarGroup<SidebarMenuItem> {
        let root = cx.entity().downgrade();
        SidebarGroup::new("Bookmarks").children(crate::bookmarks::paths(cx).into_iter().map(|path| {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
            let click_path = path.clone();
            let open_root = root.clone();
            let menu_root = root.clone();
            SidebarMenuItem::new(name)
                .my(px(3.))
                .icon(IconName::Folder)
                .on_click(move |_, window, cx| {
                    let path = click_path.clone();
                    let root = open_root.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = root.update(cx, |root, cx| root.open_bookmark(path, false, window, cx));
                    });
                })
                .context_menu(move |menu, _, _| {
                    let open = path.clone();
                    let remove = path.clone();
                    let open_root = menu_root.clone();
                    let remove_root = menu_root.clone();
                    menu.item(PopupMenuItem::new("Open in New Tab").on_click(move |_, window, cx| {
                        let root = open_root.clone();
                        let path = open.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = root.update(cx, |root, cx| root.open_bookmark(path, true, window, cx));
                        });
                    })).item(PopupMenuItem::new("Remove Bookmark").on_click(move |_, window, cx| {
                        let root = remove_root.clone();
                        let path = remove.clone();
                        window.defer(cx, move |window, cx| {
                            let _ = root.update(cx, |root, cx| {
                                if let Some(core) = &root.core {
                                    if let Err(error) = crate::bookmarks::set(core, &path, false, cx) {
                                        window.push_notification(Notification::error(error.to_string()), cx);
                                    }
                                }
                                cx.notify();
                            });
                        });
                    }))
                })
        }))
    }

    pub(crate) fn sidebar_collapsed(&self) -> bool {
        self.settings.sidebar_collapsed
    }

    pub(crate) fn sidebar_layout_collapsed(&self) -> bool {
        self.sidebar_before_compact.unwrap_or(self.settings.sidebar_collapsed)
    }

    pub(crate) fn restore_sidebar_layout(&mut self, collapsed: bool, cx: &mut Context<Self>) {
        if self.compact_sidebar {
            self.sidebar_before_compact = Some(collapsed);
        } else {
            self.settings.sidebar_collapsed = collapsed;
        }
        cx.notify();
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (core, startup_error) = match MagnetCore::open_default() {
            Ok(core) => (Some(Arc::new(core)), None),
            Err(error) => (None, Some(error.to_string())),
        };
        Self::with_core(core, startup_error, window, cx)
    }

    fn with_core(
        core: Option<Arc<MagnetCore>>,
        startup_error: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(core) = &core { crate::mcp::sync(core); }
        crate::bookmarks::refresh(core.as_deref(), cx);
        let bookmarks_subscription = crate::bookmarks::observe(cx, |_: &mut Self, cx| cx.notify());
        if let Some(settings) = core.as_ref().and_then(|core| core.get_settings().ok()) {
            crate::pages::set_typography(&settings.typography, cx);
            crate::pages::set_local_graph_depth(settings.local_graph_depth, cx);
        }
        if ThemePreference::current(cx) == ThemePreference::System {
            Theme::change(ThemeMode::from(window.appearance()), Some(window), cx);
        }
        let saved = core
            .as_ref()
            .and_then(|core| WorkspaceState::load(core.data_dir()));
        let needs_setup = core
            .as_ref()
            .is_some_and(|c| c.get_root_directory().ok().flatten().is_none());
        if needs_setup {
            let main = window.window_handle();
            cx.defer(move |cx| {
                update_app(main, cx, |root, window, cx| {
                    root.open_wizard(WizardMode::Initial, window, cx)
                });
            });
        }
        let browser_page = cx.new(|cx| {
            let mut tabs = BrowserTabs::new(core.clone(), window, cx);
            if let Some(state) = saved.as_ref() {
                tabs.restore_tabs(&state.tabs, state.active_tab, window, cx);
            }
            tabs
        });
        let browser_subscription = cx.observe_in(
            &browser_page,
            window,
            |this: &mut AppRoot, _, window, cx| {
                this.sync_browser_panels(window, cx);
                cx.notify();
            },
        );
        let tags_page = cx.new(|cx| TagsPage::new(core.clone(), window, cx));
        let graph_page = cx.new(|cx| GraphPage::new(core.clone(), window, cx));
        let graph_subscription = cx.observe(&graph_page, |_, _, cx| cx.notify());
        let graph_navigation_subscription = cx.subscribe_in(
            &graph_page,
            window,
            |this: &mut AppRoot, _, event: &GraphNavigation, window, cx| {
                if let GraphNavigation::EditTag(id) = event {
                    this.edit_tag(*id, window, cx);
                    return;
                }
                this.browser_page.update(cx, |tabs, cx| match event {
                    GraphNavigation::File(path) => tabs.open_file_tab(path.clone(), window, cx),
                    GraphNavigation::Folder(path) => tabs.open_folder_tab(path.clone(), window, cx),
                    GraphNavigation::Tag(id) => tabs.open_tag_tab(*id, window, cx),
                    GraphNavigation::EditTag(_) => unreachable!(),
                });
                this.sync_browser_panels(window, cx);
            },
        );
        let settings_page = cx.new(|cx| SettingsPage::new(core.clone(), window, cx));
        let inspector_context = cx.new(|_| {
            InspectorContext(saved.as_ref().map_or(Page::Browser, |state| {
                if state.page == Page::Settings {
                    Page::Browser
                } else {
                    state.page
                }
            }))
        });
        let panels = [
            cx.new(|cx| {
                WorkspacePanel::new(
                    WorkspaceContent::Browser {
                        page: browser_page.read(cx).pages()[0].1.clone(),
                        tabs: browser_page.clone(),
                    },
                    cx,
                )
            }),
            cx.new(|cx| WorkspacePanel::new(WorkspaceContent::Graph(graph_page.clone()), cx)),
            cx.new(|cx| WorkspacePanel::new(WorkspaceContent::Tags(tags_page.clone()), cx)),
            cx.new(|cx| WorkspacePanel::new(WorkspaceContent::Settings(settings_page.clone()), cx)),
        ];
        let mut initial_sidebar = None;
        if saved.is_none() && let Some(core) = &core {
            for (index, context) in [
                (0, crate::layout_presets::LayoutContext::Browser),
                (1, crate::layout_presets::LayoutContext::Graph),
            ] {
                if let Some(state) = crate::layout_presets::default_state(core, context) {
                    if index == 0 { initial_sidebar = state.sidebar_collapsed; }
                    panels[index].update(cx, |panel, cx| panel.set_new_tab_layout(state, window, cx));
                }
            }
        }
        let inspector_panel = cx.new(|cx| {
            WorkspacePanel::new(
                WorkspaceContent::Inspector {
                    context: inspector_context.clone(),
                    tabs: browser_page.clone(),
                    graph: graph_page.clone(),
                    tags: tags_page.clone(),
                    settings: settings_page.clone(),
                },
                cx,
            )
        });
        let local_graph_panel = cx.new(|cx| {
            WorkspacePanel::new(
                WorkspaceContent::LocalGraph {
                    context: inspector_context.clone(),
                    tabs: browser_page.clone(),
                    graph: graph_page.clone(),
                },
                cx,
            )
        });
        let (dock, skin) = DockSkin::dock_area("magnet-workspace", None, window, cx);
        let browser_pages = browser_page.read(cx).pages();
        let mut browser_panels = HashMap::from([(browser_pages[0].0, panels[0].clone())]);
        for (id, page) in browser_pages.iter().skip(1) {
            let panel = cx.new(|cx| {
                WorkspacePanel::new(
                    WorkspaceContent::Browser {
                        page: page.clone(),
                        tabs: browser_page.clone(),
                    },
                    cx,
                )
            });
            browser_panels.insert(*id, panel);
        }
        skin.set_close_button_visible(true, cx);
        skin.set_split_divider_line_visible(true, cx);
        dock.update(cx, |area, cx| {
            let center = panels[..3]
                .iter()
                .fold(DockLayout::tabs(), |layout, panel| {
                    layout.panel_view(panel_handle(panel.clone()), cx)
                });
            area.set_center(center, window, cx);
        });
        if let Some(state) = saved.as_ref() {
            for (&id, panel) in &browser_panels {
                register_workspace_panel(&format!("MagnetBrowser-{id}"), panel.clone(), cx);
            }
            for (name, panel) in [
                ("MagnetGraph", panels[1].clone()),
                ("MagnetTags", panels[2].clone()),
                ("MagnetSettings", panels[3].clone()),
                ("MagnetInspector", inspector_panel.clone()),
                ("MagnetLocalGraph", local_graph_panel.clone()),
            ] {
                register_workspace_panel(name, panel, cx);
            }
            dock.update(cx, |area, cx| {
                let _ = area.load(state.dock.clone(), window, cx);
                // Settings used to be a workspace tab; it now opens in its own window.
                area.remove_panel(panels[3].clone(), window, cx);
                // Older workspaces stored these as window-wide docks.
                area.remove_panel(inspector_panel.clone(), window, cx);
                area.remove_panel(local_graph_panel.clone(), window, cx);
                let mut right_panels = Vec::new();
                if let Some(tree) = area.layout(DockPlacement::Right) {
                    tree.root().walk(&mut |node| {
                        if let PaneRef::Tabs { panels, .. } = node.kind() {
                            right_panels.extend(panels.iter().copied());
                        }
                    });
                }
                area.remove_dock(DockPlacement::Right, window, cx);
                for panel in panels.iter().chain(browser_panels.values()) {
                    if panel.entity_id() == panels[3].entity_id() {
                        continue;
                    }
                    let id = PanelId::from(panel.entity_id());
                    if right_panels.contains(&id) && area.panel(id).is_none() {
                        area.add_panel_view(
                            panel_handle(panel.clone()),
                            DockPlacement::Center,
                            None,
                            window,
                            cx,
                        );
                    }
                }
            });
        }
        let dock_subscription =
            cx.subscribe_in(&dock, window, |this: &mut AppRoot, _, event, window, cx| {
                if matches!(event, DockEvent::LayoutChanged) {
                    this.sync_dock(window, cx);
                }
            });
        let active_panels = active_workspace_panels(dock.read(cx));
        let open_aux_pages = [(Page::Graph, 1), (Page::Tags, 2)].into_iter()
            .filter(|(_, index)| dock.read(cx).panel(PanelId::from(panels[*index].entity_id())).is_some())
            .map(|(page, _)| page).collect();
        let current_page = saved
            .as_ref()
            .map_or(Page::Browser, |state| match state.page {
                Page::Settings => Page::Browser,
                page => page,
            });
        if current_page == Page::Graph {
            graph_page.update(cx, |graph, cx| graph.set_active(true, cx));
        }
        let root = cx.entity().downgrade();
        let main_window = window.window_handle();
        let quit_subscription = cx.on_app_quit(move |root, cx| {
            crate::mcp::stop();
            if let Some(handle) = main_window.downcast::<Root>() {
                let _ = handle.update(cx, |_, window, cx| root.save_workspace(window, cx));
            }
            async {}
        });
        window.on_window_should_close(cx, move |window, cx| {
            crate::mcp::stop();
            let _ = root.update(cx, |root, cx| {
                root.save_workspace(window, cx);
                if let Some(settings) = root.settings_window.take() {
                    let _ = cx.update_window(settings, |_, window, _| window.remove_window());
                }
            });
            true
        });
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |root, cx| {
            let _ = root.update(cx, |root, _| root.update_scan_icon());
            loop {
                executor.timer(std::time::Duration::from_secs(2)).await;
                if root
                    .update_in(cx, |root, window, cx| {
                        if let Some(core) = &root.core { crate::mcp::sync(core); }
                        root.update_scan_icon();
                        root.save_workspace(window, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let mcp_executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |root, cx| {
            loop {
                mcp_executor.timer(std::time::Duration::from_millis(150)).await;
                if root.update_in(cx, |root, window, cx| root.poll_mcp(window, cx)).is_err() { break; }
            }
        }).detach();
        let appearance_subscription = window.observe_window_appearance(|window, cx| {
            if ThemePreference::current(cx) == ThemePreference::System {
                Theme::change(ThemeMode::from(window.appearance()), Some(window), cx);
            }
        });
        Self {
            core: core.clone(),
            mcp_endpoint: crate::mcp::listening_endpoint(),
            startup_error,
            settings: AppSettings {
                sidebar_collapsed: saved
                    .as_ref()
                    .map_or(initial_sidebar.unwrap_or(window.viewport_size().width < px(760.)), |state| {
                        state.sidebar_collapsed
                    }),
            },
            current_page,
            inspector_context,
            browser_page,
            _browser_subscription: browser_subscription,
            tags_page,
            graph_page,
            _graph_subscription: graph_subscription,
            _graph_navigation_subscription: graph_navigation_subscription,
            _quit_subscription: quit_subscription,
            _appearance_subscription: appearance_subscription,
            _bookmarks_subscription: bookmarks_subscription,
            settings_page,
            settings_window: None,
            settings_opening: false,
            dock,
            panels,
            browser_panels,
            closed_tabs: Vec::new(),
            open_aux_pages,
            active_panels,
            _dock_subscription: dock_subscription,
            _skin: skin,
            compact_sidebar: window.viewport_size().width < px(760.),
            sidebar_before_compact: (window.viewport_size().width < px(760.)).then_some(false),
        }
    }

    pub(crate) fn open_wizard(
        &mut self,
        mode: WizardMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let main = window.window_handle();
        // Render in the main window's dialog layer. Native sheets depend on the
        // platform's current main window, which may not exist during startup.
        let wizard = cx.new(|cx| LibraryWizard::new(core, main, mode, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title("Library setup")
                .centered()
                .width(px(560.))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(wizard.clone())
        });
        cx.notify();
    }

    pub(crate) fn wizard_closed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser_page.update(cx, |page, cx| page.refresh(cx));
        self.tags_page.update(cx, |page, cx| page.refresh(cx));
        self.graph_page.update(cx, |page, cx| page.refresh(cx));
        self.settings_page
            .update(cx, |page, cx| page.refresh(window, cx));
        if let Some(handle) = self.settings_window.and_then(|h| h.downcast::<Root>()) {
            let _ = handle.update(cx, |root, window, cx| {
                if let Ok(settings) = root.view().clone().downcast::<SettingsWindow>() {
                    settings.update(cx, |settings, cx| {
                        settings
                            .page
                            .update(cx, |page, cx| page.refresh(window, cx));
                    });
                }
            });
        }
        cx.notify();
    }

    pub(crate) fn open_new_browser_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser_page
            .update(cx, |tabs, cx| tabs.add(window, cx));
        self.sync_browser_panels(window, cx);
    }

    fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.closed_tabs.pop() else { return };
        match tab {
            ClosedTab::Browser(state) => {
                self.browser_page.update(cx, |tabs, cx| tabs.reopen(&state, window, cx));
                self.sync_browser_panels(window, cx);
            }
            ClosedTab::Page(page) => self.set_page(page, window, cx),
        }
        cx.notify();
    }

    fn remember_closed_tab(&mut self, tab: ClosedTab) {
        self.closed_tabs.push(tab);
        if self.closed_tabs.len() > 20 { self.closed_tabs.remove(0); }
    }

    pub(crate) fn page_is_open(&self, page: Page, cx: &App) -> bool {
        self.dock
            .read(cx)
            .panel(PanelId::from(self.panels[panel_for(page)].entity_id()))
            .is_some()
    }

    pub(crate) fn edit_tag(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.tags_page.update(cx, |page, cx| {
            page.refresh(cx);
            page.select(id, window, cx);
        });
        self.set_page(Page::Tags, window, cx);
    }

    pub(crate) fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == Page::Settings {
            self.open_settings(window, cx);
            return;
        }
        let panel = if page == Page::Browser {
            self.browser_panels
                .get(&self.browser_page.read(cx).active_id())
                .cloned()
                .unwrap_or_else(|| self.panels[0].clone())
        } else {
            self.panels[panel_for(page)].clone()
        };
        let id = PanelId::from(panel.entity_id());
        if page == Page::Graph && self.dock.read(cx).panel(id).is_none() {
            self.apply_default_tab_layout(&panel, crate::layout_presets::LayoutContext::Graph, window, cx);
        }
        self.dock.update(cx, |dock, cx| {
            if dock.panel(id).is_some() {
                dock.select_panel(id, window, cx);
            } else {
                dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
                dock.select_panel(id, window, cx);
            }
        });
        self.active_panels = active_workspace_panels(self.dock.read(cx));
        if matches!(page, Page::Graph | Page::Tags) && !self.open_aux_pages.contains(&page) {
            self.open_aux_pages.push(page);
        }
        self.activate_page(page, window, cx);
    }

    fn apply_default_tab_layout(
        &mut self,
        panel: &Entity<WorkspacePanel>,
        context: crate::layout_presets::LayoutContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.core.as_ref().and_then(|core| crate::layout_presets::default_state(core, context)) else { return };
        let sidebar = state.sidebar_collapsed;
        panel.update(cx, |panel, cx| panel.set_new_tab_layout(state, window, cx));
        if let Some(collapsed) = sidebar { self.restore_sidebar_layout(collapsed, cx); }
    }

    fn sync_browser_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pages = self.browser_page.read(cx).pages();
        for (id, page) in pages {
            if self.browser_panels.contains_key(&id) {
                continue;
            }
            let panel = cx.new(|cx| {
                WorkspacePanel::new(
                    WorkspaceContent::Browser {
                        page,
                        tabs: self.browser_page.clone(),
                    },
                    cx,
                )
            });
            self.apply_default_tab_layout(&panel, crate::layout_presets::LayoutContext::Browser, window, cx);
            self.browser_panels.insert(id, panel.clone());
            let panel_id = PanelId::from(panel.entity_id());
            self.dock.update(cx, |dock, cx| {
                dock.add_panel_view(panel_handle(panel), DockPlacement::Center, None, window, cx);
                dock.select_panel(panel_id, window, cx);
            });
            self.browser_page
                .update(cx, |tabs, cx| tabs.select_id(id, cx));
            self.active_panels = active_workspace_panels(self.dock.read(cx));
            self.activate_page(Page::Browser, window, cx);
        }
    }

    fn page_for_panel(&self, id: PanelId) -> Option<Page> {
        if self
            .browser_panels
            .values()
            .any(|panel| PanelId::from(panel.entity_id()) == id)
        {
            return Some(Page::Browser);
        }
        [Page::Graph, Page::Tags, Page::Settings]
            .into_iter()
            .find(|page| PanelId::from(self.panels[panel_for(*page)].entity_id()) == id)
    }

    pub(crate) fn toggle_current_inspector(&mut self, cx: &mut Context<Self>) {
        let panel = if self.current_page == Page::Browser {
            self.browser_panels
                .get(&self.browser_page.read(cx).active_id())
                .cloned()
        } else {
            Some(self.panels[panel_for(self.current_page)].clone())
        };
        if let Some(panel) = panel {
            panel.update(cx, |panel, cx| panel.toggle_inspector(cx));
        }
        cx.notify();
    }

    fn sync_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = active_workspace_panels(self.dock.read(cx));
        let aux_now: Vec<_> = [(Page::Graph, 1), (Page::Tags, 2)].into_iter()
            .filter(|(_, index)| self.dock.read(cx).panel(PanelId::from(self.panels[*index].entity_id())).is_some())
            .map(|(page, _)| page).collect();
        let aux_closed: Vec<_> = self.open_aux_pages.iter().copied().filter(|page| !aux_now.contains(page)).collect();
        self.open_aux_pages = aux_now;
        for page in aux_closed { self.remember_closed_tab(ClosedTab::Page(page)); }
        let removed: Vec<_> = self
            .browser_panels
            .iter()
            .filter_map(|(&id, panel)| {
                self.dock
                    .read(cx)
                    .panel(PanelId::from(panel.entity_id()))
                    .is_none()
                    .then_some(id)
            })
            .collect();
        for id in removed {
            if let Some(state) = self.browser_page.read(cx).saved_tab(id, cx) {
                self.remember_closed_tab(ClosedTab::Browser(state));
            }
            self.browser_panels.remove(&id);
            self.browser_page.update(cx, |tabs, cx| tabs.close(id, cx));
        }
        let selected = active
            .iter()
            .copied()
            .find(|id| !self.active_panels.contains(id) && self.page_for_panel(*id).is_some())
            .or_else(|| {
                active
                    .iter()
                    .copied()
                    .find(|id| self.page_for_panel(*id) == Some(self.current_page))
            })
            .or_else(|| {
                active
                    .iter()
                    .copied()
                    .find(|id| self.page_for_panel(*id).is_some())
            });
        self.active_panels = active;
        if let Some(id) = selected {
            if let Some((&tab_id, _)) = self
                .browser_panels
                .iter()
                .find(|(_, panel)| PanelId::from(panel.entity_id()) == id)
            {
                self.browser_page
                    .update(cx, |tabs, cx| tabs.select_id(tab_id, cx));
            }
            if let Some(page) = self.page_for_panel(id) {
                self.activate_page(page, window, cx);
            }
        }
        cx.notify();
    }

    fn activate_page(&mut self, page: Page, _window: &mut Window, cx: &mut Context<Self>) {
        if self.current_page != page {
            let was_graph = self.current_page == Page::Graph;
            let refresh_suggestions = matches!(self.current_page, Page::Tags | Page::Settings);
            self.current_page = page;
            self.inspector_context.update(cx, |context, cx| {
                context.0 = page;
                cx.notify();
            });
            if refresh_suggestions {
                self.browser_page
                    .update(cx, |tabs, cx| tabs.refresh_tag_metadata(cx));
            }
            if was_graph || page == Page::Graph {
                self.graph_page
                    .update(cx, |graph, cx| graph.set_active(page == Page::Graph, cx));
            }
            match page {
                Page::Browser => self
                    .browser_page
                    .update(cx, |tabs, cx| tabs.refresh_if_library_changed(cx)),
                Page::Graph => {}
                Page::Tags => self.tags_page.update(cx, |page, cx| page.refresh(cx)),
                Page::Settings => {}
            }
            cx.notify()
        }
    }
}

fn active_workspace_panels(dock: &DockArea) -> Vec<PanelId> {
    let mut active = Vec::new();
    for placement in [
        DockPlacement::Center,
        DockPlacement::Left,
        DockPlacement::Right,
        DockPlacement::Bottom,
    ] {
        if let Some(tree) = dock.layout(placement) {
            tree.root().walk(&mut |node| {
                if let PaneRef::Tabs { panels, active_ix } = node.kind()
                    && let Some(id) = panels.get(active_ix)
                {
                    active.push(*id);
                }
            });
        }
    }
    active
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if window.is_window_active() {
            menu::sync(self.menu_state(cx), cx);
        }
        let compact_sidebar = window.viewport_size().width < px(760.);
        if self.compact_sidebar != compact_sidebar {
            let sidebar_changed = self.compact_sidebar != compact_sidebar;
            self.compact_sidebar = compact_sidebar;
            let main = window.window_handle();
            cx.defer(move |cx| {
                update_app(main, cx, |root, _, cx| {
                    if sidebar_changed && compact_sidebar {
                        if root.sidebar_before_compact.is_none() {
                            root.sidebar_before_compact = Some(root.settings.sidebar_collapsed);
                            root.settings.sidebar_collapsed = true;
                        }
                    } else if sidebar_changed {
                        if let Some(previous) = root.sidebar_before_compact.take() {
                            root.settings.sidebar_collapsed = previous;
                        }
                    }
                    cx.notify();
                });
            });
        }
        menu::workspace_actions(div(), cx)
            .size_full()
            .text_size(px(crate::pages::typography(cx).ui as f32))
            .key_context(match self.current_page {
                Page::Browser => "MagnetWorkspace magnet_page = browser",
                Page::Graph => "MagnetWorkspace magnet_page = graph",
                Page::Tags => "MagnetWorkspace magnet_page = tags",
                Page::Settings => "MagnetWorkspace magnet_page = settings",
            })
            .flex()
            .flex_col()
            .child(
                TitleBar::new().child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .pr_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    img("app-icon.png")
                                        .w(px(22.))
                                        .h(px(22.))
                                        .flex_shrink_0()
                                        .object_fit(ObjectFit::Contain),
                                )
                                .child(div().text_size(px(crate::pages::typography(cx).ui as f32)).child("Magnet")),
                        )
                        .child(
                            Button::new("titlebar-settings")
                                .ghost()
                                .icon(Icon::default().path("icons/settings.svg"))
                                .accessibility_label("Settings")
                                .tooltip("Settings")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings(window, cx)
                                })),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .items_stretch()
                    .bg(cx.theme().background)
                    .child(
                        div().relative().h_full().flex_shrink_0().child(
                            Sidebar::new("sidebar")
                                .side(Side::Left)
                                .bg(cx.theme().background)
                                .collapsible(true)
                                .collapsed(self.settings.sidebar_collapsed)
                                .gap_2()
                                .header(div().flex().w_full()
                                    .when(self.settings.sidebar_collapsed, |header| header.justify_center())
                                    .when(!self.settings.sidebar_collapsed, |header| header.justify_end())
                                    .child(
                                    SidebarToggleButton::new()
                                        .collapsed(self.sidebar_collapsed())
                                        .accessibility_label(if self.settings.sidebar_collapsed { "Show sidebar" } else { "Hide sidebar" })
                                        .on_click({
                                            let root = cx.entity().downgrade();
                                            move |_, window, cx| {
                                                let root = root.clone();
                                                window.defer(cx, move |_, cx| {
                                                    let _ = root.update(cx, |root, cx| root.toggle_sidebar(cx));
                                                });
                                            }
                                        }),
                                ))
                                .child(
                                    SidebarGroup::new("Library").children([
                                        SidebarMenuItem::new("Browser")
                                            .my(px(3.))
                                            .icon(Icon::default().path("icons/folders.svg"))
                                            .active(self.current_page == Page::Browser)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_page(Page::Browser, window, cx);
                                            })),
                                        SidebarMenuItem::new("Graph")
                                            .my(px(3.))
                                            .icon(Icon::default().path("icons/network.svg"))
                                            .active(self.current_page == Page::Graph)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.set_page(Page::Graph, window, cx);
                                            })),
                                    ]),
                                )
                                .child(
                                    SidebarGroup::new("Manage").children([SidebarMenuItem::new(
                                        "Tag Manager",
                                    )
                                    .my(px(3.))
                                    .icon(Icon::default().path("icons/tags.svg"))
                                    .active(self.current_page == Page::Tags)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_page(Page::Tags, window, cx);
                                    }))]),
                                )
                                .child(self.bookmark_group(cx)),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(
                                if let Some(error) = &self.startup_error {
                                    div()
                                        .p_4()
                                        .child(Alert::error(
                                            "startup-error",
                                            format!("Core initialization failed: {error}"),
                                        ))
                                        .into_any_element()
                                } else if self.core.as_ref().is_some_and(|c| {
                                    c.get_root_directory().ok().flatten().is_none()
                                }) {
                                    div()
                                        .size_full()
                                        .flex()
                                        .flex_col()
                                        .gap_3()
                                        .p_5()
                                        .child("Set up your first library to continue.")
                                        .child(control!(
                                            "setup-library",
                                            "Open library wizard",
                                            cx.listener(|this, _, window, cx| this.open_wizard(
                                                WizardMode::Initial,
                                                window,
                                                cx
                                            ))
                                        ))
                                        .into_any_element()
                                } else {
                                    self.dock.clone().into_any_element()
                                },
                            ))
                            .child({
                                let (count, state) = self.browser_page.read(cx).status_summary(cx);
                                let browser = self.current_page == Page::Browser;
                                StatusBar::new()
                                    .left(if browser {
                                        count
                                    } else if self.current_page == Page::Graph {
                                        self.graph_page.read(cx).status_counts()
                                    } else {
                                        "".into()
                                    })
                                    .child(if browser {
                                        state
                                    } else if self.current_page == Page::Graph {
                                        self.graph_page.read(cx).status_details()
                                    } else {
                                        format!("{:?}", self.current_page)
                                    })
                                    .right({
                                        let pending = self.browser_page.read(cx).inspector().read(cx).pending_thumbnails();
                                        div().flex().items_center().gap_1().when(pending > 0, |el| {
                                            el.child(Icon::default().path("icons/activity.svg"))
                                                .child(format!("Generating thumbnails · {pending} pending"))
                                        })
                                    })
                                    .right(if browser {
                                        let page = self.browser_page.read(cx).inspector();
                                        let (can_scan, scanning) = page.read(cx).scan_controls();
                                        let (active, failed, blink, scan_error) = page.read(cx).scan_indicator();
                                        let scan_color = if failed { cx.theme().danger } else { cx.theme().foreground };
                                        let refresh = page.clone();
                                        let scan = page.clone();
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                Button::new("status-refresh")
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(
                                                        Icon::default()
                                                            .path("icons/refresh-cw.svg"),
                                                    )
                                                    .accessibility_label("Refresh")
                                                    .tooltip("Refresh")
                                                    .on_click(move |_, _, cx| {
                                                        refresh
                                                            .update(cx, |page, cx| page.refresh(cx))
                                                    }),
                                            )
                                            .when(can_scan, |el| {
                                                el.child(
                                            Button::new("status-scan")
                                                .ghost()
                                                .xsmall()
                                                .icon(Icon::default().path("icons/scan.svg")
                                                    .text_color(scan_color)
                                                    .opacity(if active && !blink { 0.25 } else { 1. }))
                                                .accessibility_label(if scanning {
                                                    "Cancel scan"
                                                } else {
                                                    "Scan library"
                                                })
                                                .tooltip(scan_error.unwrap_or_else(|| if scanning {
                                                    "Cancel scan".into()
                                                } else {
                                                    "Scan library".into()
                                                }))
                                                .on_click(cx.listener(move |root, _, _, cx| {
                                                    scan.update(cx, |page, cx| {
                                                        if scanning {
                                                            page.cancel_scan(cx)
                                                        } else {
                                                            page.start_scan(cx)
                                                        }
                                                    });
                                                    root.update_scan_icon();
                                                })),
                                        )
                                            })
                                            .into_any_element()
                                    } else {
                                        div().into_any_element()
                                    })
                                    .when_some(self.mcp_endpoint.as_ref(), |bar, endpoint| {
                                        bar.right(
                                            Button::new("status-mcp")
                                                .ghost()
                                                .xsmall()
                                                .icon(Icon::default().path("icons/radio.svg")
                                                    .text_color(cx.theme().success))
                                                .accessibility_label("MCP server enabled")
                                                .tooltip(format!("MCP server listening at {endpoint}"))
                                                .on_click(cx.listener(|root, _, window, cx| root.open_settings(window, cx))),
                                        )
                                    })
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{AppRoot, Page, PanelId};
    use gpui_kit::gpui::{Modifiers, px, size};
    use gpui_kit::{
        AppContext, TestAppContext,
        component::{Root, WindowExt, dock::DockPlacement},
        test::TestWindowExt,
    };
    use magnet_core::{MagnetCore, paths::CorePaths};
    use std::sync::Arc;

    #[gpui_kit::test]
    fn dock_layout_can_be_restored_in_another_browser_tab(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        std::fs::create_dir_all(&folder).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Workspace", folder.to_str().unwrap())
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| AppRoot::with_core(Some(core.clone()), None, window, cx));
            Root::new(app, window, cx)
        });
        cx.run_until_parked();
        let app = cx.update(|_, cx| root.read(cx).view().clone().downcast::<AppRoot>().unwrap());
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.open_new_browser_tab(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let app = app.read(cx);
            let first = app.browser_panels[&0].clone();
            let second = app.browser_panels[&1].clone();
            let mut state = first
                .read(cx)
                .inspector_state(cx)
                .expect("first tab has a dock");
            state.visible = false;
            assert!(second.update(cx, |panel, cx| {
                panel.apply_inspector_state(state, window, cx)
            }));
            assert!(!second.read(cx).inspector_visible());
            assert!(first.read(cx).inspector_visible());
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn workspace_restores_tabs_and_layout(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        let sub = folder.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let sub = std::fs::canonicalize(sub).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Workspace", folder.to_str().unwrap())
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| AppRoot::with_core(Some(core.clone()), None, window, cx));
            Root::new(app, window, cx)
        });
        cx.run_until_parked();
        let app = cx.update(|_, cx| root.read(cx).view().clone().downcast::<AppRoot>().unwrap());
        cx.update(|window, cx| {
            let tabs = app.read(cx).browser_page.clone();
            tabs.update(cx, |tabs, cx| tabs.add(window, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let page = app.read(cx).browser_page.read(cx).inspector();
            page.update(cx, |page, cx| {
                page.open_location(Some(sub.to_string_lossy().into_owned()), cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| app.read(cx).save_workspace(window, cx));
        let state = crate::workspace_state::WorkspaceState::load(core.data_dir())
            .expect("saved workspace is valid");
        assert_eq!(state.tabs.len(), 2);
        let restored = cx.update(|window, cx| {
            cx.new(|cx| AppRoot::with_core(Some(core.clone()), None, window, cx))
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let restored = restored.read(cx);
            assert_eq!(restored.browser_page.read(cx).count(), 2);
            assert_eq!(restored.browser_page.read(cx).active_id(), state.active_tab);
            assert_eq!(
                restored
                    .browser_page
                    .read(cx)
                    .inspector()
                    .read(cx)
                    .location()
                    .as_deref(),
                sub.to_str()
            );
            assert!(
                restored
                    .dock
                    .read(cx)
                    .panel(PanelId::from(
                        restored.browser_panels[&state.active_tab].entity_id()
                    ))
                    .is_some()
            );
        });
    }

    #[gpui_kit::test]
    fn setup_opens_in_main_window_and_can_reopen(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let core =
            Arc::new(MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path())).unwrap());
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| AppRoot::with_core(Some(core.clone()), None, window, cx));
            Root::new(app, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(window.has_active_dialog(cx));
            window.click("cancel", cx);
            assert!(!window.has_active_dialog(cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("setup-library", cx);
            assert!(window.has_active_dialog(cx));
        });
    }

    #[gpui_kit::test]
    fn workspace_tabs_and_inspector(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("files");
        std::fs::create_dir_all(&folder).unwrap();
        let core = Arc::new(
            MagnetCore::open_with_paths(CorePaths::from_data_dir(temp.path().join("data")))
                .unwrap(),
        );
        core.configure_initial_library("Workspace", folder.to_str().unwrap())
            .unwrap();
        cx.update(gpui_kit::init);
        let (root, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| AppRoot::with_core(Some(core), None, window, cx));
            Root::new(app, window, cx)
        });
        cx.run_until_parked();
        for width in [800., 1280.] {
            cx.simulate_resize(size(px(width), px(800.)));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let toolbar = cx.debug_bounds("browser-toolbar").unwrap();
            let list = cx.debug_bounds("browser-list").unwrap();
            assert!(toolbar.right() <= px(width));
            assert!(list.right() <= px(width));
            assert!(
                list.size.height > px(0.),
                "toolbar={toolbar:?}, list={list:?}"
            );
        }
        let app = cx.update(|_, cx| root.read(cx).view().clone().downcast::<AppRoot>().unwrap());
        cx.update(|window, cx| {
            window.click("new-browser-tab", cx);
            window.click("toggle-inspector", cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let root = app.read(cx);
            assert_eq!(root.browser_panels.len(), 2);
            let first = PanelId::from(root.browser_panels[&0].entity_id());
            let second = PanelId::from(root.browser_panels[&1].entity_id());
            assert!(
                root.active_panels.contains(&second),
                "active={:?}, first={first:?}, second={second:?}, browser={}",
                root.active_panels,
                root.browser_page.read(cx).active_id()
            );
            let dock = root.dock.clone();
            dock.update(cx, |dock, cx| dock.select_panel(first, window, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).browser_page.read(cx).active_id(), 0);
        });
        cx.update(|window, cx| {
            assert!(!app.read(cx).dock.read(cx).has_dock(DockPlacement::Right));
            let first = app.read(cx).browser_panels[&0].clone();
            let second = app.read(cx).browser_panels[&1].clone();
            let first_visible = first.read(cx).inspector_visible();
            assert_ne!(first_visible, second.read(cx).inspector_visible());
            app.update(cx, |app, cx| app.set_page(Page::Graph, window, cx));
            assert_eq!(app.read(cx).current_page, Page::Graph);
            let graph = app.read(cx).panels[1].clone();
            let graph_visible = graph.read(cx).inspector_visible();
            app.update(cx, |app, cx| app.toggle_current_inspector(cx));
            assert_ne!(graph_visible, graph.read(cx).inspector_visible());
            app.update(cx, |app, cx| app.set_page(Page::Browser, window, cx));
            assert_eq!(first.read(cx).inspector_visible(), first_visible);
        });
        cx.run_until_parked();
        let collapsed = cx.update(|_, cx| app.read(cx).settings.sidebar_collapsed);
        let toggle = cx
            .debug_bounds("dock-tab-bar-menu-button")
            .unwrap()
            .center();
        cx.simulate_click(toggle, Modifiers::none());
        cx.run_until_parked();
        cx.simulate_keystrokes("down enter");
        cx.run_until_parked();
        cx.update(|_, cx| assert_ne!(app.read(cx).settings.sidebar_collapsed, collapsed));
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.click("titlebar-settings", cx);
            assert_eq!(app.read(cx).current_page, Page::Browser);
            let root = app.read(cx);
            assert!(
                root.dock
                    .read(cx)
                    .panel(PanelId::from(root.panels[3].entity_id()))
                    .is_none()
            );
        });
        cx.run_until_parked();
        let settings_window = cx.update(|_, cx| {
            app.read(cx)
                .settings_window
                .expect("settings window opened")
        });
        cx.update(|window, cx| window.click("titlebar-settings", cx));
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(app.read(cx).settings_window, Some(settings_window)));
        cx.update(|window, cx| {
            let root = app.read(cx);
            let dock = root.dock.clone();
            let first = root.browser_panels[&0].clone();
            let second = PanelId::from(root.browser_panels[&1].entity_id());
            dock.update(cx, |dock, cx| {
                dock.remove_panel(first, window, cx);
                dock.select_panel(second, window, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let root = app.read(cx);
            assert_eq!(root.browser_panels.len(), 1);
            assert_eq!(root.browser_page.read(cx).active_id(), 1);
            assert_eq!(root.current_page, Page::Browser);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let root = app.read(cx);
            let dock = root.dock.clone();
            let tags = PanelId::from(root.panels[2].entity_id());
            dock.update(cx, |dock, cx| dock.select_panel(tags, window, cx));
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(app.read(cx).current_page, Page::Tags);
            let dock = app.read(cx).dock.clone();
            let settings = app.read(cx).panels[3].clone();
            assert!(
                dock.read(cx)
                    .panel(PanelId::from(settings.entity_id()))
                    .is_none()
            );
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.set_page(Page::Settings, window, cx));
            let root = app.read(cx);
            assert_eq!(root.current_page, Page::Tags);
            assert!(
                root.dock
                    .read(cx)
                    .panel(PanelId::from(root.panels[3].entity_id()))
                    .is_none()
            );
        });
    }
}
