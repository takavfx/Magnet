use serde::{Deserialize, Serialize};

/// Persisted per-library application preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub language: String,
    pub metadata_sync_mode: String,
    pub graph_color_preset: String,
    pub startup_mode: String,
    pub watch_spike_notification_mode: String,
    pub snapshot_retention_count: i64,
    pub safety_lock_enabled: bool,
    #[serde(default = "default_true")]
    pub suggestions_include_root_tags: bool,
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

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            language: "en".to_string(),
            metadata_sync_mode: "db_only".to_string(),
            graph_color_preset: "default".to_string(),
            startup_mode: "minimal".to_string(),
            watch_spike_notification_mode: "silent".to_string(),
            snapshot_retention_count: 20,
            safety_lock_enabled: false,
            suggestions_include_root_tags: true,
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
