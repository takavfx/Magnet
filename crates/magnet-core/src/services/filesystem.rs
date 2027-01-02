use crate::db::{append_permission_error, open_library_connection, read_setting};
use crate::error::{CoreError, CoreResult};
use crate::models::file::{FileEntry, FileKind, FilePreview, PreviewKind};
use crate::models::tag::{TagFilterMode, TagRelation};
use crate::paths::{canonical_file_in_root, canonicalize_within_root};
use crate::patterns::{parse_patterns, should_exclude_path};
use crate::portable::LibraryPaths;
use crate::services::tag_tree::expand_branch_ids;
use rusqlite::Connection;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

const MAX_RECURSIVE_SCAN_ENTRIES: usize = 20_000;

pub fn open_in_default_app(path: &Path) -> CoreResult<()> {
    use std::process::Command;
    let status = if cfg!(target_os = "macos") {
        Command::new("open").arg(path).status()?
    } else if cfg!(target_os = "windows") {
        Command::new("rundll32")
            .arg("url.dll,FileProtocolHandler")
            .arg(path)
            .status()?
    } else {
        Command::new("xdg-open").arg(path).status()?
    };
    if status.success() {
        Ok(())
    } else {
        Err(CoreError::OperationBlocked(
            "Could not open the selected item".into(),
        ))
    }
}

pub fn reveal_in_file_manager(path: &Path) -> CoreResult<()> {
    use std::process::Command;
    let status = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(path).status()?
    } else if cfg!(target_os = "windows") {
        Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .status()?
    } else {
        Command::new("xdg-open")
            .arg(if path.is_dir() {
                path
            } else {
                path.parent().unwrap_or(path)
            })
            .status()?
    };
    if status.success() {
        Ok(())
    } else {
        Err(CoreError::OperationBlocked(
            "File manager could not reveal the selected path".into(),
        ))
    }
}

/// Search the persisted file index below a directory without walking storage.
/// Portable index keys are resolved against the currently mounted files directory.
pub fn search_index(
    root: &Path,
    db_path: &Path,
    path: Option<&str>,
    search: Option<&str>,
    selected_tag_ids: &[i64],
    filter_mode: TagFilterMode,
) -> CoreResult<Vec<FileEntry>> {
    search_index_excluding(
        root,
        db_path,
        path,
        search,
        selected_tag_ids,
        &[],
        filter_mode,
    )
}

/// Search with optional exclusions. Excluding a tag also excludes its descendants.
pub fn search_index_excluding(
    root: &Path,
    db_path: &Path,
    path: Option<&str>,
    search: Option<&str>,
    selected_tag_ids: &[i64],
    excluded_tag_ids: &[i64],
    filter_mode: TagFilterMode,
) -> CoreResult<Vec<FileEntry>> {
    let scope = path.map(Path::new).unwrap_or(root);
    if !scope.starts_with(root)
        || scope
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(CoreError::OutsideRoot(scope.display().to_string()));
    }
    let needle = search.unwrap_or_default().trim().to_lowercase();
    let conn = open_library_connection(db_path)?;
    let paths = LibraryPaths::load(&conn, root)?;
    let prefix = paths.prefix(scope)?;
    let ids: Vec<i64> = selected_tag_ids
        .iter()
        .copied()
        .filter(|id| *id > 0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let tagged = if ids.is_empty() {
        None
    } else {
        Some(filter_tagged_paths(&conn, &ids, filter_mode)?)
    };
    let excluded_ids: Vec<_> = excluded_tag_ids
        .iter()
        .copied()
        .filter(|id| *id > 0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let excluded = if excluded_ids.is_empty() {
        HashSet::new()
    } else {
        filter_tagged_paths(&conn, &excluded_ids, TagFilterMode::Or)?
    };
    // Excluding tags alone should preserve the normal directory listing,
    // including folders and files that have not been indexed yet.
    if ids.is_empty() && !excluded_ids.is_empty() {
        let mut entries = browse_directory(root, db_path, path, search, &[], filter_mode)?;
        entries.retain(|entry| {
            matches!(entry.kind, FileKind::Directory)
                || paths
                    .encode(Path::new(&entry.path))
                    .is_ok_and(|key| !excluded.contains(&key))
        });
        return Ok(entries);
    }
    let mut entries = Vec::new();
    let select = "SELECT f.path, f.name, f.size, f.mtime FROM files f
         LEFT JOIN file_sync_state s ON s.file_id = f.id
         WHERE f.kind = 'file' AND s.missing_since IS NULL";
    let mut collect = |sql: &str, args: Vec<&str>| -> CoreResult<()> {
        let mut stmt = conn.prepare(sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            let name: String = row.get(1)?;
            if !path.starts_with(&prefix) || excluded.contains(&path) || !name.to_lowercase().contains(&needle) {
                continue;
            }
            entries.push(FileEntry {
                path: paths.decode(&path)?.to_string_lossy().into_owned(),
                name,
                kind: FileKind::File,
                size: row.get::<_, Option<i64>>(2)?.and_then(|v| u64::try_from(v).ok()),
                modified_unix_secs: row.get::<_, Option<i64>>(3)?.and_then(|v| u64::try_from(v).ok()),
            });
        }
        Ok(())
    };
    if let Some(tagged) = &tagged {
        // Look up matching files by the unique path index instead of scanning
        // the entire library for every tag change.
        let candidates: Vec<&str> = tagged.iter().filter(|p| p.starts_with(&prefix)).map(String::as_str).collect();
        for chunk in candidates.chunks(400) {
            let sql = format!("{select} AND f.path IN ({})", vec!["?"; chunk.len()].join(","));
            collect(&sql, chunk.to_vec())?;
        }
    } else if prefix.is_empty() {
        collect(select, Vec::new())?;
    } else {
        // prefix() ends in a path separator; its next ASCII character is
        // the exclusive upper bound for all paths below this directory.
        let mut upper = prefix.clone();
        let separator = upper.pop().unwrap();
        upper.push(char::from_u32(separator as u32 + 1).unwrap());
        collect(&format!("{select} AND f.path >= ?1 AND f.path < ?2"), vec![&prefix, &upper])?;
    }
    entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
    Ok(entries)
}

/// Browses `requested_path` (or `root` when `None`), optionally applying name search
/// and hierarchical tag filters.
pub fn browse_directory(
    root: &Path,
    db_path: &Path,
    path: Option<&str>,
    search: Option<&str>,
    selected_tag_ids: &[i64],
    filter_mode: TagFilterMode,
) -> CoreResult<Vec<FileEntry>> {
    let target_dir = match path {
        Some(raw) => canonicalize_within_root(root, raw)?,
        None => root.to_path_buf(),
    };
    if !target_dir.is_dir() {
        return Err(CoreError::InvalidPath(format!(
            "requested path is not a directory: {}",
            target_dir.display()
        )));
    }

    let filter = search
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    let selected_tag_ids: Vec<i64> = selected_tag_ids
        .iter()
        .copied()
        .filter(|id| *id > 0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let (excluded_dirs, excluded_files) = read_exclusion_patterns(db_path);
    let recursive = filter.is_some() || !selected_tag_ids.is_empty();

    let mut entries = if recursive {
        collect_entries_recursive(
            &target_dir,
            &filter,
            &excluded_dirs,
            &excluded_files,
            db_path,
            Some(MAX_RECURSIVE_SCAN_ENTRIES),
        )
    } else {
        collect_entries_flat(
            &target_dir,
            &filter,
            &excluded_dirs,
            &excluded_files,
            db_path,
        )?
    };

    if !selected_tag_ids.is_empty() {
        let conn = open_library_connection(db_path)?;
        let paths = LibraryPaths::load(&conn, root)?;
        let matched_paths = filter_tagged_paths(&conn, &selected_tag_ids, filter_mode)?;
        entries.retain(|entry| {
            matches!(entry.kind, FileKind::Directory)
                || paths
                    .encode(Path::new(&entry.path))
                    .is_ok_and(|key| matched_paths.contains(&key))
        });
    }

    entries.sort_by(|left, right| {
        rank_kind(left.kind)
            .cmp(&rank_kind(right.kind))
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });

    Ok(entries)
}

/// List files in a folder and all its descendants, including files not yet indexed.
pub fn browse_subfolders(
    root: &Path,
    db_path: &Path,
    path: Option<&str>,
    search: Option<&str>,
    selected_tag_ids: &[i64],
    excluded_tag_ids: &[i64],
    filter_mode: TagFilterMode,
) -> CoreResult<Vec<FileEntry>> {
    if !selected_tag_ids.is_empty() {
        // Tag filters operate on indexed files. Walking the filesystem first
        // can block on every directory of an external library.
        return search_index_excluding(root, db_path, path, search, selected_tag_ids, excluded_tag_ids, filter_mode);
    }
    let directory = match path {
        Some(raw) => canonicalize_within_root(root, raw)?,
        None => root.to_path_buf(),
    };
    if !directory.is_dir() {
        return Err(CoreError::InvalidPath(format!(
            "requested path is not a directory: {}", directory.display()
        )));
    }
    let filter = search.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());
    let (excluded_dirs, excluded_files) = read_exclusion_patterns(db_path);
    let mut entries = collect_entries_recursive(
        &directory, &filter, &excluded_dirs, &excluded_files, db_path, None,
    );
    if !selected_tag_ids.is_empty() || !excluded_tag_ids.is_empty() {
        let conn = open_library_connection(db_path)?;
        let paths = LibraryPaths::load(&conn, root)?;
        let included = if selected_tag_ids.is_empty() {
            None
        } else {
            Some(filter_tagged_paths(&conn, selected_tag_ids, filter_mode)?)
        };
        let excluded = if excluded_tag_ids.is_empty() {
            HashSet::new()
        } else {
            filter_tagged_paths(&conn, excluded_tag_ids, TagFilterMode::Or)?
        };
        entries.retain(|entry| {
            let Ok(key) = paths.encode(Path::new(&entry.path)) else { return false };
            included.as_ref().is_none_or(|set| set.contains(&key)) && !excluded.contains(&key)
        });
    }
    entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.path.clone()));
    Ok(entries)
}

/// Computes preview metadata for a file inside `root`.
pub fn get_file_preview(root: &Path, path: &str) -> CoreResult<FilePreview> {
    let requested = canonical_file_in_root(root, path)?;
    let metadata = fs::metadata(&requested)?;

    let extension = requested
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    let (preview_kind, mime_type) = if let Some(image_mime) = image_mime_by_extension(&extension) {
        (PreviewKind::Image, Some(image_mime.to_string()))
    } else if matches!(extension.as_str(), "mp4" | "mov" | "mkv" | "webm") {
        let mime = match extension.as_str() {
            "mov" => "video/quicktime",
            "mkv" => "video/x-matroska",
            "webm" => "video/webm",
            _ => "video/mp4",
        };
        (PreviewKind::Video, Some(mime.to_string()))
    } else {
        (PreviewKind::Unsupported, None)
    };

    let modified_unix_secs = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_secs());

    Ok(FilePreview {
        path: requested.to_string_lossy().to_string(),
        name: requested
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| "unknown".to_string()),
        size: Some(metadata.len()),
        modified_unix_secs,
        mime_type,
        preview_kind,
        thumbnail_path: None,
        image_width: None,
        image_height: None,
    })
}

fn collect_entries_flat(
    dir: &Path,
    filter: &Option<String>,
    excluded_dirs: &[String],
    excluded_files: &[String],
    db_path: &Path,
) -> CoreResult<Vec<FileEntry>> {
    let read = fs::read_dir(dir).map_err(|err| {
        let _ = append_permission_error(db_path, &dir.to_string_lossy(), &err.to_string());
        CoreError::Io(err)
    })?;

    let mut entries = Vec::new();
    for result in read {
        let item = match result {
            Ok(item) => item,
            Err(err) => {
                let _ = append_permission_error(db_path, &dir.to_string_lossy(), &err.to_string());
                continue;
            }
        };

        let file_name = item.file_name().to_string_lossy().to_string();
        if let Some(needle) = filter
            && !file_name.to_lowercase().contains(needle)
        {
            continue;
        }

        let item_path = item.path();
        if should_exclude_path(&item_path, excluded_dirs, excluded_files) {
            continue;
        }

        let file_type = match item.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                let _ = append_permission_error(
                    db_path,
                    &item_path.to_string_lossy(),
                    &err.to_string(),
                );
                continue;
            }
        };

        let kind = if file_type.is_symlink() {
            FileKind::Symlink
        } else if file_type.is_dir() {
            FileKind::Directory
        } else {
            FileKind::File
        };
        let metadata = item.metadata().ok();
        entries.push(build_entry(&item_path, kind, metadata.as_ref()));
    }
    Ok(entries)
}

fn collect_entries_recursive(
    dir: &Path,
    filter: &Option<String>,
    excluded_dirs: &[String],
    excluded_files: &[String],
    db_path: &Path,
    limit: Option<usize>,
) -> Vec<FileEntry> {
    let mut entries = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    let mut visited = 0usize;

    while let Some(current) = stack.pop() {
        if limit.is_some_and(|limit| visited >= limit) {
            break;
        }
        let Ok(read) = fs::read_dir(&current).map_err(|err| {
            let _ = append_permission_error(db_path, &current.to_string_lossy(), &err.to_string());
            err
        }) else {
            continue;
        };

        for result in read {
            if limit.is_some_and(|limit| visited >= limit) {
                break;
            }
            let Ok(item) = result else { continue };
            visited += 1;

            let item_path = item.path();
            if should_exclude_path(&item_path, excluded_dirs, excluded_files) {
                continue;
            }
            let Ok(file_type) = item.file_type() else {
                continue;
            };

            if file_type.is_dir() {
                stack.push(item_path);
                continue;
            }

            let file_name = item.file_name().to_string_lossy().to_string();
            if let Some(needle) = filter
                && !file_name.to_lowercase().contains(needle)
            {
                continue;
            }

            let kind = if file_type.is_symlink() {
                FileKind::Symlink
            } else {
                FileKind::File
            };
            let metadata = item.metadata().ok();
            entries.push(build_entry(&item_path, kind, metadata.as_ref()));
        }
    }

    entries
}

/// Resolves the set of file paths matching `selected_tag_ids` (expanding each selected
/// tag to include its descendants) using either `AND` across selected branches or `OR`.
fn filter_tagged_paths(
    conn: &Connection,
    selected_tag_ids: &[i64],
    filter_mode: TagFilterMode,
) -> CoreResult<HashSet<String>> {
    let mut rel_stmt = conn.prepare("SELECT parent_tag_id, child_tag_id FROM tag_relations")?;
    let relations: Vec<TagRelation> = rel_stmt
        .query_map([], |row| {
            Ok(TagRelation {
                parent_tag_id: row.get(0)?,
                child_tag_id: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut branch_sets: Vec<HashSet<i64>> = Vec::with_capacity(selected_tag_ids.len());
    let mut all_expanded = BTreeSet::new();
    for &tag_id in selected_tag_ids {
        let branch = expand_branch_ids(tag_id, &relations);
        for &id in &branch {
            all_expanded.insert(id);
        }
        branch_sets.push(branch.into_iter().collect());
    }

    if all_expanded.is_empty() {
        return Ok(HashSet::new());
    }

    let expanded_vec: Vec<i64> = all_expanded.into_iter().collect();
    let placeholders = vec!["?"; expanded_vec.len()].join(", ");
    let sql = format!(
        "SELECT f.path, ft.tag_id
         FROM file_tags ft
         JOIN files f ON f.id = ft.file_id
         WHERE ft.tag_id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(expanded_vec.iter()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;

    match filter_mode {
        TagFilterMode::Or => {
            let mut matched = HashSet::new();
            for row in rows {
                let (path, _) = row?;
                matched.insert(path);
            }
            Ok(matched)
        }
        TagFilterMode::And => {
            let mut file_tags: HashMap<String, HashSet<i64>> = HashMap::new();
            for row in rows {
                let (path, tag_id) = row?;
                file_tags.entry(path).or_default().insert(tag_id);
            }
            let matched = file_tags
                .into_iter()
                .filter(|(_, attached)| {
                    branch_sets
                        .iter()
                        .all(|branch| branch.iter().any(|id| attached.contains(id)))
                })
                .map(|(path, _)| path)
                .collect();
            Ok(matched)
        }
    }
}

fn build_entry(item_path: &Path, kind: FileKind, metadata: Option<&fs::Metadata>) -> FileEntry {
    let modified_unix_secs = metadata
        .and_then(|value| value.modified().ok())
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_secs());

    FileEntry {
        name: item_path
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| item_path.to_string_lossy().to_string()),
        path: item_path.to_string_lossy().to_string(),
        kind,
        size: metadata.map(|value| value.len()),
        modified_unix_secs,
    }
}

fn rank_kind(kind: FileKind) -> i32 {
    match kind {
        FileKind::Directory => 0,
        FileKind::Symlink => 1,
        FileKind::File => 2,
    }
}

fn read_exclusion_patterns(db_path: &Path) -> (Vec<String>, Vec<String>) {
    let Ok(conn) = open_library_connection(db_path) else {
        return (Vec::new(), Vec::new());
    };
    let dirs = read_setting(&conn, "exclusion_dir_patterns")
        .ok()
        .flatten()
        .map(|v| parse_patterns(&v))
        .unwrap_or_default();
    let files = read_setting(&conn, "exclusion_file_patterns")
        .ok()
        .flatten()
        .map(|v| parse_patterns(&v))
        .unwrap_or_default();
    (dirs, files)
}

fn image_mime_by_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "svg" => Some("image/svg+xml"),
        "avif" => Some("image/avif"),
        "heic" => Some("image/heic"),
        "heif" => Some("image/heif"),
        "ico" => Some("image/x-icon"),
        _ => None,
    }
}
