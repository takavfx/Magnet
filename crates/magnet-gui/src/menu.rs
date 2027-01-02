use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::gpui::*;

use crate::pages::{Page, browser::BrowserView};

#[path = "shortcuts.rs"]
pub(crate) mod shortcuts;

macro_rules! commands {
    ($($name:ident),* $(,)?) => {
        actions!(magnet_menu, [$($name),*]);

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Command { $($name,)* Undo, Redo, SelectAll }

        fn register(cx: &mut App) {
            $(cx.on_action(|_: &$name, cx| dispatch(cx, Command::$name));)*
        }

        pub(crate) fn workspace_actions(
            root: Div,
            cx: &mut Context<crate::app::AppRoot>,
        ) -> Div {
            let root = root
                .on_action(cx.listener(|app, _: &Undo, window, cx| app.handle_menu(Command::Undo, window, cx)))
                .on_action(cx.listener(|app, _: &Redo, window, cx| app.handle_menu(Command::Redo, window, cx)))
                .on_action(cx.listener(|app, _: &SelectAll, window, cx| app.handle_menu(Command::SelectAll, window, cx)))
                .on_action(cx.listener(|app, _: &RefreshFunctionKey, window, cx| app.handle_menu(Command::Refresh, window, cx)));
            $(let root = root.on_action(cx.listener(|app, _: &$name, window, cx| {
                app.handle_menu(Command::$name, window, cx);
            }));)*
            root
        }
    };
}

commands!(
    About, Settings, Hide, HideOthers, ShowAll, NewTab, OpenFolder, CloseTab, ReopenClosedTab,
    Refresh, TagManager, ScanLibrary, Icons, List, Gallery, ToggleSidebar,
    ToggleInformation, Graph, Layouts, Back, Forward, Parent, GoToFolder,
    Minimize, Zoom, BringAllToFront, Help, Shortcuts, LibraryInfo,
    ApplyTags, OpenSelected, OpenSelectedTab, MoveFiles, TrashFiles, DeselectFiles,
    ToggleTagFilters, ClearTagFilters, IncludeSubfolders, BookmarkFolder,
    NextBrowserTab, PreviousBrowserTab, GraphZoomIn, GraphZoomOut, GraphResetZoom,
    CreateTag, CreateChildTag, DeleteTag, ExpandTags, CollapseTags,
);

actions!(magnet_app, [Quit]);
actions!(magnet_menu, [RefreshFunctionKey]);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub page: Option<Page>,
    pub view: Option<BrowserView>,
    pub sidebar: bool,
    pub information: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub can_up: bool,
    pub has_library: bool,
    pub scanning: bool,
    pub can_close: bool,
    pub can_reopen: bool,
    pub settings_window: bool,
    pub selected_files: usize,
    pub has_tag_filters: bool,
    pub selected_tag: bool,
    pub browser_tabs: usize,
}

pub(crate) fn settings_actions(root: Div) -> Div {
    root.on_action(|_: &CloseTab, window, _| window.remove_window())
        .on_action(|_: &Minimize, window, _| window.minimize_window())
        .on_action(|_: &Zoom, window, _| window.zoom_window())
        .on_action(|_: &About, window, cx| crate::app::show_menu_dialog(Command::About, None, window, cx))
        .on_action(|_: &Help, window, cx| crate::app::show_menu_dialog(Command::Help, None, window, cx))
        .on_action(|_: &Shortcuts, window, cx| crate::app::show_menu_dialog(Command::Shortcuts, None, window, cx))
        .on_action(|_: &Settings, window, _| window.activate_window())
}

#[derive(Default)]
struct MenuCache(Option<State>);
impl Global for MenuCache {}

fn dispatch(cx: &mut App, command: Command) {
    crate::app::dispatch_menu(cx, command);
}

pub(crate) fn sync(state: State, cx: &mut App) {
    if cx.try_global::<MenuCache>().and_then(|cache| cache.0) == Some(state) {
        return;
    }
    cx.set_global(MenuCache(Some(state)));
    cx.set_menus(menus(state));
}

fn menus(s: State) -> Vec<Menu> {
    use MenuItem as I;
    let browser = s.page == Some(Page::Browser) && !s.settings_window;
    let graph = s.page == Some(Page::Graph) && !s.settings_window;
    let workspace = !s.settings_window;
    let app = Menu::new("Magnet").items([
        I::action("About Magnet", About),
        I::separator(),
        I::action("Settings…", Settings),
        I::separator(),
        I::os_submenu("Services", SystemMenuType::Services),
        #[cfg(target_os = "macos")]
        I::separator(),
        #[cfg(target_os = "macos")]
        I::action("Hide Magnet", Hide),
        #[cfg(target_os = "macos")]
        I::action("Hide Others", HideOthers),
        #[cfg(target_os = "macos")]
        I::action("Show All", ShowAll),
        I::separator(),
        I::action("Quit Magnet", Quit),
    ]);
    let file = Menu::new("File").items([
        I::action("New Browser Tab", NewTab).disabled(!workspace),
        I::action("Open Folder…", OpenFolder).disabled(!workspace || !s.has_library),
        I::action("Close Tab", CloseTab).disabled(!s.can_close),
        I::action("Reopen Closed Tab", ReopenClosedTab).disabled(!workspace || !s.can_reopen),
        I::separator(),
        I::action("Open in New Tab", OpenSelectedTab).disabled(!browser || s.selected_files != 1),
        I::action("Open in Default App", OpenSelected).disabled(!browser || s.selected_files != 1),
        I::action("Move Files…", MoveFiles).disabled(!browser || s.selected_files == 0),
        I::action("Move to Trash…", TrashFiles).disabled(!browser || s.selected_files == 0),
        I::separator(),
        I::action("Refresh", Refresh).disabled(!workspace),
        I::action("Scan Library", ScanLibrary).disabled(!workspace || !s.has_library || s.scanning),
        I::separator(),
        I::action("Tag Manager", TagManager).disabled(!workspace),
    ]);
    let edit = Menu::new("Edit").items([
        I::os_action("Undo", Undo, OsAction::Undo),
        I::os_action("Redo", Redo, OsAction::Redo),
        I::separator(),
        I::os_action("Cut", Cut, OsAction::Cut),
        I::os_action("Copy", Copy, OsAction::Copy),
        I::os_action("Paste", Paste, OsAction::Paste),
        I::os_action("Select All", SelectAll, OsAction::SelectAll),
    ]);
    let view = Menu::new("View").items([
        I::action("Icons", Icons).disabled(!browser).checked(s.view == Some(BrowserView::Icons)),
        I::action("List", List).disabled(!browser).checked(s.view == Some(BrowserView::List)),
        I::action("Gallery", Gallery).disabled(!browser).checked(s.view == Some(BrowserView::Gallery)),
        I::separator(),
        I::action(if s.sidebar { "Hide Sidebar" } else { "Show Sidebar" }, ToggleSidebar).disabled(!workspace),
        I::action(if s.information { "Hide Information" } else { "Show Information" }, ToggleInformation).disabled(!workspace),
        I::action("Graph", Graph).disabled(!workspace).checked(graph),
        I::action("Layout Presets…", Layouts).disabled(!browser && !graph),
        I::separator(),
        I::action("Toggle Tag Filters", ToggleTagFilters).disabled(!browser),
        I::action("Include Subfolders", IncludeSubfolders).disabled(!browser),
        I::action("Graph Zoom In", GraphZoomIn).disabled(!graph),
        I::action("Graph Zoom Out", GraphZoomOut).disabled(!graph),
        I::action("Reset Graph Zoom", GraphResetZoom).disabled(!graph),
    ]);
    let navigate = Menu::new("Navigate").items([
        I::action("Back", Back).disabled(!browser || !s.can_back),
        I::action("Forward", Forward).disabled(!browser || !s.can_forward),
        I::action("Parent Folder", Parent).disabled(!browser || !s.can_up),
        I::action("Go to Folder…", GoToFolder).disabled(!workspace || !s.has_library),
        I::action("Next Browser Tab", NextBrowserTab).disabled(s.browser_tabs < 2 || !workspace),
        I::action("Previous Browser Tab", PreviousBrowserTab).disabled(s.browser_tabs < 2 || !workspace),
        I::action("Bookmark Folder", BookmarkFolder).disabled(!browser || !s.has_library),
    ]);
    let tags = Menu::new("Tags").items([
        I::action("Apply Tags…", ApplyTags).disabled(!browser || s.selected_files == 0),
        I::action("Clear Tag Filters", ClearTagFilters).disabled(!browser || !s.has_tag_filters),
        I::action("Deselect Files", DeselectFiles).disabled(!browser || s.selected_files == 0),
        I::separator(),
        I::action("Create Tag…", CreateTag).disabled(s.page != Some(Page::Tags) || !workspace),
        I::action("Create Child Tag…", CreateChildTag).disabled(!s.selected_tag || !workspace),
        I::action("Delete Tag…", DeleteTag).disabled(!s.selected_tag || !workspace),
        I::action("Expand Tag Tree", ExpandTags).disabled(s.page != Some(Page::Tags) || !workspace),
        I::action("Collapse Tag Tree", CollapseTags).disabled(s.page != Some(Page::Tags) || !workspace),
    ]);
    let window = Menu::new("Window").items([
        I::action("Minimize", Minimize),
        I::action("Zoom", Zoom),
        I::separator(),
        I::action("Bring All to Front", BringAllToFront),
    ]);
    let help = Menu::new("Help").items([
        I::action("Magnet Help", Help),
        I::action("Keyboard Shortcuts", Shortcuts),
        I::separator(),
        I::action("About Library", LibraryInfo).disabled(!s.has_library),
    ]);
    vec![app, file, edit, view, navigate, tags, window, help]
}

pub fn set_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Undo, cx| dispatch(cx, Command::Undo));
    cx.on_action(|_: &Redo, cx| dispatch(cx, Command::Redo));
    cx.on_action(|_: &SelectAll, cx| dispatch(cx, Command::SelectAll));
    cx.on_action(|_: &RefreshFunctionKey, cx| dispatch(cx, Command::Refresh));
    register(cx);
    shortcuts::initialize(cx);
    sync(State::default(), cx);
}
