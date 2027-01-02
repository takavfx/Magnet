use crate::pages::{Page, browser::BrowserView};
use gpui_kit::{
    component::dock::{DockAreaState, PanelInfo, PanelState},
    gpui::*,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct BrowserTabState {
    pub id: u64,
    pub location: Option<String>,
    pub view: BrowserView,
    pub query: String,
    pub included: Vec<i64>,
    pub excluded: Vec<i64>,
    pub selected: Vec<String>,
    #[serde(default)]
    pub closed_tags: Vec<i64>,
    #[serde(default = "default_show_tag_sidebar")]
    pub show_tag_sidebar: bool,
    #[serde(default)]
    pub filter_width: Option<f32>,
    #[serde(default)]
    pub include_subfolders: bool,
    #[serde(default)]
    pub media_filter: u8,
    #[serde(default)]
    pub thumbnail_size: Option<f32>,
}

fn default_show_tag_sidebar() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SavedWindow {
    width: f32,
    height: f32,
    x: f32,
    y: f32,
    maximized: bool,
    fullscreen: bool,
}

impl SavedWindow {
    pub fn capture(window: &Window) -> Self {
        let bounds = window.window_bounds();
        let maximized = matches!(bounds, WindowBounds::Maximized(_));
        let fullscreen = matches!(bounds, WindowBounds::Fullscreen(_));
        let bounds = bounds.get_bounds();
        Self {
            width: bounds.size.width.as_f32(),
            height: bounds.size.height.as_f32(),
            x: bounds.origin.x.as_f32(),
            y: bounds.origin.y.as_f32(),
            maximized,
            fullscreen,
        }
    }

    pub fn bounds(&self) -> Option<WindowBounds> {
        if !self.width.is_finite()
            || !self.height.is_finite()
            || !self.x.is_finite()
            || !self.y.is_finite()
            || !(480. ..=10000.).contains(&self.width)
            || !(320. ..=10000.).contains(&self.height)
        {
            return None;
        }
        let bounds = Bounds {
            origin: point(px(self.x), px(self.y)),
            size: size(px(self.width), px(self.height)),
        };
        Some(if self.fullscreen {
            WindowBounds::Fullscreen(bounds)
        } else if self.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct WorkspaceState {
    version: u32,
    pub dock: DockAreaState,
    pub tabs: Vec<BrowserTabState>,
    pub active_tab: u64,
    pub page: Page,
    pub sidebar_collapsed: bool,
    #[serde(default, skip_serializing)]
    pub sidebar_closed_tags: Vec<i64>,
    pub window: SavedWindow,
}

impl WorkspaceState {
    pub fn new(
        dock: DockAreaState,
        tabs: Vec<BrowserTabState>,
        active_tab: u64,
        page: Page,
        sidebar_collapsed: bool,
        window: SavedWindow,
    ) -> Self {
        Self {
            version: VERSION,
            dock,
            tabs,
            active_tab,
            page,
            sidebar_collapsed,
            sidebar_closed_tags: Vec::new(),
            window,
        }
    }

    fn path(dir: &Path) -> PathBuf {
        dir.join("workspace.json")
    }

    pub fn load(dir: &Path) -> Option<Self> {
        let bytes = std::fs::read(Self::path(dir)).ok()?;
        let mut state: Self = serde_json::from_slice(&bytes).ok()?;
        if !state.sidebar_closed_tags.is_empty() {
            for tab in &mut state.tabs {
                tab.closed_tags = state.sidebar_closed_tags.clone();
            }
        }
        let ids: std::collections::HashSet<_> = state.tabs.iter().map(|tab| tab.id).collect();
        if state.version != VERSION
            || ids.is_empty()
            || ids.len() != state.tabs.len()
            || ids.len() > 128
            || ids.contains(&u64::MAX)
            || !ids.contains(&state.active_tab)
        {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        fn valid(
            node: &PanelState,
            ids: &std::collections::HashSet<u64>,
            seen: &mut std::collections::HashSet<String>,
        ) -> bool {
            if matches!(node.info, PanelInfo::Panel(_)) {
                let known = matches!(
                    node.panel_name.as_str(),
                    "MagnetGraph"
                        | "MagnetTags"
                        | "MagnetSettings"
                        | "MagnetInspector"
                        | "MagnetLocalGraph"
                ) || node
                    .panel_name
                    .strip_prefix("MagnetBrowser-")
                    .and_then(|id| id.parse::<u64>().ok())
                    .is_some_and(|id| ids.contains(&id));
                known && seen.insert(node.panel_name.clone())
            } else {
                node.children.iter().all(|child| valid(child, ids, seen))
            }
        }
        if !valid(&state.dock.center, &ids, &mut seen)
            || [
                state.dock.left_dock.as_ref(),
                state.dock.right_dock.as_ref(),
                state.dock.bottom_dock.as_ref(),
            ]
            .into_iter()
            .flatten()
            .any(|dock| !valid(dock.panel(), &ids, &mut seen))
        {
            return None;
        }
        Some(state)
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let path = Self::path(dir);
        if std::fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
            return Ok(());
        }
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("workspace.json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, path)
    }
}
