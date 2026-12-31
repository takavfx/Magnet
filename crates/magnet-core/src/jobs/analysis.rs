//! Image dimensions and local thumbnail cache, backed by the reanalysis queue.
use crate::db::unix_now;
use crate::error::{CoreError, CoreResult};
use crate::models::file::FilePreview;
use crate::portable::{LibraryPaths, files_directory, identity};
use image::{ImageFormat, ImageReader, Limits};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

pub(super) fn is_supported(ext: Option<&str>) -> bool {
    ext.is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp"
        )
    })
}

pub(super) fn enqueue(tx: &Transaction<'_>, file_id: i64, path: &str) -> CoreResult<()> {
    tx.execute(
        "INSERT INTO reanalysis_queue (path, event_kind, status, created_at, updated_at)
         SELECT ?2, 'image_thumbnail', 'queued', ?3, ?3
         FROM files f LEFT JOIN file_analysis a ON a.file_id = f.id
         WHERE f.id = ?1 AND (a.file_id IS NULL OR a.source_size IS NOT f.size
           OR a.source_mtime IS NOT f.mtime)
         AND NOT EXISTS (SELECT 1 FROM reanalysis_queue q WHERE q.path = ?2
           AND q.event_kind = 'image_thumbnail' AND q.status IN ('queued', 'running'))",
        params![file_id, path, unix_now()],
    )?;
    Ok(())
}

pub(super) fn drain(conn: &mut Connection, db: &Path, stop: &AtomicBool) -> CoreResult<()> {
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let scan_waiting: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM scan_jobs WHERE status = 'queued')",
            [],
            |r| r.get(0),
        )?;
        if scan_waiting {
            return Ok(());
        }
        let job: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, path FROM reanalysis_queue WHERE event_kind = 'image_thumbnail'
             AND status = 'queued' ORDER BY priority, id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, path)) = job else { return Ok(()) };
        conn.execute(
            "UPDATE reanalysis_queue SET status = 'running', error_message = NULL, updated_at = ?2 WHERE id = ?1",
            params![id, unix_now()],
        )?;
        let result = (|| {
            let physical = if identity(conn)?.is_some() {
                LibraryPaths::load(conn, &files_directory(db)?)?.decode(&path)?
            } else {
                PathBuf::from(&path)
            };
            analyze(conn, db, &physical, &path)
        })();
        let (status, detail) = match result {
            Ok(()) => ("completed", None),
            Err(error) => ("failed", Some(error.to_string())),
        };
        // Keep the event kind stable; failed jobs can be retried by a later scan.
        conn.execute(
            "UPDATE reanalysis_queue SET status = ?2, updated_at = ?3, error_message = ?4 WHERE id = ?1",
            params![id, status, unix_now(), detail],
        )?;
        if let Some(error) = detail {
            eprintln!("Magnet image analysis ({path}): {error}");
        }
    }
}

fn analyze(conn: &Connection, db: &Path, path: &Path, key: &str) -> CoreResult<()> {
    if fs::canonicalize(path)? != path {
        return Err(CoreError::InvalidPath(
            "image path changed during analysis".into(),
        ));
    }
    let indexed: Option<(i64, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT id, size, mtime FROM files WHERE path = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((file_id, size, mtime)) = indexed else {
        return Ok(());
    };
    let source_stamp = || -> CoreResult<(Option<i64>, Option<i64>)> {
        let meta = fs::metadata(path)?;
        Ok((
            i64::try_from(meta.len()).ok(),
            meta.modified()
                .ok()
                .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
                .map(|v| v.as_secs() as i64),
        ))
    };
    if source_stamp()? != (size, mtime) {
        return Err(CoreError::OperationBlocked(
            "image changed; rescan the library".into(),
        ));
    }
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(32_768);
    limits.max_image_height = Some(32_768);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|e| CoreError::OperationBlocked(e.to_string()))?;
    let (width, height) = (image.width(), image.height());
    let thumbnail = image.thumbnail(256, 256);
    if source_stamp()? != (size, mtime) {
        return Err(CoreError::OperationBlocked(
            "image changed during analysis".into(),
        ));
    }
    let cache = db.with_extension("thumbnails");
    fs::create_dir_all(&cache)?;
    let output = cache.join(format!("{file_id}.png"));
    let temp = cache.join(format!("{file_id}.tmp"));
    thumbnail
        .save_with_format(&temp, ImageFormat::Png)
        .map_err(|e| CoreError::OperationBlocked(e.to_string()))?;
    fs::rename(&temp, &output)?;
    let stored_output = if identity(conn)?.is_some() {
        output
            .strip_prefix(
                db.parent()
                    .ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?,
            )
            .map_err(|_| CoreError::InvalidPath("invalid thumbnail path".into()))?
            .to_string_lossy()
            .into_owned()
    } else {
        output.to_string_lossy().into_owned()
    };
    conn.execute(
        "INSERT INTO file_analysis (file_id, width, height, thumbnail_path, source_size, source_mtime)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(file_id) DO UPDATE SET width = excluded.width, height = excluded.height,
         thumbnail_path = excluded.thumbnail_path, source_size = excluded.source_size,
         source_mtime = excluded.source_mtime",
        params![file_id, width, height, stored_output, size, mtime],
    )?;
    Ok(())
}

pub(crate) fn enrich_preview(
    conn: &Connection,
    db: &Path,
    root: &Path,
    preview: &mut FilePreview,
) -> CoreResult<()> {
    let paths = LibraryPaths::load(conn, root)?;
    let key = paths.encode(Path::new(&preview.path))?;
    let analysis: Option<(String, u32, u32)> = conn
        .query_row(
            "SELECT a.thumbnail_path, a.width, a.height FROM file_analysis a
         JOIN files f ON f.id = a.file_id WHERE f.path = ?1
         AND a.source_size IS f.size AND a.source_mtime IS f.mtime
         AND f.size IS ?2 AND f.mtime IS ?3",
            params![
                key,
                preview.size.and_then(|v| i64::try_from(v).ok()),
                preview
                    .modified_unix_secs
                    .and_then(|v| i64::try_from(v).ok())
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((path, width, height)) = analysis {
        let physical = if paths.portable {
            if Path::new(&path)
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return Err(CoreError::InvalidPath("invalid thumbnail key".into()));
            }
            db.parent()
                .ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?
                .join(path)
        } else {
            PathBuf::from(path)
        };
        if physical.is_file() {
            preview.thumbnail_path = Some(physical.to_string_lossy().into_owned());
        }
        preview.image_width = Some(width);
        preview.image_height = Some(height);
    }
    Ok(())
}

pub(crate) fn pending(conn: &Connection) -> CoreResult<u64> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM reanalysis_queue WHERE event_kind = 'image_thumbnail'
         AND status IN ('queued', 'running')",
        [],
        |r| r.get(0),
    )?;
    Ok(count.max(0) as u64)
}
