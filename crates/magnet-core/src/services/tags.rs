use crate::db::{append_audit_log, open_library_connection, unix_now};
use crate::error::{CoreError, CoreResult};
use crate::models::tag::{
    DuplicateTagCandidate, DuplicateTagGroup, Tag, TagHistoryState, TagRelation,
};
use crate::paths::canonical_file_in_root;
use crate::portable::LibraryPaths;
use crate::services::suggestions::normalize_tag_value;
use crate::services::tag_tree::would_create_cycle;
use rusqlite::{
    Connection, OptionalExtension, Transaction, TransactionBehavior, params, params_from_iter,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const TAG_HISTORY_LIMIT: i64 = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TagOperation {
    LinkTag {
        file_id: i64,
        tag_id: i64,
        created_at: i64,
    },
    UnlinkTag {
        file_id: i64,
        tag_id: i64,
    },
    LinkMany {
        file_ids: Vec<i64>,
        tag_id: i64,
        created_at: i64,
    },
    UnlinkMany {
        file_ids: Vec<i64>,
        tag_id: i64,
    },
    UpdateTag {
        tag_id: i64,
        name: String,
        color: Option<String>,
        description: Option<String>,
    },
    SetTagParent {
        child_tag_id: i64,
        parent_tag_id: Option<i64>,
    },
    DeleteTagById {
        tag_id: i64,
    },
    RestoreDeletedTag {
        tag: DeletedTagSnapshot,
        file_links: Vec<FileTagSnapshot>,
        relations: Vec<TagRelationSnapshot>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeletedTagSnapshot {
    id: i64,
    name: String,
    color: Option<String>,
    description: Option<String>,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileTagSnapshot {
    file_id: i64,
    tag_id: i64,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TagRelationSnapshot {
    parent_tag_id: i64,
    child_tag_id: i64,
}

pub fn list_all_tags(db_path: &Path) -> CoreResult<Vec<Tag>> {
    let conn = open_library_connection(db_path)?;
    query_all_tags(&conn)
}

pub fn list_tags_for_file(root: &Path, db_path: &Path, path: &str) -> CoreResult<Vec<Tag>> {
    let canonical = canonical_file_in_root(root, path)?;
    let conn = open_library_connection(db_path)?;
    let Some(file_id) = file_id_by_path(&conn, root, &canonical)? else {
        return Ok(Vec::new());
    };
    query_tags_for_file_id(&conn, file_id)
}

pub fn list_tags_for_files(root: &Path, db_path: &Path, paths: &[String]) -> CoreResult<Vec<Tag>> {
    Ok(list_tag_coverage(root, db_path, paths)?
        .into_iter()
        .map(|(tag, _)| tag)
        .collect())
}

/// Tags present on the selection, paired with their count within that selection.
pub fn list_tag_coverage(
    root: &Path,
    db_path: &Path,
    paths: &[String],
) -> CoreResult<Vec<(Tag, usize)>> {
    let canonicals = canonical_files_in_root(root, paths);
    if canonicals.is_empty() {
        return Ok(Vec::new());
    }

    let conn = open_library_connection(db_path)?;
    let mut file_ids = Vec::new();
    for path in &canonicals {
        if let Some(id) = file_id_by_path(&conn, root, path)? {
            file_ids.push(id);
        }
    }
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }

    let placeholders = vec!["?"; file_ids.len()].join(", ");
    let sql = format!(
        "SELECT t.id, t.name, t.color, t.description,
                (SELECT COUNT(*) FROM file_tags ft2 WHERE ft2.tag_id = t.id) AS file_link_count,
                COUNT(DISTINCT ft.file_id)
         FROM tags t
         JOIN file_tags ft ON ft.tag_id = t.id
         WHERE ft.file_id IN ({placeholders})
         GROUP BY t.id
         ORDER BY lower(t.name) ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(file_ids.iter()), |row| {
        Ok((map_tag_row(row)?, row.get::<_, i64>(5)? as usize))
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub fn create_tag(
    db_path: &Path,
    name: &str,
    color: Option<String>,
    description: Option<String>,
) -> CoreResult<Tag> {
    create_tag_with_parent(db_path, name, color, description, None)
}

pub fn create_tag_with_parent(
    db_path: &Path,
    name: &str,
    color: Option<String>,
    description: Option<String>,
    parent_tag_id: Option<i64>,
) -> CoreResult<Tag> {
    let normalized = normalize_tag_value(name);
    if normalized.is_empty() {
        return Err(CoreError::InvalidInput(
            "tag name cannot be empty".to_string(),
        ));
    }

    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    if let Some(parent_id) = parent_tag_id {
        ensure_tag_exists(&tx, parent_id)?;
    }

    let existing: Option<i64> = tx
        .query_row(
            "SELECT id FROM tags WHERE lower(name) = lower(?1) LIMIT 1",
            [&normalized],
            |row| row.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Err(CoreError::AlreadyExists(format!("tag '{normalized}'")));
    }

    let now = unix_now();
    tx.execute(
        "INSERT INTO tags (name, color, description, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![normalized, color, description, now],
    )?;
    let tag_id = tx.last_insert_rowid();
    if let Some(parent_id) = parent_tag_id {
        tx.execute(
            "INSERT INTO tag_relations (parent_tag_id, child_tag_id) VALUES (?1, ?2)",
            params![parent_id, tag_id],
        )?;
    }
    tx.commit()?;

    query_tag_by_id(&conn, tag_id)
}

pub fn update_tag(
    db_path: &Path,
    tag_id: i64,
    name: &str,
    color: Option<String>,
    description: Option<String>,
) -> CoreResult<Tag> {
    let normalized = normalize_tag_value(name);
    if normalized.is_empty() {
        return Err(CoreError::InvalidInput(
            "tag name cannot be empty".to_string(),
        ));
    }

    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let current: (String, Option<String>, Option<String>) = tx
        .query_row(
            "SELECT name, color, description FROM tags WHERE id = ?1 LIMIT 1",
            [tag_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| CoreError::NotFound(format!("tag id {tag_id}")))?;

    let conflict: Option<i64> = tx
        .query_row(
            "SELECT id FROM tags WHERE lower(name) = lower(?1) AND id != ?2 LIMIT 1",
            params![&normalized, tag_id],
            |row| row.get(0),
        )
        .optional()?;
    if conflict.is_some() {
        return Err(CoreError::AlreadyExists(format!("tag '{normalized}'")));
    }

    tx.execute(
        "UPDATE tags SET name = ?1, color = ?2, description = ?3 WHERE id = ?4",
        params![normalized, color, description, tag_id],
    )?;

    let action = TagOperation::UpdateTag {
        tag_id,
        name: normalized,
        color,
        description,
    };
    let inverse = TagOperation::UpdateTag {
        tag_id,
        name: current.0,
        color: current.1,
        description: current.2,
    };
    record_tag_history(&tx, &action, &inverse)?;
    tx.commit()?;

    query_tag_by_id(&conn, tag_id)
}

pub fn delete_tag(db_path: &Path, tag_id: i64) -> CoreResult<()> {
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;

    let snapshot: DeletedTagSnapshot = tx
        .query_row(
            "SELECT id, name, color, description, created_at FROM tags WHERE id = ?1 LIMIT 1",
            [tag_id],
            |row| {
                Ok(DeletedTagSnapshot {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    description: row.get(3)?,
                    created_at: row.get(4)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| CoreError::NotFound(format!("tag id {tag_id}")))?;

    let file_links = {
        let mut stmt =
            tx.prepare("SELECT file_id, tag_id, created_at FROM file_tags WHERE tag_id = ?1")?;
        let rows = stmt.query_map([tag_id], |row| {
            Ok(FileTagSnapshot {
                file_id: row.get(0)?,
                tag_id: row.get(1)?,
                created_at: row.get(2)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    let relations = {
        let mut stmt = tx.prepare(
            "SELECT parent_tag_id, child_tag_id FROM tag_relations
             WHERE parent_tag_id = ?1 OR child_tag_id = ?1",
        )?;
        let rows = stmt.query_map([tag_id], |row| {
            Ok(TagRelationSnapshot {
                parent_tag_id: row.get(0)?,
                child_tag_id: row.get(1)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };

    tx.execute("DELETE FROM tags WHERE id = ?1", [tag_id])?;

    let action = TagOperation::DeleteTagById { tag_id };
    let inverse = TagOperation::RestoreDeletedTag {
        tag: snapshot,
        file_links,
        relations,
    };
    record_tag_history(&tx, &action, &inverse)?;
    tx.commit()?;
    Ok(())
}

pub fn list_tag_relations(db_path: &Path) -> CoreResult<Vec<TagRelation>> {
    let conn = open_library_connection(db_path)?;
    query_tag_relations(&conn)
}

pub fn set_tag_parent(
    db_path: &Path,
    child_tag_id: i64,
    parent_tag_id: Option<i64>,
) -> CoreResult<Vec<TagRelation>> {
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;

    ensure_tag_exists(&tx, child_tag_id)?;
    if let Some(parent_id) = parent_tag_id {
        ensure_tag_exists(&tx, parent_id)?;
        let existing_relations = query_tag_relations(&tx)?;
        let filtered: Vec<TagRelation> = existing_relations
            .into_iter()
            .filter(|rel| rel.child_tag_id != child_tag_id)
            .collect();
        if would_create_cycle(parent_id, child_tag_id, &filtered) {
            return Err(CoreError::CycleDetected);
        }
    }

    let previous_parent: Option<i64> = tx
        .query_row(
            "SELECT parent_tag_id FROM tag_relations WHERE child_tag_id = ?1 LIMIT 1",
            [child_tag_id],
            |row| row.get(0),
        )
        .optional()?;

    tx.execute(
        "DELETE FROM tag_relations WHERE child_tag_id = ?1",
        [child_tag_id],
    )?;
    if let Some(parent_id) = parent_tag_id {
        tx.execute(
            "INSERT INTO tag_relations (parent_tag_id, child_tag_id) VALUES (?1, ?2)",
            params![parent_id, child_tag_id],
        )?;
    }

    let action = TagOperation::SetTagParent {
        child_tag_id,
        parent_tag_id,
    };
    let inverse = TagOperation::SetTagParent {
        child_tag_id,
        parent_tag_id: previous_parent,
    };
    record_tag_history(&tx, &action, &inverse)?;
    tx.commit()?;

    query_tag_relations(&conn)
}

pub fn add_tag_to_file(
    root: &Path,
    db_path: &Path,
    path: &str,
    tag_name: &str,
    color: Option<String>,
    description: Option<String>,
) -> CoreResult<Vec<Tag>> {
    let normalized = normalize_tag_value(tag_name);
    if normalized.is_empty() {
        return Err(CoreError::InvalidInput(
            "tag name cannot be empty".to_string(),
        ));
    }

    let canonical = canonical_file_in_root(root, path)?;
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;

    let file_id = upsert_file(&tx, root, &canonical)?;
    let tag_id = ensure_tag_by_name(&tx, &normalized, color, description)?;
    let now = unix_now();
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
        params![file_id, tag_id, now],
    )?;

    if inserted > 0 {
        record_tag_history(
            &tx,
            &TagOperation::LinkTag {
                file_id,
                tag_id,
                created_at: now,
            },
            &TagOperation::UnlinkTag { file_id, tag_id },
        )?;
    }
    tx.commit()?;

    query_tags_for_file_id(&conn, file_id)
}

pub fn remove_tag_from_file(
    root: &Path,
    db_path: &Path,
    path: &str,
    tag_id: i64,
) -> CoreResult<Vec<Tag>> {
    let canonical = canonical_file_in_root(root, path)?;
    let mut conn = open_library_connection(db_path)?;
    let Some(file_id) = file_id_by_path(&conn, root, &canonical)? else {
        return Ok(Vec::new());
    };

    let tx = conn.transaction()?;
    let existing_created: Option<i64> = tx
        .query_row(
            "SELECT created_at FROM file_tags WHERE file_id = ?1 AND tag_id = ?2 LIMIT 1",
            params![file_id, tag_id],
            |row| row.get(0),
        )
        .optional()?;

    if let Some(created_at) = existing_created {
        tx.execute(
            "DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2",
            params![file_id, tag_id],
        )?;
        record_tag_history(
            &tx,
            &TagOperation::UnlinkTag { file_id, tag_id },
            &TagOperation::LinkTag {
                file_id,
                tag_id,
                created_at,
            },
        )?;
    }
    tx.commit()?;

    query_tags_for_file_id(&conn, file_id)
}

pub fn add_tag_to_files(
    root: &Path,
    db_path: &Path,
    paths: &[String],
    tag_name: &str,
    color: Option<String>,
    description: Option<String>,
) -> CoreResult<usize> {
    add_tags_to_files(
        root,
        db_path,
        paths,
        &[(tag_name.to_owned(), color, description)],
    )
}

/// Link several tags to the same files in one transaction.
pub fn add_tags_to_files(
    root: &Path,
    db_path: &Path,
    paths: &[String],
    tags: &[(String, Option<String>, Option<String>)],
) -> CoreResult<usize> {
    let mut normalized = Vec::new();
    for (name, color, description) in tags {
        let name = normalize_tag_value(name);
        if name.is_empty() {
            return Err(CoreError::InvalidInput("tag name cannot be empty".into()));
        }
        if !normalized
            .iter()
            .any(|(n, _, _): &(String, Option<String>, Option<String>)| n == &name)
        {
            normalized.push((name, color.clone(), description.clone()));
        }
    }

    let canonicals = canonical_files_in_root(root, paths);
    if canonicals.is_empty() {
        return Ok(0);
    }

    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;
    let now = unix_now();
    let mut count = 0;
    for (name, color, description) in normalized {
        let tag_id = ensure_tag_by_name(&tx, &name, color, description)?;
        let mut linked_file_ids = Vec::new();
        for path in &canonicals {
            let file_id = upsert_file(&tx, root, path)?;
            let inserted = tx.execute(
                "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
                params![file_id, tag_id, now],
            )?;
            if inserted > 0 {
                linked_file_ids.push(file_id);
            }
        }
        count += linked_file_ids.len();
        if !linked_file_ids.is_empty() {
            record_tag_history(
                &tx,
                &TagOperation::LinkMany {
                    file_ids: linked_file_ids.clone(),
                    tag_id,
                    created_at: now,
                },
                &TagOperation::UnlinkMany {
                    file_ids: linked_file_ids,
                    tag_id,
                },
            )?;
        }
    }
    tx.commit()?;

    Ok(count)
}

pub fn remove_tag_from_files(
    root: &Path,
    db_path: &Path,
    paths: &[String],
    tag_id: i64,
) -> CoreResult<usize> {
    let canonicals = canonical_files_in_root(root, paths);
    if canonicals.is_empty() {
        return Ok(0);
    }

    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;
    let now = unix_now();
    let mut unlinked_file_ids = Vec::new();

    for path in &canonicals {
        let Some(file_id) = file_id_by_path(&tx, root, path)? else {
            continue;
        };
        let deleted = tx.execute(
            "DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2",
            params![file_id, tag_id],
        )?;
        if deleted > 0 {
            unlinked_file_ids.push(file_id);
        }
    }

    if !unlinked_file_ids.is_empty() {
        record_tag_history(
            &tx,
            &TagOperation::UnlinkMany {
                file_ids: unlinked_file_ids.clone(),
                tag_id,
            },
            &TagOperation::LinkMany {
                file_ids: unlinked_file_ids.clone(),
                tag_id,
                created_at: now,
            },
        )?;
    }
    tx.commit()?;

    Ok(unlinked_file_ids.len())
}

pub fn preview_duplicate_tags(db_path: &Path) -> CoreResult<Vec<DuplicateTagGroup>> {
    let tags = list_all_tags(db_path)?;
    let mut groups: BTreeMap<String, Vec<DuplicateTagCandidate>> = BTreeMap::new();
    for tag in tags {
        groups
            .entry(tag.name.trim().to_lowercase())
            .or_default()
            .push(DuplicateTagCandidate {
                id: tag.id,
                name: tag.name,
                file_link_count: tag.file_link_count,
            });
    }

    let duplicates = groups
        .into_iter()
        .filter(|(_, items)| items.len() > 1)
        .map(|(normalized_name, mut candidates)| {
            candidates.sort_by(|a, b| {
                b.file_link_count
                    .cmp(&a.file_link_count)
                    .then_with(|| a.id.cmp(&b.id))
            });
            DuplicateTagGroup {
                normalized_name,
                candidates,
            }
        })
        .collect();
    Ok(duplicates)
}

pub fn normalize_duplicate_tags(db_path: &Path) -> CoreResult<usize> {
    let groups = preview_duplicate_tags(db_path)?;
    if groups.is_empty() {
        return Ok(0);
    }

    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;
    let mut merged_count = 0usize;

    for group in &groups {
        let Some(canonical) = group.candidates.first() else {
            continue;
        };
        for dup in group.candidates.iter().skip(1) {
            tx.execute(
                "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at)
                 SELECT file_id, ?1, created_at FROM file_tags WHERE tag_id = ?2",
                params![canonical.id, dup.id],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO tag_relations (parent_tag_id, child_tag_id)
                 SELECT parent_tag_id, ?1 FROM tag_relations
                 WHERE child_tag_id = ?2 AND parent_tag_id != ?1",
                params![canonical.id, dup.id],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO tag_relations (parent_tag_id, child_tag_id)
                 SELECT ?1, child_tag_id FROM tag_relations
                 WHERE parent_tag_id = ?2 AND child_tag_id != ?1",
                params![canonical.id, dup.id],
            )?;
            tx.execute("DELETE FROM tags WHERE id = ?1", [dup.id])?;
            merged_count += 1;
        }
    }

    tx.commit()?;
    append_audit_log(
        db_path,
        "tags.normalize_duplicates",
        &serde_json::json!({ "mergedCount": merged_count }).to_string(),
    )?;
    Ok(merged_count)
}

pub fn get_tag_history_state(db_path: &Path) -> CoreResult<TagHistoryState> {
    let conn = open_library_connection(db_path)?;
    read_tag_history_state(&conn)
}

pub fn undo_last_tag_operation(db_path: &Path) -> CoreResult<TagHistoryState> {
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;

    let row: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, inverse_json FROM tag_operation_history
             WHERE state = 'applied' ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    if let Some((history_id, inverse_json)) = row {
        let inverse: TagOperation = serde_json::from_str(&inverse_json)?;
        apply_tag_operation(&tx, &inverse)?;
        tx.execute(
            "UPDATE tag_operation_history SET state = 'undone' WHERE id = ?1",
            [history_id],
        )?;
    }

    let state = read_tag_history_state(&tx)?;
    tx.commit()?;
    Ok(state)
}

pub fn redo_last_tag_operation(db_path: &Path) -> CoreResult<TagHistoryState> {
    let mut conn = open_library_connection(db_path)?;
    let tx = conn.transaction()?;

    let row: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, action_json FROM tag_operation_history
             WHERE state = 'undone' ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;

    if let Some((history_id, action_json)) = row {
        let action: TagOperation = serde_json::from_str(&action_json)?;
        apply_tag_operation(&tx, &action)?;
        tx.execute(
            "UPDATE tag_operation_history SET state = 'applied' WHERE id = ?1",
            [history_id],
        )?;
    }

    let state = read_tag_history_state(&tx)?;
    tx.commit()?;
    Ok(state)
}

fn apply_tag_operation(tx: &Transaction<'_>, op: &TagOperation) -> CoreResult<()> {
    match op {
        TagOperation::LinkTag {
            file_id,
            tag_id,
            created_at,
        } => {
            tx.execute(
                "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
                params![file_id, tag_id, created_at],
            )?;
        }
        TagOperation::UnlinkTag { file_id, tag_id } => {
            tx.execute(
                "DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2",
                params![file_id, tag_id],
            )?;
        }
        TagOperation::LinkMany {
            file_ids,
            tag_id,
            created_at,
        } => {
            for file_id in file_ids {
                tx.execute(
                    "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at) VALUES (?1, ?2, ?3)",
                    params![file_id, tag_id, created_at],
                )?;
            }
        }
        TagOperation::UnlinkMany { file_ids, tag_id } => {
            for file_id in file_ids {
                tx.execute(
                    "DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2",
                    params![file_id, tag_id],
                )?;
            }
        }
        TagOperation::UpdateTag {
            tag_id,
            name,
            color,
            description,
        } => {
            tx.execute(
                "UPDATE tags SET name = ?1, color = ?2, description = ?3 WHERE id = ?4",
                params![name, color, description, tag_id],
            )?;
        }
        TagOperation::SetTagParent {
            child_tag_id,
            parent_tag_id,
        } => {
            tx.execute(
                "DELETE FROM tag_relations WHERE child_tag_id = ?1",
                [child_tag_id],
            )?;
            if let Some(parent_id) = parent_tag_id {
                tx.execute(
                    "INSERT OR IGNORE INTO tag_relations (parent_tag_id, child_tag_id) VALUES (?1, ?2)",
                    params![parent_id, child_tag_id],
                )?;
            }
        }
        TagOperation::DeleteTagById { tag_id } => {
            tx.execute("DELETE FROM tags WHERE id = ?1", [tag_id])?;
        }
        TagOperation::RestoreDeletedTag {
            tag,
            file_links,
            relations,
        } => {
            tx.execute(
                "INSERT OR IGNORE INTO tags (id, name, color, description, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![tag.id, tag.name, tag.color, tag.description, tag.created_at],
            )?;
            for link in file_links {
                tx.execute(
                    "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![link.file_id, link.tag_id, link.created_at],
                )?;
            }
            for rel in relations {
                tx.execute(
                    "INSERT OR IGNORE INTO tag_relations (parent_tag_id, child_tag_id)
                     VALUES (?1, ?2)",
                    params![rel.parent_tag_id, rel.child_tag_id],
                )?;
            }
        }
    }
    Ok(())
}

fn record_tag_history(
    tx: &Transaction<'_>,
    action: &TagOperation,
    inverse: &TagOperation,
) -> CoreResult<()> {
    tx.execute(
        "DELETE FROM tag_operation_history WHERE state = 'undone'",
        [],
    )?;
    let action_json = serde_json::to_string(action)?;
    let inverse_json = serde_json::to_string(inverse)?;
    tx.execute(
        "INSERT INTO tag_operation_history (action_json, inverse_json, state, created_at)
         VALUES (?1, ?2, 'applied', ?3)",
        params![action_json, inverse_json, unix_now()],
    )?;
    tx.execute(
        "DELETE FROM tag_operation_history
         WHERE id NOT IN (SELECT id FROM tag_operation_history ORDER BY id DESC LIMIT ?1)",
        [TAG_HISTORY_LIMIT],
    )?;
    Ok(())
}

fn read_tag_history_state(conn: &Connection) -> CoreResult<TagHistoryState> {
    let can_undo: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tag_operation_history WHERE state = 'applied')",
        [],
        |row| row.get(0),
    )?;
    let can_redo: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tag_operation_history WHERE state = 'undone')",
        [],
        |row| row.get(0),
    )?;
    Ok(TagHistoryState {
        can_undo: can_undo == 1,
        can_redo: can_redo == 1,
    })
}

fn upsert_file(tx: &Transaction<'_>, root: &Path, canonical_path: &Path) -> CoreResult<i64> {
    let metadata = fs::metadata(canonical_path)?;
    let name = canonical_path
        .file_name()
        .map(|v| v.to_string_lossy().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let ext = canonical_path
        .extension()
        .map(|v| v.to_string_lossy().to_string());
    let mtime = metadata
        .modified()
        .ok()
        .and_then(|v| v.duration_since(UNIX_EPOCH).ok())
        .map(|v| v.as_secs() as i64);
    let path_str = LibraryPaths::load(tx, root)?.encode(canonical_path)?;

    tx.execute(
        "INSERT INTO files (path, name, ext, kind, size, mtime)
         VALUES (?1, ?2, ?3, 'file', ?4, ?5)
         ON CONFLICT(path) DO UPDATE SET
           name = excluded.name,
           ext = excluded.ext,
           kind = excluded.kind,
           size = excluded.size,
           mtime = excluded.mtime",
        params![path_str, name, ext, metadata.len() as i64, mtime],
    )?;

    let file_id: i64 = tx.query_row(
        "SELECT id FROM files WHERE path = ?1 LIMIT 1",
        [path_str],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO file_sync_state (file_id, last_seen_at, missing_since, metadata_sync_status)
         VALUES (?1, ?2, NULL, 'synced')
         ON CONFLICT(file_id) DO UPDATE SET
           last_seen_at = excluded.last_seen_at,
           missing_since = NULL",
        params![file_id, unix_now()],
    )?;
    Ok(file_id)
}

fn ensure_tag_by_name(
    tx: &Transaction<'_>,
    name: &str,
    color: Option<String>,
    description: Option<String>,
) -> CoreResult<i64> {
    if let Some(existing) = tx
        .query_row(
            "SELECT id FROM tags WHERE lower(name) = lower(?1) LIMIT 1",
            [name],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    {
        return Ok(existing);
    }

    tx.execute(
        "INSERT INTO tags (name, color, description, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![name, color, description, unix_now()],
    )?;
    Ok(tx.last_insert_rowid())
}

fn ensure_tag_exists(conn: &Connection, tag_id: i64) -> CoreResult<()> {
    let exists: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tags WHERE id = ?1)",
        [tag_id],
        |row| row.get(0),
    )?;
    if exists == 0 {
        return Err(CoreError::NotFound(format!("tag id {tag_id}")));
    }
    Ok(())
}

fn file_id_by_path(conn: &Connection, root: &Path, path: &Path) -> CoreResult<Option<i64>> {
    let key = LibraryPaths::load(conn, root)?.encode(path)?;
    Ok(conn
        .query_row(
            "SELECT id FROM files WHERE path = ?1 LIMIT 1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

/// Relink a missing indexed file to a user-selected file, keeping its tags.
pub fn relink_missing_file(root: &Path, db: &Path, id: i64, target: &str) -> CoreResult<()> {
    relink_missing_files(root, db, &[(id, target.to_string())])
}

/// Relink a reviewed set of missing files in one transaction.
pub fn relink_missing_files(root: &Path, db: &Path, pairs: &[(i64, String)]) -> CoreResult<()> {
    let mut ids = HashSet::new();
    let mut targets = HashSet::new();
    let mut resolved = Vec::new();
    for (id, target) in pairs {
        let target = canonical_file_in_root(root, target)?;
        if !ids.insert(*id) || !targets.insert(target.clone()) {
            return Err(CoreError::InvalidInput(
                "Duplicate relink source or target".into(),
            ));
        }
        resolved.push((*id, target));
    }
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let paths = LibraryPaths::load(&tx, root)?;
    for (id, target) in resolved {
        relink_in_transaction(&tx, &paths, root, id, &target)?;
    }
    tx.commit()?;
    Ok(())
}

fn relink_in_transaction(
    tx: &rusqlite::Transaction<'_>,
    paths: &LibraryPaths,
    root: &Path,
    id: i64,
    target: &Path,
) -> CoreResult<()> {
    let old_key: String = tx
        .query_row(
            "SELECT f.path FROM files f JOIN file_sync_state s ON s.file_id = f.id
         WHERE f.id = ?1 AND s.missing_since IS NOT NULL",
            [id],
            |r| r.get(0),
        )
        .map_err(|_| CoreError::NotFound("missing file".into()))?;
    if paths.decode(&old_key)?.exists() {
        return Err(CoreError::OperationBlocked(
            "The original file is available again; rescan first".into(),
        ));
    }
    let target_id = upsert_file(tx, root, target)?;
    if target_id == id {
        return Err(CoreError::InvalidInput("Select a different file".into()));
    }
    tx.execute(
        "INSERT OR IGNORE INTO file_tags (file_id, tag_id, created_at)
        SELECT ?1, tag_id, created_at FROM file_tags WHERE file_id = ?2",
        params![target_id, id],
    )?;
    // History stores file IDs, so keep undo and redo valid after the merge.
    let history: Vec<(i64, String, String)> = {
        let mut stmt =
            tx.prepare("SELECT id, action_json, inverse_json FROM tag_operation_history")?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?
    };
    for (history_id, action, inverse) in history {
        let rewrite = |json: &str| -> CoreResult<String> {
            let mut value: serde_json::Value = serde_json::from_str(json)?;
            remap_file_id(&mut value, id, target_id);
            Ok(serde_json::to_string(&value)?)
        };
        tx.execute(
            "UPDATE tag_operation_history SET action_json = ?2, inverse_json = ?3 WHERE id = ?1",
            params![history_id, rewrite(&action)?, rewrite(&inverse)?],
        )?;
    }
    tx.execute(
        "DELETE FROM reanalysis_queue WHERE path = ?1 AND event_kind IN ('image_thumbnail', 'video_thumbnail')",
        [&old_key],
    )?;
    tx.execute("DELETE FROM files WHERE id = ?1", [id])?;
    Ok(())
}

fn remap_file_id(value: &mut serde_json::Value, old: i64, new: i64) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                if key == "file_id" && value.as_i64() == Some(old) {
                    *value = new.into();
                } else if key == "file_ids" {
                    if let Some(ids) = value.as_array_mut() {
                        for id in ids {
                            if id.as_i64() == Some(old) {
                                *id = new.into();
                            }
                        }
                    }
                } else {
                    remap_file_id(value, old, new);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                remap_file_id(value, old, new);
            }
        }
        _ => {}
    }
}

fn canonical_files_in_root(root: &Path, paths: &[String]) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in paths {
        if let Ok(canonical) = canonical_file_in_root(root, raw)
            && seen.insert(canonical.clone())
        {
            out.push(canonical);
        }
    }
    out
}

fn query_all_tags(conn: &Connection) -> CoreResult<Vec<Tag>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name, t.color, t.description,
                (SELECT COUNT(*) FROM file_tags ft WHERE ft.tag_id = t.id) AS file_link_count
         FROM tags t
         ORDER BY lower(t.name) ASC",
    )?;
    let rows = stmt.query_map([], map_tag_row)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn query_tag_by_id(conn: &Connection, tag_id: i64) -> CoreResult<Tag> {
    conn.query_row(
        "SELECT t.id, t.name, t.color, t.description,
                (SELECT COUNT(*) FROM file_tags ft WHERE ft.tag_id = t.id) AS file_link_count
         FROM tags t
         WHERE t.id = ?1
         LIMIT 1",
        [tag_id],
        map_tag_row,
    )
    .map_err(|_| CoreError::NotFound(format!("tag id {tag_id}")))
}

fn query_tags_for_file_id(conn: &Connection, file_id: i64) -> CoreResult<Vec<Tag>> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.name, t.color, t.description,
                (SELECT COUNT(*) FROM file_tags ft2 WHERE ft2.tag_id = t.id) AS file_link_count
         FROM tags t
         JOIN file_tags ft ON ft.tag_id = t.id
         WHERE ft.file_id = ?1
         ORDER BY lower(t.name) ASC",
    )?;
    let rows = stmt.query_map([file_id], map_tag_row)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn query_tag_relations(conn: &Connection) -> CoreResult<Vec<TagRelation>> {
    let mut stmt = conn.prepare(
        "SELECT parent_tag_id, child_tag_id
         FROM tag_relations
         ORDER BY parent_tag_id ASC, child_tag_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(TagRelation {
            parent_tag_id: row.get(0)?,
            child_tag_id: row.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn map_tag_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Tag> {
    Ok(Tag {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        description: row.get(3)?,
        file_link_count: row.get(4)?,
    })
}
