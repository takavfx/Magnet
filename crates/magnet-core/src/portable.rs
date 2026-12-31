//! Portable libraries keep their index beside a Finder-visible `files` directory.
use crate::error::{CoreError, CoreResult};
use rusqlite::{Connection, OptionalExtension, params};
use std::fs::{self, File, OpenOptions};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub const DATABASE: &str = "library.sqlite3";
pub const FILES: &str = "files";

/// Derive a single folder name without allowing a library name to escape its parent.
pub fn library_directory(parent: &Path, name: &str) -> CoreResult<PathBuf> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return Err(CoreError::InvalidInput(
            "Enter a valid folder name without path separators or special characters.".into(),
        ));
    }
    Ok(parent.join(name))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableLibrary {
    pub uuid: String,
    pub name: String,
    pub directory: PathBuf,
}

/// Translates between filesystem paths and index keys. Legacy libraries retain
/// absolute keys; portable libraries use slash-separated paths relative to files/.
#[derive(Debug, Clone)]
pub(crate) struct LibraryPaths {
    root: PathBuf,
    pub portable: bool,
}

impl LibraryPaths {
    pub fn load(conn: &Connection, root: &Path) -> CoreResult<Self> {
        Ok(Self {
            root: root.to_path_buf(),
            portable: identity(conn)?.is_some(),
        })
    }

    pub fn encode(&self, path: &Path) -> CoreResult<String> {
        if !self.portable {
            return Ok(path.to_string_lossy().into_owned());
        }
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| CoreError::OutsideRoot(path.display().to_string()))?;
        let mut parts = Vec::new();
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(CoreError::InvalidPath("invalid portable path".into()));
            };
            parts.push(
                name.to_str()
                    .ok_or_else(|| CoreError::InvalidPath("path is not UTF-8".into()))?,
            );
        }
        Ok(parts.join("/"))
    }

    pub fn decode(&self, key: &str) -> CoreResult<PathBuf> {
        if !self.portable {
            return Ok(PathBuf::from(key));
        }
        let path = Path::new(key);
        if key.is_empty()
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(CoreError::InvalidPath("invalid portable index key".into()));
        }
        Ok(self.root.join(path))
    }

    pub fn prefix(&self, path: &Path) -> CoreResult<String> {
        let mut key = self.encode(path)?;
        let separator = if self.portable {
            '/'
        } else {
            std::path::MAIN_SEPARATOR
        };
        if !key.is_empty() && !key.ends_with(separator) {
            key.push(separator);
        }
        Ok(key)
    }
}

pub(crate) fn identity(conn: &Connection) -> CoreResult<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT uuid, name FROM portable_library WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub(crate) fn files_directory(db: &Path) -> CoreResult<PathBuf> {
    Ok(db
        .parent()
        .ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?
        .join(FILES))
}

/// Hold this lease for every connection and worker using a portable library.
pub(crate) fn lock_directory(directory: &Path) -> CoreResult<Arc<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("library.lock"))?;
    file.try_lock().map_err(|_| {
        CoreError::OperationBlocked(
            "This portable library is already open in another Magnet process".into(),
        )
    })?;
    Ok(Arc::new(file))
}

pub(crate) fn inspect(directory: &Path) -> CoreResult<PortableLibrary> {
    let directory = fs::canonicalize(directory)?;
    let db = directory.join(DATABASE);
    if !db.is_file() || !directory.join(FILES).is_dir() {
        return Err(CoreError::InvalidPath(
            "Expected library.sqlite3 and files/ in the library folder".into(),
        ));
    }
    if fs::canonicalize(directory.join(FILES))? != directory.join(FILES) {
        return Err(CoreError::InvalidPath(
            "The portable files directory cannot be a symlink".into(),
        ));
    }
    let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (uuid, name) = identity(&conn)?
        .ok_or_else(|| CoreError::InvalidInput("Not a portable Magnet library".into()))?;
    uuid::Uuid::parse_str(&uuid)
        .map_err(|_| CoreError::InvalidInput("Invalid library UUID".into()))?;
    Ok(PortableLibrary {
        uuid,
        name,
        directory,
    })
}

pub(crate) fn create(name: &str, directory: &Path) -> CoreResult<(PortableLibrary, Arc<File>)> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::InvalidInput(
            "Library name cannot be empty".into(),
        ));
    }
    let directory = fs::canonicalize(directory)?;
    if !directory.is_dir() {
        return Err(CoreError::InvalidPath(
            "Expected a library directory".into(),
        ));
    }
    let lease = lock_directory(&directory)?;
    let db = directory.join(DATABASE);
    // Never overwrite an existing database, even if it is not a Magnet database.
    let created = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&db)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                CoreError::AlreadyExists(db.display().to_string())
            } else {
                CoreError::Io(e)
            }
        })?;
    drop(created);
    let result = (|| {
        fs::create_dir_all(directory.join(FILES))?;
        if fs::canonicalize(directory.join(FILES))? != directory.join(FILES) {
            return Err(CoreError::InvalidPath(
                "The portable files directory cannot be a symlink".into(),
            ));
        }
        crate::db::init_library_database(&db)?;
        let conn = crate::db::open_library_connection(&db)?;
        // Portable packages must not depend on a WAL sidecar when moved.
        let mode: String = conn.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("delete") {
            return Err(CoreError::OperationBlocked(
                "Could not enable the portable library journal mode".into(),
            ));
        }
        let uuid = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO portable_library (singleton, uuid, name) VALUES (1, ?1, ?2)",
            [&uuid, name],
        )?;
        Ok(PortableLibrary {
            uuid,
            name: name.into(),
            directory: directory.clone(),
        })
    })();
    match result {
        Ok(library) => Ok((library, lease)),
        Err(error) => {
            // Only remove the database created by this operation.
            for suffix in ["", "-wal", "-shm"] {
                let mut path = db.as_os_str().to_os_string();
                path.push(suffix);
                let _ = fs::remove_file(PathBuf::from(path));
            }
            Err(error)
        }
    }
}

pub(crate) fn registered_uuid(registry: &Path, db: &Path) -> CoreResult<Option<String>> {
    let conn = crate::db::open_registry_connection(registry)?;
    Ok(conn
        .query_row(
            "SELECT library_uuid FROM libraries WHERE db_path = ?1",
            [db.to_string_lossy().as_ref()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// A disconnected portable drive must never be recreated as an empty database.
pub(crate) fn available_active(
    registry: &Path,
    active: PathBuf,
    fallback: &Path,
) -> CoreResult<PathBuf> {
    if registered_uuid(registry, &active)?.is_none()
        || (active.is_file() && files_directory(&active)?.is_dir())
    {
        return Ok(active);
    }
    let mut conn = crate::db::open_registry_connection(registry)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT OR IGNORE INTO libraries (name, db_path, is_active, created_at)
        VALUES ('Default', ?1, 0, ?2)",
        params![fallback.to_string_lossy(), crate::db::unix_now()],
    )?;
    tx.execute(
        "UPDATE libraries SET is_active = CASE WHEN db_path = ?1 THEN 1 ELSE 0 END",
        [fallback.to_string_lossy().as_ref()],
    )?;
    tx.commit()?;
    Ok(fallback.to_path_buf())
}

/// Register a package on this machine. A moved package keeps its identity.
pub(crate) fn register(
    registry: &Path,
    library: &PortableLibrary,
    bootstrap: Option<&Path>,
) -> CoreResult<i64> {
    let db = library.directory.join(DATABASE);
    let root = library.directory.join(FILES);
    let mut conn = crate::db::open_registry_connection(registry)?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let existing: Option<(i64, String)> = tx
        .query_row(
            "SELECT id, db_path FROM libraries WHERE library_uuid = ?1",
            [&library.uuid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let id = if let Some((id, old)) = existing {
        if Path::new(&old) != db && Path::new(&old).exists() {
            return Err(CoreError::AlreadyExists(
                "A different copy of this library is already registered".into(),
            ));
        }
        tx.execute(
            "UPDATE libraries SET name = ?2, db_path = ?3, root_path = ?4 WHERE id = ?1",
            params![
                id,
                library.name,
                db.to_string_lossy(),
                root.to_string_lossy()
            ],
        )?;
        id
    } else if let Some(bootstrap) = bootstrap {
        let changed = tx.execute(
            "UPDATE libraries SET name = ?2, db_path = ?3, root_path = ?4, library_uuid = ?5
            WHERE db_path = ?1 AND root_path IS NULL AND library_uuid IS NULL AND is_active = 1",
            params![
                bootstrap.to_string_lossy(),
                library.name,
                db.to_string_lossy(),
                root.to_string_lossy(),
                library.uuid
            ],
        )?;
        if changed == 1 {
            tx.query_row(
                "SELECT id FROM libraries WHERE library_uuid = ?1",
                [&library.uuid],
                |row| row.get(0),
            )?
        } else {
            insert(&tx, library, &db, &root)?
        }
    } else {
        insert(&tx, library, &db, &root)?
    };
    tx.execute(
        "UPDATE libraries SET is_active = CASE WHEN id = ?1 THEN 1 ELSE 0 END",
        [id],
    )?;
    tx.commit()?;
    Ok(id)
}

fn insert(
    tx: &rusqlite::Transaction<'_>,
    library: &PortableLibrary,
    db: &Path,
    root: &Path,
) -> CoreResult<i64> {
    tx.execute(
        "INSERT INTO libraries (name, db_path, root_path, library_uuid, is_active, created_at)
        VALUES (?1, ?2, ?3, ?4, 0, ?5)",
        params![
            library.name,
            db.to_string_lossy(),
            root.to_string_lossy(),
            library.uuid,
            crate::db::unix_now()
        ],
    )?;
    Ok(tx.last_insert_rowid())
}
