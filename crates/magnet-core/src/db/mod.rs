use crate::error::{CoreError, CoreResult};
use crate::models::settings::{LibraryHealthIssue, LibraryHealthReport};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_VERSION: i64 = 3;
const MIGRATIONS: [&str; 3] = [
    include_str!("../../migrations/001_init.sql"),
    include_str!("../../migrations/002_scan_jobs.sql"),
    include_str!("../../migrations/003_portable_library.sql"),
];

/// Current UNIX timestamp in seconds.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs() as i64)
        .unwrap_or(0)
}

/// Open local libraries with WAL and portable libraries with a rollback journal.
pub fn open_library_connection(db_path: &Path) -> CoreResult<Connection> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let has_portable_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'portable_library')",
        [],
        |row| row.get(0),
    )?;
    let portable = has_portable_table && crate::portable::identity(&conn)?.is_some();
    let desired = if portable { "delete" } else { "wal" };
    let current: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if !current.eq_ignore_ascii_case(desired) {
        let actual: String = conn.query_row(
            if portable {
                "PRAGMA journal_mode=DELETE"
            } else {
                "PRAGMA journal_mode=WAL"
            },
            [],
            |row| row.get(0),
        )?;
        if !actual.eq_ignore_ascii_case(desired) {
            return Err(CoreError::OperationBlocked(format!(
                "Could not enable SQLite journal mode {desired}"
            )));
        }
    }
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

/// Opens the library registry SQLite connection.
pub fn open_registry_connection(registry_path: &Path) -> CoreResult<Connection> {
    let conn = Connection::open(registry_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

/// Creates parent directories if needed and applies pending library migrations.
pub fn init_library_database(db_path: &Path) -> CoreResult<()> {
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Creation is explicit: ordinary connections must never recreate a missing
    // database, for example after an external volume is disconnected.
    drop(Connection::open(db_path)?);
    let mut conn = open_library_connection(db_path)?;
    apply_migrations(&mut conn)
}

/// Initializes the central registry database and registers the default library if absent.
/// Returns the `db_path` of the currently active library.
pub fn init_registry_database(
    registry_path: &Path,
    default_library_db_path: &Path,
) -> CoreResult<String> {
    if let Some(parent) = registry_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let conn = open_registry_connection(registry_path)?;
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS libraries (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          name TEXT NOT NULL,
          db_path TEXT NOT NULL UNIQUE,
          root_path TEXT,
          is_active INTEGER NOT NULL DEFAULT 0,
          created_at INTEGER NOT NULL
        );
        "#,
    )?;
    let has_uuid: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('libraries') WHERE name = 'library_uuid')",
        [],
        |row| row.get(0),
    )?;
    if !has_uuid {
        conn.execute_batch("ALTER TABLE libraries ADD COLUMN library_uuid TEXT;")?;
    }
    conn.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS idx_libraries_uuid ON libraries(library_uuid) WHERE library_uuid IS NOT NULL;")?;

    let count: i64 = conn.query_row("SELECT COUNT(*) FROM libraries", [], |row| row.get(0))?;
    let default_path = default_library_db_path.to_string_lossy().to_string();
    if count == 0 {
        conn.execute(
            "INSERT INTO libraries (name, db_path, root_path, is_active, created_at)
             VALUES (?1, ?2, NULL, 1, ?3)",
            params!["Default", default_path, unix_now()],
        )?;
    }

    let active_db_path: Option<String> = conn
        .query_row(
            "SELECT db_path FROM libraries WHERE is_active = 1 LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;

    if let Some(active) = active_db_path {
        return Ok(active);
    }

    // Fallback: activate the first available library if none is marked active.
    let first_id: i64 = conn.query_row(
        "SELECT id FROM libraries ORDER BY id ASC LIMIT 1",
        [],
        |row| row.get(0),
    )?;
    conn.execute(
        "UPDATE libraries SET is_active = 1 WHERE id = ?1",
        [first_id],
    )?;
    let active: String = conn.query_row(
        "SELECT db_path FROM libraries WHERE id = ?1",
        [first_id],
        |row| row.get(0),
    )?;
    Ok(active)
}

fn apply_migrations(conn: &mut Connection) -> CoreResult<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL)",
        [],
    )?;

    let tx = conn.transaction()?;
    let mut version: i64 = tx
        .query_row("SELECT version FROM schema_version LIMIT 1", [], |row| {
            row.get(0)
        })
        .optional()?
        .unwrap_or(0);

    while version < SCHEMA_VERSION {
        let migration = MIGRATIONS
            .get(version as usize)
            .ok_or_else(|| CoreError::NotFound(format!("migration v{}", version + 1)))?;
        tx.execute_batch(migration)?;
        version += 1;
        tx.execute("DELETE FROM schema_version", [])?;
        tx.execute(
            "INSERT INTO schema_version (version) VALUES (?1)",
            [version],
        )?;
    }

    tx.commit()?;
    Ok(())
}

pub fn read_setting(conn: &Connection, key: &str) -> CoreResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1 LIMIT 1",
            [key],
            |row| row.get::<_, String>(0),
        )
        .optional()?)
}

pub fn upsert_setting(conn: &Connection, key: &str, value: &str) -> CoreResult<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Checks schema version and relational integrity on the library database.
pub fn library_health_check(db_path: &Path) -> CoreResult<LibraryHealthReport> {
    let conn = open_library_connection(db_path)?;

    let current_schema_version = conn
        .query_row("SELECT version FROM schema_version LIMIT 1", [], |row| {
            row.get::<_, i64>(0)
        })
        .optional()?
        .unwrap_or(0);

    let mut issues = Vec::new();
    if current_schema_version < SCHEMA_VERSION {
        issues.push(LibraryHealthIssue {
            code: "schema_version_outdated".to_string(),
            message: "Database schema version is older than application expectation".to_string(),
            count: SCHEMA_VERSION - current_schema_version,
        });
    } else if current_schema_version > SCHEMA_VERSION {
        issues.push(LibraryHealthIssue {
            code: "schema_version_newer_than_app".to_string(),
            message: "Database schema version is newer than this application build".to_string(),
            count: current_schema_version - SCHEMA_VERSION,
        });
    }

    let orphan_checks = [
        (
            "orphan_file_tags_file_id",
            "file_tags contains rows referencing missing files",
            "SELECT COUNT(*) FROM file_tags ft LEFT JOIN files f ON f.id = ft.file_id WHERE f.id IS NULL",
        ),
        (
            "orphan_file_tags_tag_id",
            "file_tags contains rows referencing missing tags",
            "SELECT COUNT(*) FROM file_tags ft LEFT JOIN tags t ON t.id = ft.tag_id WHERE t.id IS NULL",
        ),
        (
            "broken_tag_relations",
            "tag_relations contains rows referencing missing tags",
            "SELECT COUNT(*) FROM tag_relations tr
             LEFT JOIN tags p ON p.id = tr.parent_tag_id
             LEFT JOIN tags c ON c.id = tr.child_tag_id
             WHERE p.id IS NULL OR c.id IS NULL",
        ),
        (
            "orphan_file_sync_state",
            "file_sync_state contains rows referencing missing files",
            "SELECT COUNT(*) FROM file_sync_state fs LEFT JOIN files f ON f.id = fs.file_id WHERE f.id IS NULL",
        ),
    ];

    for (code, message, sql) in orphan_checks {
        let count: i64 = conn.query_row(sql, [], |row| row.get(0))?;
        if count > 0 {
            issues.push(LibraryHealthIssue {
                code: code.to_string(),
                message: message.to_string(),
                count,
            });
        }
    }

    Ok(LibraryHealthReport {
        ok: issues.is_empty(),
        checked_at: unix_now(),
        expected_schema_version: SCHEMA_VERSION,
        current_schema_version,
        issues,
    })
}

pub fn append_audit_log(db_path: &Path, event_type: &str, detail_json: &str) -> CoreResult<()> {
    let conn = open_library_connection(db_path)?;
    conn.execute(
        "INSERT INTO operation_audit_log (event_type, detail_json, created_at) VALUES (?1, ?2, ?3)",
        params![event_type, detail_json, unix_now()],
    )?;
    Ok(())
}

pub fn append_permission_error(db_path: &Path, path: &str, error_message: &str) -> CoreResult<()> {
    let conn = open_library_connection(db_path)?;
    conn.execute(
        "INSERT INTO permission_errors (path, error_message, created_at) VALUES (?1, ?2, ?3)",
        params![path, error_message, unix_now()],
    )?;
    Ok(())
}

/// Creates a consistent SQLite snapshot using `VACUUM INTO` and trims old snapshots.
pub fn create_library_snapshot(
    db_path: &Path,
    retention_count: i64,
    reason: &str,
) -> CoreResult<String> {
    let now = unix_now();
    let parent = db_path
        .parent()
        .ok_or_else(|| CoreError::InvalidPath("invalid db path for snapshot".to_string()))?;
    let snapshots_dir = parent.join("snapshots");
    fs::create_dir_all(&snapshots_dir)?;

    let stem = db_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "library".to_string());
    let name = format!("{stem}-{now}");
    let snapshot_path = snapshots_dir.join(format!("{name}.sqlite3"));

    let conn = open_library_connection(db_path)?;
    let escaped_path = snapshot_path.to_string_lossy().replace('\'', "''");
    conn.execute_batch(&format!("VACUUM INTO '{escaped_path}';"))?;

    conn.execute(
        "INSERT INTO library_snapshots (name, file_path, reason, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            name,
            snapshot_path.to_string_lossy().to_string(),
            reason,
            now
        ],
    )?;

    let keep = retention_count.max(1);
    let mut stmt = conn.prepare(
        "SELECT id, file_path FROM library_snapshots
         ORDER BY created_at DESC, id DESC
         LIMIT -1 OFFSET ?1",
    )?;
    let expired: Vec<(i64, String)> = stmt
        .query_map([keep], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    for (id, file_path) in expired {
        let _ = fs::remove_file(&file_path);
        conn.execute("DELETE FROM library_snapshots WHERE id = ?1", [id])?;
    }

    Ok(snapshot_path.to_string_lossy().to_string())
}
