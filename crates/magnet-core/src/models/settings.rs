use serde::{Deserialize, Serialize};

pub const MAX_SUGGESTIONS_COUNT: i64 = 200;

/// Application typography sizes in logical pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TypographySettings {
    pub ui: i64,
    pub heading: i64,
    pub tag: i64,
    pub filename: i64,
    pub secondary: i64,
    pub title: i64,
}

impl Default for TypographySettings {
    fn default() -> Self {
        Self { ui: 14, heading: 16, tag: 12, filename: 14, secondary: 13, title: 18 }
    }
}

impl TypographySettings {
    pub fn valid(&self) -> bool {
        [self.ui, self.heading, self.tag, self.filename, self.secondary, self.title]
            .into_iter().all(|size| (10..=24).contains(&size))
    }
}
fn default_suggestions_count() -> i64 {
    20
}
fn default_browser_view() -> String {
    "list".into()
}

fn default_image_extensions() -> String {
    "jpg, jpeg, png, gif, webp, bmp, ico, svg, avif, heic, heif".into()
}

fn default_video_extensions() -> String {
    "mp4, mov, mkv, webm".into()
}

/// Accept comma, space or newline separated extensions, with optional leading dots.
pub fn extension_set(value: &str) -> std::collections::HashSet<String> {
    value.split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .map(|part| part.trim_start_matches('.').to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Graph node fills, stored as RGB hex colors for each theme.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphNodeColors {
    pub file_light: String,
    pub file_dark: String,
    pub folder_light: String,
    pub folder_dark: String,
}

impl Default for GraphNodeColors {
    fn default() -> Self {
        Self {
            file_light: "#303030".into(),
            file_dark: "#FFFFFF".into(),
            folder_light: "#808080".into(),
            folder_dark: "#808080".into(),
        }
    }
}

/// Graph display and layout preferences. Percent values use 0–100.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GraphDisplaySettings {
    pub node_size: u32,
    pub link_opacity: u32,
    pub link_strength: u32,
    pub link_distance: u32,
    pub repulsion: u32,
    pub center_force: u32,
    pub min_similarity: u32,
    pub max_connections: u32,
    pub max_nodes: u32,
    pub show_labels: bool,
    pub show_tags: bool,
    pub show_folders: bool,
    pub show_similarity: bool,
    pub show_isolated: bool,
    pub highlight_neighbors: bool,
    pub animate_layout: bool,
    /// Higher values make the layout transition finish sooner.
    pub animation_speed: u32,
    /// "type", "tag", or "folder".
    pub color_mode: String,
}

impl Default for GraphDisplaySettings {
    fn default() -> Self {
        Self {
            node_size: 8,
            link_opacity: 30,
            link_strength: 50,
            link_distance: 70,
            repulsion: 50,
            center_force: 20,
            min_similarity: 15,
            max_connections: 6,
            max_nodes: 1000,
            show_labels: true,
            show_tags: true,
            show_folders: true,
            show_similarity: true,
            show_isolated: true,
            highlight_neighbors: true,
            animate_layout: true,
            animation_speed: 50,
            color_mode: "tag".into(),
        }
    }
}

pub const DEFAULT_MCP_PORT: u16 = 48761;

fn default_mcp_port() -> u16 { DEFAULT_MCP_PORT }

/// Persisted per-library application preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub language: String,
    #[serde(default = "default_image_extensions")]
    pub image_extensions: String,
    #[serde(default = "default_video_extensions")]
    pub video_extensions: String,
    #[serde(default)]
    pub mcp_enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub mcp_port: u16,
    #[serde(default)]
    pub mcp_allow_images: bool,
    #[serde(default)]
    pub mcp_allow_tag_writes: bool,
    #[serde(default)]
    pub mcp_allow_tabs: bool,
    /// Maximum link distance in the local graph (1 through 3).
    #[serde(default = "default_local_graph_depth")]
    pub local_graph_depth: u32,
    #[serde(default)]
    pub typography: TypographySettings,
    #[serde(default = "default_browser_view")]
    pub default_browser_view: String,
    /// Named dock layout used for new Browser tabs; empty uses the built-in layout.
    #[serde(default)]
    pub default_browser_layout: String,
    /// Named dock layout used when opening Graph; empty uses the built-in layout.
    #[serde(default)]
    pub default_graph_layout: String,
    pub metadata_sync_mode: String,
    pub graph_color_preset: String,
    #[serde(default)]
    pub graph_node_colors: GraphNodeColors,
    #[serde(default)]
    pub graph_display: GraphDisplaySettings,
    pub startup_mode: String,
    pub watch_spike_notification_mode: String,
    pub snapshot_retention_count: i64,
    pub safety_lock_enabled: bool,
    #[serde(default = "default_true")]
    pub confirm_partial_tag_apply: bool,
    #[serde(default = "default_true")]
    pub suggestions_include_root_tags: bool,
    #[serde(default = "default_suggestions_count")]
    pub suggestions_max_count: i64,
    pub reanalysis_trigger_mode: String,
    pub exclusion_dir_patterns: String,
    pub exclusion_file_patterns: String,
    pub queue_paused: bool,
    pub onboarding_completed: bool,
    pub orphan_retention_mode: String,
    pub orphan_retention_days: i64,
}

fn default_true() -> bool {
    true
}

pub fn default_local_graph_depth() -> u32 { 2 }

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: "en".to_string(),
            image_extensions: default_image_extensions(),
            video_extensions: default_video_extensions(),
            mcp_enabled: false,
            mcp_port: DEFAULT_MCP_PORT,
            mcp_allow_images: false,
            mcp_allow_tag_writes: false,
            mcp_allow_tabs: false,
            local_graph_depth: default_local_graph_depth(),
            typography: TypographySettings::default(),
            default_browser_view: default_browser_view(),
            default_browser_layout: String::new(),
            default_graph_layout: String::new(),
            metadata_sync_mode: "db_only".to_string(),
            graph_color_preset: "default".to_string(),
            graph_node_colors: GraphNodeColors::default(),
            graph_display: GraphDisplaySettings::default(),
            startup_mode: "minimal".to_string(),
            watch_spike_notification_mode: "silent".to_string(),
            snapshot_retention_count: 20,
            safety_lock_enabled: false,
            confirm_partial_tag_apply: true,
            suggestions_include_root_tags: true,
            suggestions_max_count: default_suggestions_count(),
            reanalysis_trigger_mode: "idle".to_string(),
            exclusion_dir_patterns: String::new(),
            exclusion_file_patterns: "._*\n.ds_store\n.localized\n.spotlight-v100\n.trashes"
                .to_string(),
            queue_paused: false,
            onboarding_completed: false,
            orphan_retention_mode: "keep".to_string(),
            orphan_retention_days: 30,
        }
    }
}

/// Registered library entry stored in the registry database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub id: i64,
    pub name: String,
    pub db_path: String,
    pub root_path: Option<String>,
    pub is_active: bool,
}

/// Single integrity issue found during a library health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryHealthIssue {
    pub code: String,
    pub message: String,
    pub count: i64,
}

/// Summary report produced by a library health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryHealthReport {
    pub ok: bool,
    pub checked_at: i64,
    pub expected_schema_version: i64,
    pub current_schema_version: i64,
    pub issues: Vec<LibraryHealthIssue>,
}
