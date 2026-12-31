use crate::db::{open_library_connection, unix_now};
use crate::error::{CoreError, CoreResult};
use crate::patterns::{parse_patterns, should_exclude_path};
use crate::portable::{LibraryPaths, files_directory, identity};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::collections::HashSet;
use std::fs;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread;
use std::time::UNIX_EPOCH;

const BATCH_SIZE: usize = 128;

/// One worker per Core. Jobs are persisted in each library's local database.
#[derive(Debug)]
pub struct ScanWorker {
    sender: mpsc::Sender<(PathBuf, Option<Arc<File>>)>,
    stopping: Arc<AtomicBool>,
}

impl Default for ScanWorker {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel::<(PathBuf, Option<Arc<File>>)>();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        thread::spawn(move || {
            let mut recovered = HashSet::new();
            while let Ok((db, _lease)) = receiver.recv() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let result = (|| -> CoreResult<()> {
                    let mut conn = open_library_connection(&db)?;
                    if !recovered.contains(&db) {
                        // This worker assumes one Magnet process owns a library database.
                        conn.execute_batch(
                            "UPDATE scan_jobs SET status = 'queued', files_seen = 0 WHERE status = 'running';
                             UPDATE scan_jobs SET status = 'cancelled' WHERE status = 'cancel_requested';
                             UPDATE reanalysis_queue SET status = 'queued' WHERE event_kind = 'image_thumbnail' AND status = 'running';"
                        )?;
                        recovered.insert(db.clone());
                    }
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let job: Option<(i64, String)> = conn.query_row(
                            "SELECT id, root_path FROM scan_jobs WHERE status = 'queued' ORDER BY id LIMIT 1",
                            [], |r| Ok((r.get(0)?, r.get(1)?)),
                        ).optional()?;
                        let Some((id, root)) = job else { break };
                        let claimed = conn.execute(
                            "UPDATE scan_jobs SET status = 'running', files_seen = 0, error_message = NULL,
                             updated_at = ?2 WHERE id = ?1 AND status = 'queued'",
                            params![id, unix_now()],
                        )?;
                        if claimed == 0 {
                            continue;
                        }
                        let scan_root = if identity(&conn)?.is_some() && root == "." {
                            files_directory(&db)?
                        } else {
                            PathBuf::from(&root)
                        };
                        let result = scan(&mut conn, id, &scan_root, &stop);
                        let (status, error) = match result {
                            Ok(ScanEnd::Complete) => ("completed", None),
                            Ok(ScanEnd::Cancelled) => ("cancelled", None),
                            Ok(ScanEnd::Stopping) => ("queued", None),
                            Err(e) => ("failed", Some(e.to_string())),
                        };
                        conn.execute(
                            "UPDATE scan_jobs SET status = CASE WHEN status = 'cancel_requested'
                             THEN 'cancelled' ELSE ?2 END, error_message = ?3, updated_at = ?4
                             WHERE id = ?1 AND status IN ('running', 'cancel_requested')",
                            params![id, status, error, unix_now()],
                        )?;
                    }
                    super::analysis::drain(&mut conn, &db, &stop)?;
                    Ok(())
                })();
                // A failed database open leaves the durable job available for the next wake.
                if let Err(error) = result {
                    eprintln!("Magnet scan worker: {error}");
                }
            }
        });
        Self { sender, stopping }
    }
}

impl ScanWorker {
    pub(crate) fn wake(&self, db: PathBuf, lease: Option<Arc<File>>) -> CoreResult<()> {
        self.sender
            .send((db, lease))
            .map_err(|_| CoreError::OperationBlocked("scan worker stopped".into()))
    }
}

impl Drop for ScanWorker {
    fn drop(&mut self) {
        // Do not block the UI on a potentially slow network filesystem call.
        self.stopping.store(true, Ordering::Relaxed);
        // Wake the receiver so it can exit after observing the stop flag.
        let _ = self.sender.send((PathBuf::new(), None));
    }
}

enum ScanEnd {
    Complete,
    Cancelled,
    Stopping,
}

fn checkpoint(conn: &Connection, id: i64, stop: &AtomicBool) -> CoreResult<Option<ScanEnd>> {
    if stop.load(Ordering::Relaxed) {
        return Ok(Some(ScanEnd::Stopping));
    }
    let status: String =
        conn.query_row("SELECT status FROM scan_jobs WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
    if status == "cancel_requested" {
        return Ok(Some(ScanEnd::Cancelled));
    }
    Ok(None)
}

struct FoundFile {
    path: String,
    name: String,
    ext: Option<String>,
    size: i64,
    mtime: Option<i64>,
}

fn scan(conn: &mut Connection, id: i64, root: &Path, stop: &AtomicBool) -> CoreResult<ScanEnd> {
    let canonical = fs::canonicalize(root)?;
    if canonical != root || !canonical.is_dir() {
        return Err(CoreError::InvalidPath(
            "scan root is no longer the registered directory".into(),
        ));
    }
    let root_identity = directory_identity(root)?;
    // A restarted scan starts from the beginning; discard its previous sightings.
    conn.execute(
        "UPDATE file_sync_state SET last_scan_id = NULL WHERE last_scan_id = ?1",
        [id],
    )?;
    let dirs = crate::db::read_setting(conn, "exclusion_dir_patterns")?
        .map(|s| parse_patterns(&s))
        .unwrap_or_default();
    let files = crate::db::read_setting(conn, "exclusion_file_patterns")?
        .map(|s| parse_patterns(&s))
        .unwrap_or_else(|| {
            parse_patterns(&crate::models::settings::AppSettings::default().exclusion_file_patterns)
        });
    let mut stack = vec![canonical.clone()];
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    let mut seen = 0i64;
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        if let Some(end) = checkpoint(conn, id, stop)? {
            return Ok(end);
        }
        // Do not follow directory symlinks, including ones replaced while scanning.
        if fs::symlink_metadata(&dir)?.file_type().is_symlink() || fs::canonicalize(&dir)? != dir {
            return Err(CoreError::InvalidPath(format!(
                "directory changed during scan: {}",
                dir.display()
            )));
        }
        for entry in fs::read_dir(&dir)? {
            visited += 1;
            if visited % BATCH_SIZE == 0
                && let Some(end) = checkpoint(conn, id, stop)?
            {
                return Ok(end);
            }
            let entry = entry?;
            let path = entry.path();
            let ty = entry.file_type()?;
            if ty.is_symlink() {
                continue;
            }
            if should_exclude_path(
                &path,
                if ty.is_dir() { &dirs } else { &[] },
                if ty.is_dir() { &[] } else { &files },
            ) {
                continue;
            }
            if ty.is_dir() {
                stack.push(path);
            } else if ty.is_file() {
                let metadata = entry.metadata()?;
                batch.push(FoundFile {
                    path: path.to_string_lossy().into_owned(),
                    name: entry.file_name().to_string_lossy().into_owned(),
                    ext: path.extension().map(|v| v.to_string_lossy().into_owned()),
                    size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
                    mtime: metadata
                        .modified()
                        .ok()
                        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
                        .map(|v| v.as_secs() as i64),
                });
                seen += 1;
                if batch.len() >= BATCH_SIZE {
                    if let Some(end) = checkpoint(conn, id, stop)? {
                        return Ok(end);
                    }
                    save_batch(conn, root, id, &batch, seen)?;
                    batch.clear();
                }
            }
        }
    }
    if let Some(end) = checkpoint(conn, id, stop)? {
        return Ok(end);
    }
    save_batch(conn, root, id, &batch, seen)?;
    if fs::canonicalize(root)? != canonical || directory_identity(root)? != root_identity {
        return Err(CoreError::InvalidPath(
            "scan root became unavailable".into(),
        ));
    }
    // Keep file rows and tag associations. Mark unseen files only after a full successful scan.
    let prefix = LibraryPaths::load(conn, root)?.prefix(root)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let status: String = tx.query_row("SELECT status FROM scan_jobs WHERE id = ?1", [id], |r| {
        r.get(0)
    })?;
    if status == "cancel_requested" {
        return Ok(ScanEnd::Cancelled);
    }
    let indexed: i64 = tx.query_row(
        "SELECT count(*) FROM files WHERE substr(path, 1, length(?1)) = ?1",
        [&prefix],
        |r| r.get(0),
    )?;
    if seen == 0 && indexed > 0 {
        return Err(CoreError::OperationBlocked(
            "empty scan of an indexed root; check storage availability".into(),
        ));
    }
    tx.execute(
        "INSERT INTO file_sync_state (file_id, missing_since, metadata_sync_status)
         SELECT id, ?2, 'missing' FROM files WHERE substr(path, 1, length(?1)) = ?1
         ON CONFLICT(file_id) DO NOTHING",
        params![prefix, unix_now()],
    )?;
    tx.execute(
        "UPDATE file_sync_state SET missing_since = COALESCE(missing_since, ?3),
         metadata_sync_status = 'missing'
         WHERE (last_scan_id IS NULL OR last_scan_id != ?2)
         AND file_id IN (SELECT id FROM files WHERE substr(path, 1, length(?1)) = ?1)",
        params![prefix, id, unix_now()],
    )?;
    // Commit completion together with the missing markers so cancellation cannot race it.
    tx.execute(
        "UPDATE scan_jobs SET status = 'completed', updated_at = ?2 WHERE id = ?1",
        params![id, unix_now()],
    )?;
    tx.commit()?;
    Ok(ScanEnd::Complete)
}

fn directory_identity(path: &Path) -> CoreResult<(u64, u64)> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_dir() {
        return Err(CoreError::InvalidPath(
            "scan root is not a directory".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        // Not all platforms expose a stable directory identity.
        Ok((0, 0))
    }
}

fn save_batch(
    conn: &mut Connection,
    root: &Path,
    id: i64,
    batch: &[FoundFile],
    seen: i64,
) -> CoreResult<()> {
    let tx = conn.transaction()?;
    let paths = LibraryPaths::load(&tx, root)?;
    {
        let mut file = tx.prepare_cached(
            "INSERT INTO files (path, name, ext, kind, size, mtime) VALUES (?1, ?2, ?3, 'file', ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET name = excluded.name, ext = excluded.ext,
             kind = excluded.kind, size = excluded.size, mtime = excluded.mtime RETURNING id"
        )?;
        let mut sync = tx.prepare_cached(
            "INSERT INTO file_sync_state (file_id, last_seen_at, missing_since, metadata_sync_status, last_scan_id)
             VALUES (?1, ?2, NULL, 'synced', ?3)
             ON CONFLICT(file_id) DO UPDATE SET last_seen_at = excluded.last_seen_at,
             missing_since = NULL, metadata_sync_status = 'synced', last_scan_id = excluded.last_scan_id"
        )?;
        let now = unix_now();
        for item in batch {
            let key = paths.encode(Path::new(&item.path))?;
            let file_id: i64 = file.query_row(
                params![key, item.name, item.ext, item.size, item.mtime],
                |r| r.get(0),
            )?;
            sync.execute(params![file_id, now, id])?;
            if super::analysis::is_supported(item.ext.as_deref()) {
                super::analysis::enqueue(&tx, file_id, &key)?;
            }
        }
    }
    tx.execute(
        "UPDATE scan_jobs SET files_seen = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, seen, unix_now()],
    )?;
    tx.commit()?;
    Ok(())
}
