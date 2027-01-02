//! Move files to the system trash and retain index metadata for recovery.
use crate::db::{open_library_connection, read_setting, unix_now, upsert_setting};
use crate::error::{CoreError, CoreResult};
use crate::paths::canonical_file_in_root;
use crate::portable::LibraryPaths;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::UNIX_EPOCH};

const INTENT: &str = "pending_file_trash";

#[derive(Serialize, Deserialize)]
struct TrashIntent {
    key: String,
    size: u64,
    modified: Option<u64>,
}

fn stamp(path: &Path) -> CoreResult<(u64, Option<u64>)> {
    let meta = fs::metadata(path)?;
    Ok((meta.len(), meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_nanos()).ok())))
}

fn clear(tx: &Connection) -> CoreResult<()> {
    tx.execute("DELETE FROM settings WHERE key = ?1", [INTENT])?;
    Ok(())
}

fn finish(tx: &Transaction<'_>, intent: &TrashIntent) -> CoreResult<()> {
    // Keep file IDs and tags so a restored file can be relinked.
    tx.execute(
        "INSERT INTO file_sync_state (file_id, missing_since, metadata_sync_status)
         SELECT id, ?2, 'missing' FROM files WHERE path = ?1 AND kind = 'file'
         ON CONFLICT(file_id) DO UPDATE SET missing_since = excluded.missing_since,
         metadata_sync_status = excluded.metadata_sync_status",
        params![intent.key, unix_now()],
    )?;
    tx.execute("DELETE FROM reanalysis_queue WHERE path = ?1 AND event_kind IN ('image_thumbnail','video_thumbnail') AND status != 'running'", [&intent.key])?;
    tx.execute("INSERT INTO operation_audit_log (event_type, detail_json, created_at) VALUES ('file_trash', ?1, ?2)",
        params![serde_json::to_string(intent)?, unix_now()])?;
    clear(tx)
}

pub(crate) fn recover(root: &Path, db: &Path) -> CoreResult<()> {
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(json) = read_setting(&tx, INTENT)? else { return Ok(()) };
    let intent: TrashIntent = serde_json::from_str(&json)?;
    let path = LibraryPaths::load(&tx, root)?.decode(&intent.key)?;
    match path.try_exists()? {
        false => finish(&tx, &intent)?,
        true if stamp(&path)? == (intent.size, intent.modified) => clear(&tx)?,
        true => return Err(CoreError::OperationBlocked(format!(
            "An interrupted trash operation needs review: {}", path.display()
        ))),
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn trash(root: &Path, db: &Path, source: &str) -> CoreResult<()> {
    if fs::symlink_metadata(source)?.file_type().is_symlink() {
        return Err(CoreError::InvalidPath("Symbolic links cannot be trashed".into()));
    }
    let path = canonical_file_in_root(root, source)?;
    let (size, modified) = stamp(&path)?;
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if read_setting(&tx, INTENT)?.is_some() {
        return Err(CoreError::OperationBlocked("An interrupted trash operation must be reviewed first".into()));
    }
    let key = LibraryPaths::load(&tx, root)?.encode(&path)?;
    let busy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM scan_jobs WHERE status IN ('queued','running','cancel_requested'))
         OR EXISTS(SELECT 1 FROM reanalysis_queue WHERE path = ?1 AND status = 'running')",
        [&key], |r| r.get(0),
    )?;
    if busy {
        return Err(CoreError::OperationBlocked("Wait for the scan or file analysis to finish before deleting".into()));
    }
    let intent = TrashIntent { key, size, modified };
    upsert_setting(&tx, INTENT, &serde_json::to_string(&intent)?)?;
    tx.commit()?;

    let result = (|| -> CoreResult<()> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let busy: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM scan_jobs WHERE status IN ('queued','running','cancel_requested'))
             OR EXISTS(SELECT 1 FROM reanalysis_queue WHERE path = ?1 AND status = 'running')",
            [&intent.key], |r| r.get(0),
        )?;
        if busy || fs::symlink_metadata(&path)?.file_type().is_symlink() || stamp(&path)? != (size, modified) {
            return Err(CoreError::OperationBlocked("The file changed or is in use; try again".into()));
        }
        system_trash(&path)?;
        if path.try_exists()? {
            return Err(CoreError::OperationBlocked("The file was not moved to Trash".into()));
        }
        finish(&tx, &intent)?;
        tx.commit()?;
        Ok(())
    })();
    if result.is_err() && path.try_exists().unwrap_or(false)
        && stamp(&path).is_ok_and(|s| s == (size, modified))
    {
        clear(&conn)?;
    }
    result
}

#[cfg(target_os = "macos")]
fn system_trash(path: &Path) -> CoreResult<()> {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" { fn magnet_macos_trash(path: *const u8, length: usize) -> i32; }
    let bytes = path.as_os_str().as_bytes();
    if unsafe { magnet_macos_trash(bytes.as_ptr(), bytes.len()) } == 1 { Ok(()) }
    else { Err(CoreError::OperationBlocked("Could not move the file to macOS Trash".into())) }
}

#[cfg(target_os = "linux")]
fn system_trash(path: &Path) -> CoreResult<()> {
    let status = std::process::Command::new("gio").args(["trash", "--"]).arg(path).status()?;
    if status.success() { Ok(()) }
    else { Err(CoreError::OperationBlocked("Could not move the file to Trash using gio".into())) }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn system_trash(_: &Path) -> CoreResult<()> {
    Err(CoreError::OperationBlocked("System Trash is not available on this platform".into()))
}
