//! Move indexed files without overwriting destinations or changing their IDs.
//! A durable intent allows recovery if the process stops between rename and commit.
use crate::db::{open_library_connection, read_setting, unix_now, upsert_setting};
use crate::error::{CoreError, CoreResult};
use crate::paths::{canonical_file_in_root, canonicalize_within_root};
use crate::portable::LibraryPaths;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

const INTENT: &str = "pending_file_move";

#[derive(Serialize, Deserialize)]
struct MoveIntent {
    id: i64,
    from: String,
    to: String,
    size: u64,
    modified: Option<u64>,
}

fn stamp(path: &Path) -> CoreResult<(u64, Option<u64>)> {
    let meta = fs::metadata(path)?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_nanos()).ok());
    Ok((meta.len(), modified))
}

fn clear_intent(conn: &Connection) -> CoreResult<()> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [INTENT])?;
    Ok(())
}

fn ensure_idle(tx: &Transaction<'_>, key: &str) -> CoreResult<()> {
    let scans: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM scan_jobs WHERE status IN ('queued','running','cancel_requested'))",
        [], |r| r.get(0),
    )?;
    let analyzing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM reanalysis_queue WHERE path = ?1 AND status = 'running')",
        [key],
        |r| r.get(0),
    )?;
    if scans || analyzing {
        return Err(CoreError::OperationBlocked(
            "Wait for the scan or file analysis to finish before moving files".into(),
        ));
    }
    Ok(())
}

fn update_index(tx: &Transaction<'_>, intent: &MoveIntent) -> CoreResult<()> {
    let current: Option<String> = tx
        .query_row("SELECT path FROM files WHERE id = ?1", [intent.id], |r| {
            r.get(0)
        })
        .optional()?;
    if current.as_deref() != Some(&intent.from) {
        return Err(CoreError::OperationBlocked(
            "The indexed file changed during the move".into(),
        ));
    }
    tx.execute(
        "UPDATE files SET path = ?2 WHERE id = ?1",
        params![intent.id, intent.to],
    )?;
    tx.execute("UPDATE reanalysis_queue SET path = ?2, updated_at = ?3 WHERE path = ?1 AND event_kind IN ('image_thumbnail', 'video_thumbnail')",
        params![intent.from, intent.to, unix_now()])?;
    tx.execute("UPDATE file_sync_state SET missing_since = NULL, metadata_sync_status = 'synced' WHERE file_id = ?1", [intent.id])?;
    tx.execute("INSERT INTO operation_audit_log (event_type, detail_json, created_at) VALUES ('file_move', ?1, ?2)",
        params![serde_json::to_string(intent)?, unix_now()])?;
    clear_intent(tx)
}

/// Complete an interrupted rename before the library is scanned again.
pub(crate) fn recover(root: &Path, db: &Path) -> CoreResult<()> {
    super::file_trash::recover(root, db)?;
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let Some(json) = read_setting(&tx, INTENT)? else {
        return Ok(());
    };
    let intent: MoveIntent = serde_json::from_str(&json)?;
    let paths = LibraryPaths::load(&tx, root)?;
    let from = paths.decode(&intent.from)?;
    let to = paths.decode(&intent.to)?;
    match (from.try_exists()?, to.try_exists()?) {
        (true, false) if stamp(&from)? == (intent.size, intent.modified) => clear_intent(&tx)?,
        (false, true) if stamp(&to)? == (intent.size, intent.modified) => {
            update_index(&tx, &intent)?
        }
        _ => {
            return Err(CoreError::OperationBlocked(format!(
                "An interrupted move needs manual review: {} → {}. Preserve both paths until checked.",
                from.display(),
                to.display()
            )));
        }
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn move_file(root: &Path, db: &Path, source: &str, directory: &str) -> CoreResult<()> {
    let raw = Path::new(source);
    if fs::symlink_metadata(raw)?.file_type().is_symlink() {
        return Err(CoreError::InvalidPath(
            "Symbolic links cannot be moved".into(),
        ));
    }
    let from = canonical_file_in_root(root, source)?;
    let directory = canonicalize_within_root(root, directory)?;
    if !directory.is_dir() {
        return Err(CoreError::InvalidPath(
            "Destination must be a directory".into(),
        ));
    }
    let to = directory.join(
        from.file_name()
            .ok_or_else(|| CoreError::InvalidPath("Missing filename".into()))?,
    );
    if from == to {
        return Err(CoreError::InvalidInput(
            "The file is already in this folder".into(),
        ));
    }
    if to.try_exists()? {
        return Err(CoreError::AlreadyExists(to.display().to_string()));
    }
    let (size, modified) = stamp(&from)?;
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if read_setting(&tx, INTENT)?.is_some() {
        return Err(CoreError::OperationBlocked(
            "An interrupted move must be recovered first".into(),
        ));
    }
    let paths = LibraryPaths::load(&tx, root)?;
    let old_key = paths.encode(&from)?;
    let new_key = paths.encode(&to)?;
    ensure_idle(&tx, &old_key)?;
    let indexed: Option<(i64, Option<i64>, Option<i64>, bool)> = tx
        .query_row(
            "SELECT f.id, f.size, f.mtime, s.missing_since IS NOT NULL FROM files f
         LEFT JOIN file_sync_state s ON s.file_id = f.id WHERE f.path = ?1 AND f.kind = 'file'",
            [&old_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((id, indexed_size, indexed_mtime, missing)) = indexed else {
        return Err(CoreError::OperationBlocked(
            "Scan the file before moving it".into(),
        ));
    };
    let seconds = modified.map(|n| (n / 1_000_000_000) as i64);
    if missing || indexed_size != i64::try_from(size).ok() || indexed_mtime != seconds {
        return Err(CoreError::OperationBlocked(
            "The file changed since the last scan; rescan first".into(),
        ));
    }
    let occupied: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE path = ?1)",
        [&new_key],
        |r| r.get(0),
    )?;
    if occupied {
        return Err(CoreError::AlreadyExists(to.display().to_string()));
    }
    let intent = MoveIntent {
        id,
        from: old_key,
        to: new_key,
        size,
        modified,
    };
    upsert_setting(&tx, INTENT, &serde_json::to_string(&intent)?)?;
    tx.commit()?;

    let mut renamed = false;
    let result = (|| -> CoreResult<()> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure_idle(&tx, &intent.from)?;
        if stamp(&from)? != (size, modified) {
            return Err(CoreError::OperationBlocked(
                "The source changed during the move".into(),
            ));
        }
        let occupied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM files WHERE path = ?1)",
            [&intent.to],
            |r| r.get(0),
        )?;
        if occupied {
            return Err(CoreError::AlreadyExists(to.display().to_string()));
        }
        rename_no_replace(&from, &to)?;
        renamed = true;
        update_index(&tx, &intent)?;
        tx.commit()?;
        Ok(())
    })();
    if let Err(error) = result {
        if renamed && let Err(rollback) = rename_no_replace(&to, &from) {
            return Err(CoreError::OperationBlocked(format!(
                "Move interrupted; file may be at {}. Recovery is pending: {error}; rollback failed: {rollback}",
                to.display()
            )));
        }
        clear_intent(&conn)?;
        return Err(error);
    }
    Ok(())
}

#[cfg(target_family = "unix")]
fn rename_no_replace(from: &Path, to: &Path) -> CoreResult<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let cpath = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|_| CoreError::InvalidPath("Path contains a null byte".into()))
    };
    let from = cpath(from)?;
    let to = cpath(to)?;
    #[cfg(target_os = "macos")]
    let result =
        unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) as libc::c_long };
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    return Err(CoreError::OperationBlocked(
        "Safe rename is unavailable on this platform".into(),
    ));
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::EXDEV) {
            return Err(CoreError::OperationBlocked("Moving between volumes is not supported; use Missing Files to relink after copying".into()));
        }
        return Err(error.into());
    }
    Ok(())
}

#[cfg(windows)]
fn rename_no_replace(from: &Path, to: &Path) -> CoreResult<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new: *const u16) -> i32;
    }
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn rename_no_replace(_: &Path, _: &Path) -> CoreResult<()> {
    Err(CoreError::OperationBlocked(
        "Safe rename is unavailable on this platform".into(),
    ))
}
