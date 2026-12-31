use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
use gpui_kit::gpui::*;

use crate::pages::{Page, browser::BrowserView};

macro_rules! commands {
    ($($name:ident),* $(,)?) => {
        actions!(magnet_menu, [$($name),*]);

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub(crate) enum Command { $($name,)* Undo, Redo, SelectAll }

        fn register(cx: &mut App) {
            $(cx.on_action(|_: &$name, cx| dispatch(cx, Command::$name));)*
        }
    };
}

commands!(
    About, Settings, Hide, HideOthers, ShowAll, NewTab, OpenFolder, CloseTab,
    Refresh, TagManager, ScanLibrary, Icons, List, Gallery, ToggleSidebar,
    ToggleInformation, Graph, Layouts, Back, Forward, Parent, GoToFolder,
    Minimize, Zoom, BringAllToFront, Help, Shortcuts, LibraryInfo,
);

actions!(magnet_app, [Quit]);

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
    pub settings_window: bool,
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
        I::separator(),
        I::action("Hide Magnet", Hide),
        I::action("Hide Others", HideOthers),
        I::action("Show All", ShowAll),
        I::separator(),
        I::action("Quit Magnet", Quit),
    ]);
    let file = Menu::new("File").items([
        I::action("New Browser Tab", NewTab).disabled(!workspace),
        I::action("Open Folder…", OpenFolder).disabled(!browser || !s.has_library),
        I::action("Close Tab", CloseTab).disabled(!s.can_close),
        I::separator(),
        I::action("Refresh", Refresh).disabled(!browser && !graph),
        I::action("Scan Library", ScanLibrary).disabled(!browser || !s.has_library || s.scanning),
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
    ]);
    let navigate = Menu::new("Navigate").items([
        I::action("Back", Back).disabled(!browser || !s.can_back),
        I::action("Forward", Forward).disabled(!browser || !s.can_forward),
        I::action("Parent Folder", Parent).disabled(!browser || !s.can_up),
        I::action("Go to Folder…", GoToFolder).disabled(!browser),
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
    vec![app, file, edit, view, navigate, window, help]
}

pub fn set_menu(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Undo, cx| dispatch(cx, Command::Undo));
    cx.on_action(|_: &Redo, cx| dispatch(cx, Command::Redo));
    cx.on_action(|_: &SelectAll, cx| dispatch(cx, Command::SelectAll));
    register(cx);
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", Settings, None),
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-o", OpenFolder, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-r", Refresh, None),
        KeyBinding::new("cmd-1", Icons, None),
        KeyBinding::new("cmd-2", List, None),
        KeyBinding::new("cmd-3", Gallery, None),
        KeyBinding::new("cmd-[", Back, None),
        KeyBinding::new("cmd-]", Forward, None),
        KeyBinding::new("cmd-shift-g", GoToFolder, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
    ]);
    sync(State::default(), cx);
}
