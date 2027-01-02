use crate::db::{
    append_audit_log, init_library_database, library_health_check, open_library_connection,
    open_registry_connection, read_setting, unix_now, upsert_setting,
};
use crate::error::{CoreError, CoreResult};
use crate::models::settings::{
    AppSettings, GraphDisplaySettings, GraphNodeColors, Library, LibraryHealthReport,
};
use crate::paths::slugify;
use rusqlite::params;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn get_settings(db_path: &Path) -> CoreResult<AppSettings> {
    let conn = open_library_connection(db_path)?;
    let defaults = AppSettings::default();

    let read_bool = |key: &str, default: bool| -> CoreResult<bool> {
        Ok(read_setting(&conn, key)?
            .map(|v| v == "true")
            .unwrap_or(default))
    };
    let read_i64 = |key: &str, default: i64| -> CoreResult<i64> {
        Ok(read_setting(&conn, key)?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(default))
    };
    let color_version = read_setting(&conn, "graph_node_colors_version")?;
    let file_dark = read_setting(&conn, "graph_file_dark")?
        .unwrap_or(defaults.graph_node_colors.file_dark.clone());
    // Earlier versions saved black as the dark theme default.
    let file_dark = if color_version.is_none() && file_dark.eq_ignore_ascii_case("#000000") {
        defaults.graph_node_colors.file_dark.clone()
    } else {
        file_dark
    };

    let mut graph_display = read_setting(&conn, "graph_display")?
        .and_then(|value| serde_json::from_str::<GraphDisplaySettings>(&value).ok())
        .unwrap_or_default();
    // Older libraries may have selected cluster coloring.
    if graph_display.color_mode == "cluster" {
        graph_display.color_mode = "tag".into();
    }

    Ok(AppSettings {
        language: read_setting(&conn, "language")?.unwrap_or(defaults.language),
        image_extensions: read_setting(&conn, "image_extensions")?.unwrap_or(defaults.image_extensions),
        video_extensions: read_setting(&conn, "video_extensions")?.unwrap_or(defaults.video_extensions),
        mcp_enabled: read_bool("mcp_enabled", defaults.mcp_enabled)?,
        mcp_port: read_setting(&conn, "mcp_port")?
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .unwrap_or(defaults.mcp_port),
        mcp_allow_images: read_bool("mcp_allow_images", defaults.mcp_allow_images)?,
        mcp_allow_tag_writes: read_bool("mcp_allow_tag_writes", defaults.mcp_allow_tag_writes)?,
        mcp_allow_tabs: read_bool("mcp_allow_tabs", defaults.mcp_allow_tabs)?,
        local_graph_depth: read_setting(&conn, "local_graph_depth")?
            .and_then(|value| value.parse::<u32>().ok())
            .map(|depth| if depth == 0 { 3 } else { depth.min(3) })
            .unwrap_or(defaults.local_graph_depth),
        typography: read_setting(&conn, "typography")?
            .and_then(|value| serde_json::from_str::<crate::models::settings::TypographySettings>(&value).ok())
            .filter(|value| value.valid())
            .unwrap_or_default(),
        default_browser_view: read_setting(&conn, "default_browser_view")?
            .filter(|v| matches!(v.as_str(), "icons" | "list" | "gallery"))
            .unwrap_or(defaults.default_browser_view),
        default_browser_layout: read_setting(&conn, "default_browser_layout")?.unwrap_or_default(),
        default_graph_layout: read_setting(&conn, "default_graph_layout")?.unwrap_or_default(),
        metadata_sync_mode: read_setting(&conn, "metadata_sync_mode")?
            .unwrap_or(defaults.metadata_sync_mode),
        graph_color_preset: read_setting(&conn, "graph_color_preset")?
            .unwrap_or(defaults.graph_color_preset),
        graph_node_colors: GraphNodeColors {
            file_light: read_setting(&conn, "graph_file_light")?
                .unwrap_or(defaults.graph_node_colors.file_light),
            file_dark,
            folder_light: read_setting(&conn, "graph_folder_light")?
                .unwrap_or(defaults.graph_node_colors.folder_light),
            folder_dark: read_setting(&conn, "graph_folder_dark")?
                .unwrap_or(defaults.graph_node_colors.folder_dark),
        },
        graph_display,
        startup_mode: read_setting(&conn, "startup_mode")?.unwrap_or(defaults.startup_mode),
        watch_spike_notification_mode: read_setting(&conn, "watch_spike_notification_mode")?
            .unwrap_or(defaults.watch_spike_notification_mode),
        snapshot_retention_count: read_i64(
            "snapshot_retention_count",
            defaults.snapshot_retention_count,
        )?,
        safety_lock_enabled: read_bool("safety_lock_enabled", defaults.safety_lock_enabled)?,
        confirm_partial_tag_apply: read_bool("confirm_partial_tag_apply", defaults.confirm_partial_tag_apply)?,
        suggestions_include_root_tags: read_bool(
            "suggestions_include_root_tags",
            defaults.suggestions_include_root_tags,
        )?,
        suggestions_max_count: read_i64("suggestions_max_count", defaults.suggestions_max_count)?
            .clamp(0, crate::models::settings::MAX_SUGGESTIONS_COUNT),
        reanalysis_trigger_mode: read_setting(&conn, "reanalysis_trigger_mode")?
            .unwrap_or(defaults.reanalysis_trigger_mode),
        exclusion_dir_patterns: read_setting(&conn, "exclusion_dir_patterns")?
            .unwrap_or(defaults.exclusion_dir_patterns),
        exclusion_file_patterns: read_setting(&conn, "exclusion_file_patterns")?
            .unwrap_or(defaults.exclusion_file_patterns),
        queue_paused: read_bool("queue_paused", defaults.queue_paused)?,
        onboarding_completed: read_bool("onboarding_completed", defaults.onboarding_completed)?,
        orphan_retention_mode: read_setting(&conn, "orphan_retention_mode")?
            .unwrap_or(defaults.orphan_retention_mode),
        orphan_retention_days: read_i64("orphan_retention_days", defaults.orphan_retention_days)?,
    })
}

pub fn update_settings(db_path: &Path, next: &AppSettings) -> CoreResult<AppSettings> {
    if next.mcp_port == 0 {
        return Err(CoreError::InvalidInput("MCP port must be between 1 and 65535".into()));
    }
    if !(1..=3).contains(&next.local_graph_depth) {
        return Err(CoreError::InvalidInput("Link depth must be between 1 and 3".into()));
    }
    if !next.typography.valid() {
        return Err(CoreError::InvalidInput("Font sizes must be between 10 and 24".into()));
    }
    let graph = &next.graph_display;
    if !(2..=32).contains(&graph.node_size)
        || [
            graph.link_opacity,
            graph.link_strength,
            graph.link_distance,
            graph.repulsion,
            graph.center_force,
            graph.min_similarity,
        ]
        .iter()
        .any(|v| *v > 100)
        || !(1..=32).contains(&graph.max_connections)
        || !(50..=5000).contains(&graph.max_nodes)
        || !(10..=100).contains(&graph.animation_speed)
        || !matches!(
            graph.color_mode.as_str(),
            "type" | "tag" | "folder"
        )
    {
        return Err(CoreError::InvalidInput(
            "Invalid graph display settings".into(),
        ));
    }
    if !matches!(
        next.default_browser_view.as_str(),
        "icons" | "list" | "gallery"
    ) {
        return Err(CoreError::InvalidInput(
            "Invalid default browser view".into(),
        ));
    }
    if !(0..=crate::models::settings::MAX_SUGGESTIONS_COUNT).contains(&next.suggestions_max_count) {
        return Err(CoreError::InvalidInput("Invalid suggestions count".into()));
    }
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;
    let bool_str = |v: bool| if v { "true" } else { "false" };

    let pairs = [
        ("mcp_enabled", bool_str(next.mcp_enabled)),
        ("mcp_port", &next.mcp_port.to_string()),
        ("mcp_allow_images", bool_str(next.mcp_allow_images)),
        ("mcp_allow_tag_writes", bool_str(next.mcp_allow_tag_writes)),
        ("mcp_allow_tabs", bool_str(next.mcp_allow_tabs)),
        ("language", next.language.as_str()),
        ("image_extensions", next.image_extensions.as_str()),
        ("video_extensions", next.video_extensions.as_str()),
        ("default_browser_view", next.default_browser_view.as_str()),
        ("default_browser_layout", next.default_browser_layout.as_str()),
        ("default_graph_layout", next.default_graph_layout.as_str()),
        ("metadata_sync_mode", next.metadata_sync_mode.as_str()),
        ("graph_color_preset", next.graph_color_preset.as_str()),
        ("graph_node_colors_version", "1"),
        (
            "graph_file_light",
            next.graph_node_colors.file_light.as_str(),
        ),
        ("graph_file_dark", next.graph_node_colors.file_dark.as_str()),
        (
            "graph_folder_light",
            next.graph_node_colors.folder_light.as_str(),
        ),
        (
            "graph_folder_dark",
            next.graph_node_colors.folder_dark.as_str(),
        ),
        ("startup_mode", next.startup_mode.as_str()),
        (
            "watch_spike_notification_mode",
            next.watch_spike_notification_mode.as_str(),
        ),
        (
            "reanalysis_trigger_mode",
            next.reanalysis_trigger_mode.as_str(),
        ),
        (
            "exclusion_dir_patterns",
            next.exclusion_dir_patterns.as_str(),
        ),
        (
            "exclusion_file_patterns",
            next.exclusion_file_patterns.as_str(),
        ),
        ("orphan_retention_mode", next.orphan_retention_mode.as_str()),
        ("safety_lock_enabled", bool_str(next.safety_lock_enabled)),
        ("confirm_partial_tag_apply", bool_str(next.confirm_partial_tag_apply)),
        (
            "suggestions_include_root_tags",
            bool_str(next.suggestions_include_root_tags),
        ),
        ("queue_paused", bool_str(next.queue_paused)),
        ("onboarding_completed", bool_str(next.onboarding_completed)),
    ];

    for (key, value) in pairs {
        upsert_setting(&tx, key, value)?;
    }
    upsert_setting(
        &tx,
        "local_graph_depth",
        &next.local_graph_depth.to_string(),
    )?;
    upsert_setting(
        &tx,
        "typography",
        &serde_json::to_string(&next.typography).map_err(|e| CoreError::InvalidInput(e.to_string()))?,
    )?;
    upsert_setting(
        &tx,
        "graph_display",
        &serde_json::to_string(graph).map_err(|e| CoreError::InvalidInput(e.to_string()))?,
    )?;
    upsert_setting(
        &tx,
        "suggestions_max_count",
        &next.suggestions_max_count.to_string(),
    )?;
    upsert_setting(
        &tx,
        "snapshot_retention_count",
        &next.snapshot_retention_count.to_string(),
    )?;
    upsert_setting(
        &tx,
        "orphan_retention_days",
        &next.orphan_retention_days.to_string(),
    )?;

    tx.commit()?;
    drop(conn);
    get_settings(db_path)
}

pub fn list_libraries(registry_db_path: &Path) -> CoreResult<Vec<Library>> {
    let conn = open_registry_connection(registry_db_path)?;
    let mut stmt = conn.prepare(
        "SELECT id, name, db_path, root_path, is_active
         FROM libraries
         ORDER BY lower(name), id",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Library {
            id: row.get(0)?,
            name: row.get(1)?,
            db_path: row.get(2)?,
            root_path: row.get(3)?,
            is_active: row.get::<_, i64>(4)? == 1,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn create_library(
    registry_db_path: &Path,
    active_db_path: &Path,
    name: &str,
    root_path: Option<String>,
) -> CoreResult<Library> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "library name cannot be empty".to_string(),
        ));
    }

    let mut conn = open_registry_connection(registry_db_path)?;
    let tx = conn.transaction()?;

    let parent = registry_db_path
        .parent()
        .ok_or_else(|| CoreError::InvalidPath("invalid registry db path".to_string()))?;
    let slug = slugify(trimmed);
    let mut candidate = parent.join(format!("library-{slug}.sqlite3"));
    if candidate.exists() {
        candidate = parent.join(format!("library-{slug}-{}.sqlite3", unix_now()));
    }

    let db_path_str = candidate.to_string_lossy().to_string();
    tx.execute(
        "INSERT INTO libraries (name, db_path, root_path, is_active, created_at)
         VALUES (?1, ?2, ?3, 0, ?4)",
        params![trimmed, db_path_str, root_path, unix_now()],
    )?;
    let library_id = tx.last_insert_rowid();
    tx.commit()?;

    init_library_database(&candidate)?;
    append_audit_log(
        active_db_path,
        "library.create",
        &serde_json::json!({
            "libraryId": library_id,
            "name": trimmed,
            "rootPath": root_path,
        })
        .to_string(),
    )?;

    list_libraries(registry_db_path)?
        .into_iter()
        .find(|item| item.id == library_id)
        .ok_or_else(|| CoreError::NotFound("created library".to_string()))
}

pub fn switch_library(registry_db_path: &Path, library_id: i64) -> CoreResult<Library> {
    let mut conn = open_registry_connection(registry_db_path)?;
    let db_path: String = conn
        .query_row(
            "SELECT db_path FROM libraries WHERE id = ?1 LIMIT 1",
            [library_id],
            |row| row.get(0),
        )
        .map_err(|_| CoreError::NotFound(format!("library id {library_id}")))?;

    let tx = conn.transaction()?;
    tx.execute("UPDATE libraries SET is_active = 0", [])?;
    tx.execute(
        "UPDATE libraries SET is_active = 1 WHERE id = ?1",
        [library_id],
    )?;
    tx.commit()?;

    let db_path_buf = PathBuf::from(&db_path);
    init_library_database(&db_path_buf)?;
    append_audit_log(
        &db_path_buf,
        "library.switch",
        &serde_json::json!({ "libraryId": library_id }).to_string(),
    )?;

    list_libraries(registry_db_path)?
        .into_iter()
        .find(|item| item.id == library_id)
        .ok_or_else(|| CoreError::NotFound(format!("library id {library_id}")))
}

pub fn delete_library(
    registry_db_path: &Path,
    active_db_path: &Path,
    library_id: i64,
    delete_sqlite_file: bool,
) -> CoreResult<Vec<Library>> {
    let mut conn = open_registry_connection(registry_db_path)?;
    let (db_path, name, is_active): (String, String, i64) = conn
        .query_row(
            "SELECT db_path, name, is_active FROM libraries WHERE id = ?1 LIMIT 1",
            [library_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|_| CoreError::NotFound(format!("library id {library_id}")))?;

    if is_active == 1 {
        return Err(CoreError::OperationBlocked(
            "cannot delete the active library; switch to another library first".to_string(),
        ));
    }

    let count: i64 = conn.query_row("SELECT COUNT(*) FROM libraries", [], |row| row.get(0))?;
    if count <= 1 {
        return Err(CoreError::OperationBlocked(
            "cannot delete the only remaining library".to_string(),
        ));
    }

    let tx = conn.transaction()?;
    tx.execute("DELETE FROM libraries WHERE id = ?1", [library_id])?;
    tx.commit()?;

    if delete_sqlite_file {
        let base = PathBuf::from(&db_path);
        for suffix in ["", "-wal", "-shm"] {
            let candidate = if suffix.is_empty() {
                base.clone()
            } else {
                let mut os = base.as_os_str().to_os_string();
                os.push(suffix);
                PathBuf::from(os)
            };
            if candidate.exists() {
                std::fs::remove_file(&candidate)?;
            }
        }
    }

    append_audit_log(
        active_db_path,
        "library.delete",
        &serde_json::json!({
            "libraryId": library_id,
            "name": name,
            "deletedSqliteFile": delete_sqlite_file,
        })
        .to_string(),
    )?;

    list_libraries(registry_db_path)
}

pub fn update_library_root_path(
    registry_db_path: &Path,
    db_path: &Path,
    root_path: &Path,
) -> CoreResult<()> {
    let conn = open_registry_connection(registry_db_path)?;
    conn.execute(
        "UPDATE libraries SET root_path = ?1 WHERE db_path = ?2",
        params![
            root_path.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
        ],
    )?;
    Ok(())
}

pub fn read_library_root_path(
    registry_db_path: &Path,
    db_path: &Path,
) -> CoreResult<Option<PathBuf>> {
    let conn = open_registry_connection(registry_db_path)?;
    let root_path: Option<String> = conn
        .query_row(
            "SELECT root_path FROM libraries WHERE db_path = ?1 LIMIT 1",
            [db_path.to_string_lossy().to_string()],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap_or(None);

    let Some(raw) = root_path else {
        return Ok(None);
    };
    // The registered root may be temporarily offline. Keep its identity so a
    // later scan can retry without losing the library configuration.
    Ok(Some(PathBuf::from(raw)))
}

pub fn run_library_health_check(db_path: &Path) -> CoreResult<LibraryHealthReport> {
    library_health_check(db_path)
}

pub fn open_library_storage_location(registry_db_path: &Path, library_id: i64) -> CoreResult<()> {
    let conn = open_registry_connection(registry_db_path)?;
    let db_path: String = conn
        .query_row(
            "SELECT db_path FROM libraries WHERE id = ?1 LIMIT 1",
            [library_id],
            |row| row.get(0),
        )
        .map_err(|_| CoreError::NotFound(format!("library id {library_id}")))?;
    let storage_dir = PathBuf::from(db_path)
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| CoreError::InvalidPath("library storage directory".to_string()))?;

    open_in_default_file_manager(&storage_dir)
}

fn open_in_default_file_manager(path: &Path) -> CoreResult<()> {
    let target = path.to_string_lossy().to_string();
    let status = if cfg!(target_os = "windows") {
        Command::new("explorer").arg(&target).status()?
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(&target).status()?
    } else {
        Command::new("xdg-open").arg(&target).status()?
    };

    if !status.success() {
        return Err(CoreError::OperationBlocked(
            "file manager returned non-success status".to_string(),
        ));
    }
    Ok(())
}

/// Assigns a name and root to the bootstrap library before its first use.
pub fn configure_initial_library(
    registry: &Path,
    db: &Path,
    name: &str,
    root: &Path,
) -> CoreResult<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidInput(
            "library name cannot be empty".into(),
        ));
    }
    let conn = open_registry_connection(registry)?;
    let changed = conn.execute(
        "UPDATE libraries SET name = ?1, root_path = ?2 WHERE db_path = ?3 AND is_active = 1",
        params![name, root.to_string_lossy(), db.to_string_lossy()],
    )?;
    if changed == 0 {
        return Err(CoreError::NotFound("active library".into()));
    }
    Ok(())
}
