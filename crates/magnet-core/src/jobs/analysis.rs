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

fn thumbnail_path(cache: &Path, id: i64) -> PathBuf {
    cache.join(format!("{:06}", id / 1000)).join(format!("{id}.png"))
}

fn physical_thumbnail(db: &Path, portable: bool, stored: &str) -> Option<PathBuf> {
    let path = Path::new(stored);
    if portable {
        if path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) { return None; }
        Some(db.parent()?.join(path))
    } else {
        Some(path.to_owned())
    }
}

/// Queue indexed files for rebuilding, or just legacy/missing cache entries.
pub(super) fn schedule_thumbnails(conn: &Connection, db: &Path, rebuild: bool) -> CoreResult<()> {
    let portable = identity(conn)?.is_some();
    let cache = db.with_extension("thumbnails");
    let mut stmt = conn.prepare(
        "SELECT f.id, f.path, f.ext, a.thumbnail_path,
                a.source_size IS f.size AND a.source_mtime IS f.mtime
         FROM files f
         LEFT JOIN file_analysis a ON a.file_id = f.id
         LEFT JOIN file_sync_state s ON s.file_id = f.id
         WHERE f.kind = 'file' AND s.missing_since IS NULL"
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?,
        r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, bool>(4)?)))?;
    for row in rows {
        let (id, path, ext, stored, current_source) = row?;
        let video = is_video(ext.as_deref());
        if (!video && !is_supported(ext.as_deref()))
            || ((video || is_native_image(ext.as_deref())) && !media_backend_available()) { continue; }
        let current = stored.as_deref().and_then(|s| physical_thumbnail(db, portable, s));
        if !rebuild && current_source && current.as_ref().is_some_and(|p| *p == thumbnail_path(&cache, id) && p.is_file()) { continue; }
        let kind = if video { "video_thumbnail" } else { "image_thumbnail" };
        conn.execute(
            "INSERT INTO reanalysis_queue (path, event_kind, status, created_at, updated_at)
             SELECT ?1, ?2, 'queued', ?3, ?3 WHERE NOT EXISTS
             (SELECT 1 FROM reanalysis_queue WHERE path = ?1 AND event_kind = ?2 AND status IN ('queued','running'))",
            params![path, kind, unix_now()],
        )?;
    }
    Ok(())
}

/// Remove only cache files whose paths match Magnet's generated names.
pub(super) fn clear_thumbnails(conn: &mut Connection, db: &Path) -> CoreResult<()> {
    let cache = db.with_extension("thumbnails");
    if fs::symlink_metadata(&cache).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(CoreError::OperationBlocked("Thumbnail cache is a symbolic link".into()));
    }
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM file_analysis", [])?;
    tx.execute("DELETE FROM reanalysis_queue WHERE event_kind IN ('image_thumbnail','video_thumbnail')", [])?;
    tx.commit()?;
    if !cache.exists() { return Ok(()); }
    for entry in fs::read_dir(&cache)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() {
            if generated_id(&entry.path()).is_some() { fs::remove_file(entry.path())?; }
        } else if kind.is_dir() {
            let dir = entry.path();
            let shard = dir.file_name().and_then(|s| s.to_str()).and_then(|s| s.parse::<i64>().ok());
            if !shard.is_some_and(|n| n >= 0 && dir == cache.join(format!("{n:06}"))) { continue; }
            for child in fs::read_dir(&dir)? {
                let child = child?;
                if child.file_type()?.is_file()
                    && let Some(id) = generated_id(&child.path())
                    && thumbnail_path(&cache, id) == child.path()
                {
                    fs::remove_file(child.path())?;
                }
            }
            let _ = fs::remove_dir(dir);
        }
    }
    Ok(())
}

fn generated_id(path: &Path) -> Option<i64> {
    if path.extension()?.to_str()? != "png" { return None; }
    let stem = path.file_stem()?.to_str()?;
    let id = stem.parse::<i64>().ok()?;
    (id > 0 && stem == id.to_string()).then_some(id)
}

/// Remove unreferenced files from the old flat cache after migration.
pub(super) fn clean_legacy_thumbnails(conn: &Connection, db: &Path) -> CoreResult<()> {
    let cache = db.with_extension("thumbnails");
    if !fs::symlink_metadata(&cache).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink()) { return Ok(()); }
    // A sharded cache usually has no flat files. Avoid scanning the entire
    // analysis table on every worker startup in that case.
    let mut legacy = Vec::new();
    for entry in fs::read_dir(&cache)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && generated_id(&entry.path()).is_some() {
            legacy.push(entry.path());
        }
    }
    if legacy.is_empty() { return Ok(()); }
    let portable = identity(conn)?.is_some();
    let mut stmt = conn.prepare("SELECT thumbnail_path FROM file_analysis")?;
    let mut referenced = std::collections::HashSet::new();
    for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
        if let Some(path) = physical_thumbnail(db, portable, &row?) { referenced.insert(path); }
    }
    for path in legacy {
        if !referenced.contains(&path) { fs::remove_file(path)?; }
    }
    Ok(())
}

pub(crate) fn thumbnail_stats(conn: &Connection, db: &Path) -> CoreResult<(u64, u64, u64)> {
    let portable = identity(conn)?.is_some();
    let cache = db.with_extension("thumbnails");
    let mut stmt = conn.prepare("SELECT file_id, thumbnail_path FROM file_analysis")?;
    let mut count = 0;
    let mut bytes = 0u64;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (id, stored) = row?;
        if let Some(path) = physical_thumbnail(db, portable, &stored)
            && (path == thumbnail_path(&cache, id) || path == cache.join(format!("{id}.png")))
            && let Ok(meta) = fs::metadata(path)
        {
            count += 1;
            bytes = bytes.saturating_add(meta.len());
        }
    }
    Ok((count, bytes, pending(conn)?))
}

pub(super) fn is_supported(ext: Option<&str>) -> bool {
    ext.is_some_and(|v| {
        matches!(
            v.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "ico" | "avif" | "heic" | "heif"
        )
    })
}

pub(super) fn is_native_image(ext: Option<&str>) -> bool {
    ext.is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "avif" | "heic" | "heif"))
}

pub(super) fn media_backend_available() -> bool {
    cfg!(target_os = "macos") || super::mpv_thumbnail::available()
}

pub(super) fn is_video(ext: Option<&str>) -> bool {
    ext.is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "mp4" | "mov" | "mkv" | "webm"))
}

/// Queue only indexed files requested by a visible browser viewport.
pub(super) fn schedule_visible(conn: &mut Connection, db: &Path, root: &Path, paths: &[String]) -> CoreResult<()> {
    let portable = identity(conn)?.is_some();
    let keys = LibraryPaths::load(conn, root)?;
    // Files may live on a slow external drive. Resolve and stat them before
    // taking a SQLite write lock, so readers and other writers can proceed.
    let mut files = Vec::new();
    for path in paths {
        let requested = Path::new(path);
        let ext = requested.extension().and_then(|s| s.to_str());
        if !is_supported(ext) && !is_video(ext) { continue; }
        // Browsing can show files before a library scan has indexed them.
        // Register only the requested file, after verifying it belongs to this library.
        let Ok(physical) = crate::paths::canonical_file_in_root(root, path) else { continue };
        if physical != requested { continue; }
        let Ok(meta) = fs::metadata(&physical) else { continue };
        let size = i64::try_from(meta.len()).ok();
        let mtime = meta.modified().ok().and_then(|v| v.duration_since(UNIX_EPOCH).ok())
            .and_then(|v| i64::try_from(v.as_secs()).ok());
        let key = keys.encode(&physical)?;
        let Some(name) = physical.file_name().and_then(|s| s.to_str()) else { continue };
        files.push((key, name.to_owned(), ext.map(str::to_owned), size, mtime));
    }
    let tx = conn.transaction()?;
    for (key, name, ext, size, mtime) in &files {
        tx.execute(
            "INSERT INTO files (path, name, ext, kind, size, mtime) VALUES (?1, ?2, ?3, 'file', ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET size = excluded.size, mtime = excluded.mtime
             WHERE files.kind = 'file' AND (files.size IS NOT excluded.size OR files.mtime IS NOT excluded.mtime)",
            params![key, name, ext, size, mtime],
        )?;
    }
    tx.commit()?;
    let mut pending = Vec::new();
    for (key, _, _, _, _) in files {
        let record: Option<(Option<String>, Option<String>, bool)> = conn.query_row(
            "SELECT f.ext, a.thumbnail_path, a.source_size IS f.size AND a.source_mtime IS f.mtime
             FROM files f LEFT JOIN file_analysis a ON a.file_id = f.id
             LEFT JOIN file_sync_state s ON s.file_id = f.id
             WHERE f.path = ?1 AND f.kind = 'file' AND s.missing_since IS NULL",
            [&key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        let Some((ext, stored, current)) = record else { continue };
        let video = is_video(ext.as_deref());
        if (!video && !is_supported(ext.as_deref()))
            || ((video || is_native_image(ext.as_deref())) && !media_backend_available()) { continue; }
        if current && stored.as_deref().and_then(|s| physical_thumbnail(db, portable, s))
            .is_some_and(|p| p.is_file()) { continue; }
        pending.push((key, video));
    }
    if pending.is_empty() { return Ok(()); }
    let tx = conn.transaction()?;
    for (key, video) in pending { enqueue(&tx, &key, video)?; }
    tx.commit()?;
    Ok(())
}

fn enqueue(tx: &Transaction<'_>, path: &str, video: bool) -> CoreResult<()> {
    let kind = if video { "video_thumbnail" } else { "image_thumbnail" };
    tx.execute(
        "INSERT INTO reanalysis_queue (path, event_kind, status, created_at, updated_at)
         SELECT ?1, ?2, 'queued', ?3, ?3
         WHERE NOT EXISTS (SELECT 1 FROM reanalysis_queue q WHERE q.path = ?1
           AND q.event_kind = ?2 AND q.status IN ('queued', 'running'))",
        params![path, kind, unix_now()],
    )?;
    Ok(())
}

pub(super) fn drain(conn: &mut Connection, db: &Path, stop: &AtomicBool) -> CoreResult<()> {
    drain_while(conn, db, stop, || true)
}

pub(super) fn drain_while(conn: &mut Connection, db: &Path, stop: &AtomicBool, current: impl Fn() -> bool) -> CoreResult<()> {
    loop {
        if stop.load(Ordering::Relaxed) || !current() {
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
        let job: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT id, path, event_kind FROM reanalysis_queue WHERE event_kind IN ('image_thumbnail', 'video_thumbnail')
             AND status = 'queued' ORDER BY priority, id LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((id, path, kind)) = job else { return Ok(()) };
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
            analyze(conn, db, &physical, &path, kind == "video_thumbnail", stop)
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

fn analyze(conn: &Connection, db: &Path, path: &Path, key: &str, video: bool, stop: &AtomicBool) -> CoreResult<()> {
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
    let cache = db.with_extension("thumbnails");
    fs::create_dir_all(&cache)?;
    let native_image = is_native_image(path.extension().and_then(|s| s.to_str()));
    let (thumbnail, width, height) = if video || native_image {
        #[cfg(target_os = "macos")]
        let native = super::macos_thumbnail::extract(path, video);
        #[cfg(target_os = "macos")]
        let media = match native {
            Err(CoreError::ThumbnailTimeout) => Err(CoreError::ThumbnailTimeout),
            other => other.or_else(|_| super::mpv_thumbnail::extract(path, &cache, stop, video)),
        };
        #[cfg(not(target_os = "macos"))]
        let media = super::mpv_thumbnail::extract(path, &cache, stop, video);
        media?
    } else {
        let mut reader = ImageReader::open(path)?.with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(32_768);
        limits.max_image_height = Some(32_768);
        limits.max_alloc = Some(256 * 1024 * 1024);
        reader.limits(limits);
        let image = reader.decode().map_err(|e| CoreError::OperationBlocked(e.to_string()))?;
        let (width, height) = (image.width(), image.height());
        (image.thumbnail(256, 256), width, height)
    };
    if source_stamp()? != (size, mtime) {
        return Err(CoreError::OperationBlocked(
            "image changed during analysis".into(),
        ));
    }
    let portable = identity(conn)?.is_some();
    let previous: Option<String> = conn.query_row(
        "SELECT thumbnail_path FROM file_analysis WHERE file_id = ?1", [file_id], |r| r.get(0)
    ).optional()?;
    let output = thumbnail_path(&cache, file_id);
    let directory = output.parent().ok_or_else(|| CoreError::InvalidPath("invalid thumbnail directory".into()))?;
    fs::create_dir_all(directory)?;
    let temp = directory.join(format!("{file_id}.tmp"));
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
    if let Some(old) = previous.and_then(|p| physical_thumbnail(db, portable, &p))
        && old == cache.join(format!("{file_id}.png")) && old != output
    {
        let _ = fs::remove_file(old);
    }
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

/// Resolve cached thumbnails in batches without opening the source images.
pub(crate) fn media_thumbnails(conn: &Connection, db: &Path, root: &Path, entries: &[crate::models::file::FileEntry])
    -> CoreResult<std::collections::HashMap<String, PathBuf>>
{
    let paths = LibraryPaths::load(conn, root)?;
    let mut result = std::collections::HashMap::new();
    let mut keys = Vec::new();
    for entry in entries {
        let path = Path::new(&entry.path);
        let ext = path.extension().and_then(|s| s.to_str());
        if !is_video(ext) && !is_supported(ext) { continue; }
        keys.push((paths.encode(path)?, entry.path.as_str()));
    }
    for chunk in keys.chunks(400) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT f.path, a.thumbnail_path FROM files f JOIN file_analysis a ON a.file_id = f.id
             WHERE f.path IN ({placeholders}) AND a.source_size IS f.size AND a.source_mtime IS f.mtime"
        );
        let mut stmt = conn.prepare(&sql)?;
        let originals: std::collections::HashMap<_, _> =
            chunk.iter().map(|(key, original)| (key.as_str(), *original)).collect();
        let rows = stmt.query_map(rusqlite::params_from_iter(chunk.iter().map(|(key, _)| key)), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (key, cached) = row?;
            let Some(original) = originals.get(key.as_str()) else { continue };
            let path = if paths.portable {
                let relative = Path::new(&cached);
                if relative.components().any(|c| !matches!(c, std::path::Component::Normal(_))) { continue; }
                db.parent().ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?.join(relative)
            } else { PathBuf::from(cached) };
            if path.is_file() {
                result.insert((*original).to_string(), path);
            }
        }
    }
    Ok(result)
}

pub(crate) fn pending(conn: &Connection) -> CoreResult<u64> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM reanalysis_queue WHERE event_kind IN ('image_thumbnail', 'video_thumbnail')
         AND status IN ('queued', 'running')",
        [],
        |r| r.get(0),
    )?;
    Ok(count.max(0) as u64)
}

/// Include completed jobs so the browser notices even work finished between polls.
pub(crate) fn thumbnail_activity(conn: &Connection) -> CoreResult<(u64, i64, i64)> {
    let pending = pending(conn)?;
    let (completed, latest) = conn.query_row(
        "SELECT count(*), coalesce(max(id), 0) FROM reanalysis_queue
         WHERE event_kind IN ('image_thumbnail', 'video_thumbnail') AND status = 'completed'",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok((pending, completed, latest))
}

#[cfg(test)]
mod thumbnail_regression {
    use super::*;

    #[test]
    fn missing_and_removed_thumbnails_are_regenerated() -> CoreResult<()> {
        let dir = std::env::temp_dir().join(format!("magnet-thumbnails-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir)?;
        let dir = fs::canonicalize(dir)?;
        let db = dir.join("library.sqlite3");
        crate::db::init_library_database(&db)?;
        let mut conn = crate::db::open_library_connection(&db)?;
        let image = image::DynamicImage::new_rgb8(32, 24);
        for (ext, format) in [
            ("jpg", ImageFormat::Jpeg), ("JPEG", ImageFormat::Jpeg),
            ("png", ImageFormat::Png), ("gif", ImageFormat::Gif),
            ("webp", ImageFormat::WebP), ("bmp", ImageFormat::Bmp), ("ico", ImageFormat::Ico),
        ] {
            let path = dir.join(format!("sample.{ext}"));
            let fixture = if format == ImageFormat::Ico {
                image::DynamicImage::ImageRgba8(image.to_rgba8())
            } else { image.clone() };
            fixture.save_with_format(&path, format).map_err(|e| CoreError::OperationBlocked(e.to_string()))?;
            let meta = fs::metadata(&path)?;
            let mtime = meta.modified()?.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
            conn.execute("INSERT INTO files(path, name, ext, kind, size, mtime) VALUES (?1, ?2, ?3, 'file', ?4, ?5)",
                params![path.to_string_lossy(), format!("sample.{ext}"), ext, meta.len() as i64, mtime])?;
        }
        let stop = AtomicBool::new(false);
        schedule_thumbnails(&conn, &db, false)?;
        assert_eq!(pending(&conn)?, 7);
        drain(&mut conn, &db, &stop)?;
        let count: i64 = conn.query_row("SELECT count(*) FROM file_analysis", [], |r| r.get(0))?;
        assert_eq!(count, 7);
        let cache = db.with_extension("thumbnails");
        for id in 1..=7 {
            let path = thumbnail_path(&cache, id);
            assert!(path.is_file());
            fs::remove_file(path)?;
        }
        schedule_thumbnails(&conn, &db, false)?;
        assert_eq!(pending(&conn)?, 7);
        drain(&mut conn, &db, &stop)?;
        for id in 1..=7 { assert!(thumbnail_path(&cache, id).is_file()); }
        drop(conn);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
