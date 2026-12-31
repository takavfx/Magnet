use crate::db::{open_library_connection, unix_now};
use crate::error::{CoreError, CoreResult};
use crate::portable::LibraryPaths;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScanStatus {
    Queued,
    Running,
    CancelRequested,
    Cancelled,
    Completed,
    Failed,
}

impl ScanStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::CancelRequested)
    }

    fn parse(value: &str) -> rusqlite::Result<Self> {
        match value {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "cancel_requested" => Ok(Self::CancelRequested),
            "cancelled" => Ok(Self::Cancelled),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanJob {
    pub id: i64,
    pub root_path: String,
    pub status: ScanStatus,
    pub files_seen: u64,
    pub error_message: Option<String>,
}

pub(crate) fn enqueue(db: &Path, root: &Path) -> CoreResult<i64> {
    let mut conn = open_library_connection(db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let paths = LibraryPaths::load(&tx, root)?;
    let root = if paths.portable {
        ".".to_string()
    } else {
        root.to_string_lossy().into_owned()
    };
    let now = unix_now();
    tx.execute(
        "INSERT OR IGNORE INTO scan_jobs (root_path, status, created_at, updated_at)
         VALUES (?1, 'queued', ?2, ?2)",
        params![root, now],
    )?;
    let id = tx.query_row(
        "SELECT id FROM scan_jobs WHERE root_path = ?1
         AND status IN ('queued', 'running', 'cancel_requested') ORDER BY id DESC LIMIT 1",
        [&root],
        |row| row.get(0),
    )?;
    tx.commit()?;
    Ok(id)
}

pub(crate) fn latest(db: &Path, root: &Path) -> CoreResult<Option<ScanJob>> {
    let conn = open_library_connection(db)?;
    let key = if LibraryPaths::load(&conn, root)?.portable {
        ".".to_string()
    } else {
        root.to_string_lossy().into_owned()
    };
    Ok(conn
        .query_row(
            "SELECT id, root_path, status, files_seen, error_message FROM scan_jobs
         WHERE root_path = ?1 ORDER BY id DESC LIMIT 1",
            [key],
            |row| {
                Ok(ScanJob {
                    id: row.get(0)?,
                    root_path: root.to_string_lossy().into_owned(),
                    status: ScanStatus::parse(&row.get::<_, String>(2)?)?,
                    files_seen: row.get::<_, i64>(3)?.max(0) as u64,
                    error_message: row.get(4)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn request_cancel(db: &Path, id: i64) -> CoreResult<()> {
    let conn = open_library_connection(db)?;
    let changed = conn.execute(
        "UPDATE scan_jobs SET status = CASE status WHEN 'queued' THEN 'cancelled'
         ELSE 'cancel_requested' END, updated_at = ?2
         WHERE id = ?1 AND status IN ('queued', 'running')",
        params![id, unix_now()],
    )?;
    if changed == 0 {
        return Err(CoreError::OperationBlocked("scan is not active".into()));
    }
    Ok(())
}
