use super::*;
use magnet_core::paths::CorePaths;
use serde::{Deserialize, Serialize};
use std::rc::Rc;
use std::{collections::BTreeMap, path::PathBuf};

pub(crate) struct ShortcutSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub default: Option<&'static str>,
    action: fn() -> Box<dyn Action>,
}

impl ShortcutSpec {
    pub(crate) fn available(&self) -> bool {
        cfg!(target_os = "macos") || !matches!(self.id, "Hide" | "HideOthers" | "ShowAll")
    }

    fn context_expression(&self) -> Option<&'static str> {
        Some(match self.id {
            "TrashFiles" | "Parent" => "MagnetFileSelection",
            "OpenSelected" | "OpenSelectedTab" | "MoveFiles" | "ApplyTags" | "DeselectFiles"
            | "ToggleTagFilters" | "IncludeSubfolders" | "BookmarkFolder" | "ClearTagFilters"
            | "Icons" | "List" | "Gallery" | "Back" | "Forward" => {
                "MagnetWorkspace && magnet_page == browser"
            }
            "GraphZoomIn" | "GraphZoomOut" | "GraphResetZoom" => {
                "MagnetWorkspace && magnet_page == graph"
            }
            "CreateTag" | "CreateChildTag" | "DeleteTag" | "ExpandTags" | "CollapseTags" => {
                "MagnetWorkspace && magnet_page == tags"
            }
            "Layouts" => "MagnetWorkspace && (magnet_page == browser || magnet_page == graph)",
            "Refresh" | "RefreshFunctionKey" | "NewTab" | "ReopenClosedTab" | "OpenFolder" | "GoToFolder"
            | "ScanLibrary" | "TagManager" | "Graph" | "ToggleSidebar" | "ToggleInformation"
            | "LibraryInfo" | "NextBrowserTab" | "PreviousBrowserTab" => "MagnetWorkspace",
            _ => return None,
        })
    }

    fn context(&self) -> Option<Rc<KeyBindingContextPredicate>> {
        self.context_expression().and_then(|predicate| {
            KeyBindingContextPredicate::parse(predicate)
                .ok()
                .map(Rc::new)
        })
    }

    pub(crate) fn scope_label(&self) -> Option<&'static str> {
        Some(match self.context_expression()? {
            "MagnetFileSelection" => "Browser · file list focused",
            "MagnetWorkspace && magnet_page == browser" => "Browser",
            "MagnetWorkspace && magnet_page == graph" => "Graph",
            "MagnetWorkspace && magnet_page == tags" => "Tag Manager",
            "MagnetWorkspace" => "Main window",
            _ => "Browser or Graph",
        })
    }
}

macro_rules! specs {
    ($(($action:ident, $label:literal, $group:literal, $default:expr)),* $(,)?) => {
        pub(crate) static SPECS: &[ShortcutSpec] = &[
            $(ShortcutSpec {
                id: stringify!($action), label: $label, group: $group, default: $default,
                action: || Box::new($action),
            }),*
        ];
    };
}

specs!(
    (
        Settings,
        "Open Settings",
        "Application",
        Some("secondary-,")
    ),
    (Quit, "Quit Magnet", "Application", Some("secondary-q")),
    (Hide, "Hide Magnet", "Application", Some("secondary-h")),
    (
        HideOthers,
        "Hide Others",
        "Application",
        Some("secondary-alt-h")
    ),
    (NewTab, "New Browser Tab", "File", Some("secondary-t")),
    (OpenFolder, "Open Folder", "File", Some("secondary-o")),
    (CloseTab, "Close Tab", "File", Some("secondary-w")),
    (ReopenClosedTab, "Reopen Closed Tab", "File", Some("secondary-shift-t")),
    (Refresh, "Refresh", "File", Some("secondary-r")),
    (
        RefreshFunctionKey,
        "Refresh (Alternate)",
        "File",
        Some("f5")
    ),
    (
        OpenSelected,
        "Open in Default App",
        "Files",
        Some("secondary-shift-o")
    ),
    (
        OpenSelectedTab,
        "Open in New Tab",
        "Files",
        Some("secondary-alt-o")
    ),
    (MoveFiles, "Move Files", "Files", Some("secondary-shift-m")),
    (
        TrashFiles,
        "Move to Trash",
        "Files",
        Some("secondary-backspace")
    ),
    (ApplyTags, "Apply Tags", "Files", Some("secondary-e")),
    (
        DeselectFiles,
        "Deselect Files",
        "Files",
        Some("secondary-shift-a")
    ),
    (ScanLibrary, "Scan Library", "File", None),
    (TagManager, "Tag Manager", "File", None),
    (Icons, "Icons View", "View", Some("secondary-1")),
    (List, "List View", "View", Some("secondary-2")),
    (Gallery, "Gallery View", "View", Some("secondary-3")),
    (
        ToggleSidebar,
        "Toggle Sidebar",
        "View",
        Some("secondary-\\")
    ),
    (
        ToggleInformation,
        "Toggle Information",
        "View",
        Some("secondary-i")
    ),
    (
        ToggleTagFilters,
        "Toggle Tag Filters",
        "View",
        Some("secondary-alt-t")
    ),
    (IncludeSubfolders, "Include Subfolders", "View", None),
    (GraphZoomIn, "Graph Zoom In", "View", Some("secondary-=")),
    (GraphZoomOut, "Graph Zoom Out", "View", Some("secondary--")),
    (
        GraphResetZoom,
        "Reset Graph Zoom",
        "View",
        Some("secondary-0")
    ),
    (Graph, "Graph", "View", None),
    (Layouts, "Layout Presets", "View", None),
    (Back, "Back", "Navigate", Some("secondary-[")),
    (Forward, "Forward", "Navigate", Some("secondary-]")),
    (Parent, "Parent Folder", "Navigate", Some("secondary-up")),
    (
        NextBrowserTab,
        "Next Browser Tab",
        "Navigate",
        Some("ctrl-tab")
    ),
    (
        PreviousBrowserTab,
        "Previous Browser Tab",
        "Navigate",
        Some("ctrl-shift-tab")
    ),
    (
        BookmarkFolder,
        "Bookmark Folder",
        "Navigate",
        Some("secondary-d")
    ),
    (ClearTagFilters, "Clear Tag Filters", "Navigate", None),
    (
        GoToFolder,
        "Go to Folder",
        "Navigate",
        Some("secondary-shift-g")
    ),
    (Minimize, "Minimize", "Window", Some("secondary-m")),
    (Zoom, "Zoom", "Window", None),
    (BringAllToFront, "Bring All to Front", "Window", None),
    (CreateTag, "Create Tag", "Tags", Some("secondary-shift-n")),
    (CreateChildTag, "Create Child Tag", "Tags", None),
    (DeleteTag, "Delete Tag", "Tags", None),
    (ExpandTags, "Expand Tag Tree", "Tags", None),
    (CollapseTags, "Collapse Tag Tree", "Tags", None),
    (Help, "Magnet Help", "Help", None),
    (Shortcuts, "Keyboard Shortcuts", "Help", None),
    (LibraryInfo, "About Library", "Help", None),
    (About, "About Magnet", "Application", None),
    (ShowAll, "Show All Apps", "Application", None),
);

#[derive(Clone, Default, Serialize, Deserialize)]
struct Overrides(BTreeMap<String, Option<String>>);

pub(crate) struct ShortcutState {
    overrides: Overrides,
    path: Option<PathBuf>,
    pub error: Option<String>,
}
impl Global for ShortcutState {}

fn normalized(raw: &str, cx: &App) -> Option<String> {
    Keystroke::parse_with_os(raw, cx.platform_info().os)
        .ok()
        .map(|key| key.unparse(cx.platform_info().os))
}

impl ShortcutState {
    pub(crate) fn current(cx: &App, spec: &ShortcutSpec) -> Option<String> {
        let state = cx.global::<Self>();
        match state.overrides.0.get(spec.id) {
            Some(value) => value.clone(),
            None => spec.default.and_then(|value| normalized(value, cx)),
        }
    }
}

pub(crate) fn summary(cx: &App) -> String {
    let mut lines = vec!["Edit in Settings → Keyboard.".to_owned()];
    for spec in SPECS.iter().filter(|spec| spec.available()) {
        if let Some(key) = ShortcutState::current(cx, spec)
            .and_then(|key| Keystroke::parse_with_os(&key, cx.platform_info().os).ok())
        {
            lines.push(format!(
                "{}  {}",
                key.display(cx.platform_info().os),
                spec.label
            ));
        }
    }
    lines.join("\n")
}

fn bindings(overrides: &Overrides, cx: &App) -> Vec<(&'static ShortcutSpec, String)> {
    SPECS
        .iter()
        .filter(|spec| spec.available())
        .filter_map(|spec| {
            let raw = overrides
                .0
                .get(spec.id)
                .map(|value| value.as_deref())
                .unwrap_or(spec.default)?;
            let key = normalized(raw, cx)?;
            Some((spec, key))
        })
        .collect()
}

fn install(old: &Overrides, new: &Overrides, cx: &mut App) {
    let mut keys = Vec::new();
    for (spec, key) in bindings(old, cx) {
        let name = (spec.action)().name().to_owned();
        if let Ok(binding) =
            KeyBinding::load(&key, Box::new(Unbind(name.into())), None, false, None, cx)
        {
            keys.push(binding);
        }
    }
    for (spec, key) in bindings(new, cx) {
        if let Ok(binding) =
            KeyBinding::load(&key, (spec.action)(), spec.context(), false, None, cx)
        {
            keys.push(binding);
        }
    }
    cx.bind_keys(keys);
}

pub(crate) fn initialize(cx: &mut App) {
    let path = CorePaths::resolve_default()
        .ok()
        .map(|paths| paths.data_dir.join("shortcuts.json"));
    let mut error = None;
    let overrides = match path.as_ref().map(std::fs::read) {
        Some(Ok(bytes)) => match serde_json::from_slice(&bytes) {
            Ok(value) => value,
            Err(err) => {
                error = Some(format!("Could not read keyboard shortcuts: {err}"));
                Overrides::default()
            }
        },
        Some(Err(err)) if err.kind() != std::io::ErrorKind::NotFound => {
            error = Some(format!("Could not read keyboard shortcuts: {err}"));
            Overrides::default()
        }
        _ => Overrides::default(),
    };
    // Install only the configured bindings at startup.
    for (spec, key) in bindings(&overrides, cx) {
        if let Ok(binding) =
            KeyBinding::load(&key, (spec.action)(), spec.context(), false, None, cx)
        {
            cx.bind_keys([binding]);
        }
    }
    cx.set_global(ShortcutState {
        overrides,
        path,
        error,
    });
}

fn commit(next: Overrides, cx: &mut App) {
    let state = cx.global::<ShortcutState>();
    let result = (|| -> Result<(), String> {
        let path = state
            .path
            .as_ref()
            .ok_or("Could not resolve the settings directory.")?;
        let dir = path.parent().ok_or("Invalid settings path.")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(temp, path).map_err(|e| e.to_string())
    })();
    if let Err(error) = result {
        let state = cx.global_mut::<ShortcutState>();
        state.error = Some(format!("Could not save keyboard shortcuts: {error}"));
        return;
    }
    let old = cx.global::<ShortcutState>().overrides.clone();
    install(&old, &next, cx);
    let state = cx.global_mut::<ShortcutState>();
    state.overrides = next;
    state.error = None;
    if let Some(menu) = cx.try_global::<MenuCache>().and_then(|cache| cache.0) {
        cx.set_menus(menus(menu));
    }
}

pub(crate) fn assign(id: &str, key: Option<String>, cx: &mut App) {
    let mut next = cx.global::<ShortcutState>().overrides.clone();
    next.0.insert(id.to_owned(), key);
    commit(next, cx);
}

pub(crate) fn reset(id: Option<&str>, cx: &mut App) {
    let mut next = cx.global::<ShortcutState>().overrides.clone();
    if let Some(id) = id {
        next.0.remove(id);
        let effective = bindings(&next, cx);
        if let Some((_, key)) = effective.iter().find(|(spec, _)| spec.id == id) {
            if let Some((other, _)) = effective.iter().find(|(spec, k)| spec.id != id && k == key) {
                cx.global_mut::<ShortcutState>().error = Some(format!(
                    "That default is used by {}. Clear it first or reset all shortcuts.",
                    other.label
                ));
                return;
            }
        }
    } else {
        next = Overrides::default();
    }
    commit(next, cx);
}

pub(crate) fn record(id: &str, key: &Keystroke, cx: &mut App) -> Result<(), String> {
    if !(key.modifiers.control || key.modifiers.alt || key.modifiers.platform)
        && !matches!(
            key.key.as_str(),
            "f1" | "f2" | "f3" | "f4" | "f5" | "f6" | "f7" | "f8" | "f9" | "f10" | "f11" | "f12"
        )
    {
        return Err("Use Command, Control, or Alt with a key, or an F key.".into());
    }
    if matches!(
        key.key.as_str(),
        "shift" | "control" | "alt" | "platform" | "function"
    ) {
        return Err("Press a key together with the modifier.".into());
    }
    let secondary = key.modifiers.secondary(cx);
    if secondary
        && !key.modifiers.alt
        && (!key.modifiers.shift || key.key == "z")
        && matches!(key.key.as_str(), "a" | "c" | "x" | "v" | "z" | "y")
    {
        return Err("This shortcut is reserved for text editing.".into());
    }
    let chord = key.unparse(cx.platform_info().os);
    let state = cx.global::<ShortcutState>();
    for (spec, existing) in bindings(&state.overrides, cx) {
        if spec.id != id && existing == chord {
            return Err(format!("Already assigned to {}.", spec.label));
        }
    }
    assign(id, Some(chord), cx);
    if let Some(error) = cx.global::<ShortcutState>().error.clone() {
        return Err(error);
    }
    Ok(())
}
