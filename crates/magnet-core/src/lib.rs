pub mod db;
pub mod error;
pub mod jobs;
pub mod models;
pub mod paths;
pub mod patterns;
pub mod portable;
pub mod services;

use crate::db::{init_library_database, init_registry_database};
use crate::error::{CoreError, CoreResult};
use crate::jobs::{ScanJob, ScanWorker};
use crate::models::file::{FileEntry, FilePreview, MissingFile};
use crate::models::graph::GraphData;
use crate::models::settings::{AppSettings, Library, LibraryHealthReport};
use crate::models::tag::{
    DuplicateTagGroup, RankedTagSuggestion, Tag, TagFilterMode, TagHistoryState, TagRelation,
    TagTreeNode,
};
use crate::paths::{CorePaths, canonicalize_dir};
use crate::services::suggestions::SuggestionContext;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

/// Thread-safe facade for Magnet's UI-independent core domain services.
#[derive(Debug)]
pub struct MagnetCore {
    paths: CorePaths,
    active_db_path: Mutex<PathBuf>,
    selected_root: Mutex<Option<PathBuf>>,
    scan_worker: ScanWorker,
    file_operations: Mutex<()>,
    active_lease: Mutex<Option<Arc<File>>>,
    leases: Mutex<HashMap<PathBuf, Weak<File>>>,
}

impl MagnetCore {
    /// Keep an operation on the expected library while preventing a concurrent switch.
    pub fn with_active_library<T>(
        &self,
        expected: &Path,
        operation: impl FnOnce(&Self) -> CoreResult<T>,
    ) -> CoreResult<T> {
        let _guard = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        if self.active_db_path()? != expected {
            return Err(CoreError::OperationBlocked("Active library changed; reconnect to the current library".into()));
        }
        operation(self)
    }
    pub fn data_dir(&self) -> &Path {
        &self.paths.data_dir
    }
    /// Initializes `MagnetCore` using standard platform data directories.
    pub fn open_default() -> CoreResult<Self> {
        let paths = CorePaths::resolve_default()?;
        Self::open_with_paths(paths)
    }

    /// Initializes `MagnetCore` using explicit paths (useful for tests or portable mode).
    pub fn open_with_paths(paths: CorePaths) -> CoreResult<Self> {
        let active_db =
            init_registry_database(&paths.registry_db_path, &paths.default_library_db_path)?;
        let active_db_path = portable::available_active(
            &paths.registry_db_path,
            PathBuf::from(active_db),
            &paths.default_library_db_path,
        )?;
        let mut leases = HashMap::new();
        let lease = if let Some(expected) =
            portable::registered_uuid(&paths.registry_db_path, &active_db_path)?
        {
            let directory = active_db_path
                .parent()
                .ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?;
            let lease = portable::lock_directory(directory)?;
            if portable::inspect(directory)?.uuid != expected {
                return Err(CoreError::InvalidInput(
                    "Portable library identity changed".into(),
                ));
            }
            leases.insert(active_db_path.clone(), Arc::downgrade(&lease));
            Some(lease)
        } else {
            None
        };
        init_library_database(&active_db_path)?;

        let initial_root =
            services::settings::read_library_root_path(&paths.registry_db_path, &active_db_path)?;
        if let Some(root) = &initial_root {
            services::file_moves::recover(root, &active_db_path)?;
        }

        let scan_worker = ScanWorker::default();
        scan_worker.wake(active_db_path.clone(), lease.clone())?;
        Ok(Self {
            paths,
            active_db_path: Mutex::new(active_db_path),
            selected_root: Mutex::new(initial_root),
            scan_worker,
            file_operations: Mutex::new(()),
            active_lease: Mutex::new(lease),
            leases: Mutex::new(leases),
        })
    }

    pub fn active_db_path(&self) -> CoreResult<PathBuf> {
        self.active_db_path
            .lock()
            .map(|guard| guard.clone())
            .map_err(|_| CoreError::LockPoisoned("active_db_path"))
    }

    pub fn registry_db_path(&self) -> &PathBuf {
        &self.paths.registry_db_path
    }

    pub fn is_portable_library(&self) -> CoreResult<bool> {
        Ok(self
            .active_lease
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_lease"))?
            .is_some())
    }

    // --- Root & Filesystem ---

    pub fn set_root_directory(&self, path: &str) -> CoreResult<PathBuf> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        if self
            .active_lease
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_lease"))?
            .is_some()
        {
            return Err(CoreError::OperationBlocked(
                "Portable libraries always use their files directory".into(),
            ));
        }
        let canonical = canonicalize_dir(path)?;
        let db_path = self.active_db_path()?;
        services::settings::update_library_root_path(
            &self.paths.registry_db_path,
            &db_path,
            &canonical,
        )?;
        let mut guard = self
            .selected_root
            .lock()
            .map_err(|_| CoreError::LockPoisoned("selected_root"))?;
        *guard = Some(canonical.clone());
        Ok(canonical)
    }

    pub fn get_root_directory(&self) -> CoreResult<Option<PathBuf>> {
        let current = self
            .selected_root
            .lock()
            .map_err(|_| CoreError::LockPoisoned("selected_root"))?
            .clone();
        if current.is_some() {
            return Ok(current);
        }

        let db_path = self.active_db_path()?;
        let stored =
            services::settings::read_library_root_path(&self.paths.registry_db_path, &db_path)?;
        if let Some(ref root) = stored {
            let mut guard = self
                .selected_root
                .lock()
                .map_err(|_| CoreError::LockPoisoned("selected_root"))?;
            *guard = Some(root.clone());
        }
        Ok(stored)
    }

    fn require_root(&self) -> CoreResult<PathBuf> {
        self.get_root_directory()?.ok_or(CoreError::RootNotSelected)
    }

    /// Queue a full scan, or return the existing active scan for this root.
    pub fn start_scan(&self) -> CoreResult<i64> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        let root = self.require_root()?;
        let db = self.active_db_path()?;
        services::file_moves::recover(&root, &db)?;
        let id = jobs::enqueue(&db, &root)?;
        let lease = self
            .active_lease
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_lease"))?
            .clone();
        self.scan_worker.wake(db, lease)?;
        Ok(id)
    }

    /// Move an indexed file within the library, preserving its ID and tags.
    pub fn move_file(&self, library: &Path, source: &str, destination_directory: &str) -> CoreResult<()> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        let root = self.require_root()?;
        let db = self.active_db_path()?;
        if db != library {
            return Err(CoreError::OperationBlocked("The active library changed; reopen the move dialog".into()));
        }
        let _lease = self.active_lease.lock().map_err(|_| CoreError::LockPoisoned("active_lease"))?.clone();
        services::file_moves::recover(&root, &db)?;
        services::file_moves::move_file(&root, &db, source, destination_directory)
    }

    /// Move a library file to the operating system's trash, retaining its tag history.
    pub fn trash_file(&self, library: &Path, source: &str) -> CoreResult<()> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        let root = self.require_root()?;
        let db = self.active_db_path()?;
        if db != library {
            return Err(CoreError::OperationBlocked("The active library changed; reopen the delete dialog".into()));
        }
        let _lease = self.active_lease.lock().map_err(|_| CoreError::LockPoisoned("active_lease"))?.clone();
        services::file_moves::recover(&root, &db)?;
        services::file_trash::trash(&root, &db, source)
    }

    /// Queue the initial scan only if this root has no scan history.
    pub fn ensure_initial_scan(&self) -> CoreResult<()> {
        if self.get_root_directory()?.is_some() && self.latest_scan()?.is_none() {
            self.start_scan()?;
        }
        Ok(())
    }

    pub fn latest_scan(&self) -> CoreResult<Option<ScanJob>> {
        let Some(root) = self.get_root_directory()? else {
            return Ok(None);
        };
        jobs::latest(&self.active_db_path()?, &root)
    }

    pub fn cancel_scan(&self, id: i64) -> CoreResult<()> {
        jobs::request_cancel(&self.active_db_path()?, id)
    }

    pub fn search_index(
        &self,
        path: Option<&str>,
        search: Option<&str>,
        selected_tag_ids: &[i64],
        filter_mode: TagFilterMode,
    ) -> CoreResult<Vec<FileEntry>> {
        services::filesystem::search_index(
            &self.require_root()?,
            &self.active_db_path()?,
            path,
            search,
            selected_tag_ids,
            filter_mode,
        )
    }

    /// Search while excluding files tagged with any of the specified tag branches.
    pub fn search_index_excluding(
        &self,
        path: Option<&str>,
        search: Option<&str>,
        selected_tag_ids: &[i64],
        excluded_tag_ids: &[i64],
        filter_mode: TagFilterMode,
    ) -> CoreResult<Vec<FileEntry>> {
        services::filesystem::search_index_excluding(
            &self.require_root()?,
            &self.active_db_path()?,
            path,
            search,
            selected_tag_ids,
            excluded_tag_ids,
            filter_mode,
        )
    }

    pub fn browse_directory(
        &self,
        path: Option<&str>,
        search: Option<&str>,
        selected_tag_ids: &[i64],
        filter_mode: TagFilterMode,
    ) -> CoreResult<Vec<FileEntry>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::filesystem::browse_directory(
            &root,
            &db_path,
            path,
            search,
            selected_tag_ids,
            filter_mode,
        )
    }

    /// Browse files recursively from the filesystem, whether indexed or not.
    pub fn browse_subfolders(
        &self,
        path: Option<&str>,
        search: Option<&str>,
        selected_tag_ids: &[i64],
        excluded_tag_ids: &[i64],
        filter_mode: TagFilterMode,
    ) -> CoreResult<Vec<FileEntry>> {
        services::filesystem::browse_subfolders(
            &self.require_root()?,
            &self.active_db_path()?,
            path,
            search,
            selected_tag_ids,
            excluded_tag_ids,
            filter_mode,
        )
    }

    pub fn get_file_preview(&self, path: &str) -> CoreResult<FilePreview> {
        let root = self.require_root()?;
        let mut preview = services::filesystem::get_file_preview(&root, path)?;
        let db = self.active_db_path()?;
        let conn = db::open_library_connection(&db)?;
        jobs::enrich_preview(&conn, &db, &root, &mut preview)?;
        Ok(preview)
    }

    /// Resolve cached image and video thumbnails for the current browser entries.
    pub fn media_thumbnails(&self, entries: &[FileEntry]) -> CoreResult<HashMap<String, PathBuf>> {
        let root = self.require_root()?;
        let db = self.active_db_path()?;
        let conn = db::open_library_connection(&db)?;
        jobs::media_thumbnails(&conn, &db, &root, entries)
    }

    /// Generate missing thumbnails for the files currently visible in a browser.
    pub fn request_thumbnails(&self, paths: Vec<String>) -> CoreResult<()> {
        let root = self.require_root()?;
        let db = self.active_db_path()?;
        let lease = self.active_lease.lock().map_err(|_| CoreError::LockPoisoned("active_lease"))?.clone();
        self.scan_worker.visible_thumbnails(db, lease, root, paths)
    }

    /// List files missing after a scan so a Finder move can be relinked explicitly.
    pub fn missing_files(&self) -> CoreResult<Vec<MissingFile>> {
        let root = self.require_root()?;
        let conn = db::open_library_connection(&self.active_db_path()?)?;
        let paths = portable::LibraryPaths::load(&conn, &root)?;
        let mut stmt = conn.prepare("SELECT f.id, f.path FROM files f JOIN file_sync_state s ON s.file_id = f.id WHERE s.missing_since IS NOT NULL ORDER BY f.path")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        let mut files = Vec::new();
        for row in rows {
            let (id, key) = row?;
            files.push(MissingFile {
                id,
                path: paths.decode(&key)?.to_string_lossy().into_owned(),
            });
        }
        Ok(files)
    }

    /// Associate a missing record with a user-selected file after a Finder move.
    pub fn relink_missing_file(&self, id: i64, target: &str) -> CoreResult<()> {
        services::tags::relink_missing_file(
            &self.require_root()?,
            &self.active_db_path()?,
            id,
            target,
        )
    }

    /// Restore a reviewed group of missing files atomically.
    pub fn relink_missing_files(&self, pairs: &[(i64, String)]) -> CoreResult<()> {
        services::tags::relink_missing_files(&self.require_root()?, &self.active_db_path()?, pairs)
    }

    /// Number of image analysis jobs waiting or currently running.
    pub fn pending_image_analysis(&self) -> CoreResult<u64> {
        let conn = db::open_library_connection(&self.active_db_path()?)?;
        jobs::pending(&conn)
    }

    /// Track thumbnail progress and completions for browser cache updates.
    pub fn thumbnail_activity(&self) -> CoreResult<(u64, i64, i64)> {
        let conn = db::open_library_connection(&self.active_db_path()?)?;
        jobs::thumbnail_activity(&conn)
    }

    /// Number and size of cached thumbnails, pending jobs, and last maintenance result.
    pub fn thumbnail_cache_status(&self) -> CoreResult<(u64, u64, u64, Option<String>)> {
        let db = self.active_db_path()?;
        let conn = db::open_library_connection(&db)?;
        let (count, bytes, pending) = jobs::thumbnail_stats(&conn, &db)?;
        Ok((count, bytes, pending, self.scan_worker.thumbnail_status(&db)?))
    }

    pub fn thumbnail_cache_progress(&self) -> CoreResult<(u64, Option<String>)> {
        let db = self.active_db_path()?;
        let conn = db::open_library_connection(&db)?;
        Ok((jobs::pending(&conn)?, self.scan_worker.thumbnail_status(&db)?))
    }

    /// Rebuild or clear generated thumbnails on the library worker.
    pub fn maintain_thumbnails(&self, clear: bool) -> CoreResult<()> {
        let db = self.active_db_path()?;
        let lease = self.active_lease.lock().map_err(|_| CoreError::LockPoisoned("active_lease"))?.clone();
        self.scan_worker.thumbnails(db, lease, clear)
    }

    /// Return the file's connected neighborhood at the configured link distance.
    pub fn local_graph(&self, path: &str) -> CoreResult<GraphData> {
        let root = self.require_root()?;
        let file = paths::canonical_file_in_root(&root, path)?;
        let depth = self.get_settings()?.local_graph_depth;
        services::graph::local_graph(&self.active_db_path()?, &root, &file, depth)
    }

    /// Analyzes a directory within the selected root.
    pub fn analyze_graph(
        &self,
        path: Option<&str>,
        advanced: bool,
        tag_ids: &[i64],
    ) -> CoreResult<GraphData> {
        self.analyze_graph_with_filters(path, advanced, tag_ids, &[])
    }

    pub fn analyze_graph_with_filters(
        &self,
        path: Option<&str>,
        advanced: bool,
        tag_ids: &[i64],
        excluded_tag_ids: &[i64],
    ) -> CoreResult<GraphData> {
        self.analyze_graph_mode(path, advanced, tag_ids, excluded_tag_ids, false)
    }

    pub fn analyze_tag_paths_graph(
        &self,
        path: Option<&str>,
        advanced: bool,
        tag_ids: &[i64],
        excluded_tag_ids: &[i64],
    ) -> CoreResult<GraphData> {
        self.analyze_graph_mode(path, advanced, tag_ids, excluded_tag_ids, true)
    }

    /// Analyze tag hierarchy and co-occurrence without file or directory nodes.
    pub fn analyze_tags_graph(
        &self, path: Option<&str>, advanced: bool, tag_ids: &[i64], excluded_tag_ids: &[i64],
    ) -> CoreResult<GraphData> {
        let root = self.require_root()?;
        let scope = match path {
            Some(path) => paths::canonicalize_within_root(&root, path)?,
            None => root.clone(),
        };
        if !scope.is_dir() {
            return Err(CoreError::InvalidPath(format!("graph scope is not a directory: {}", scope.display())));
        }
        let settings = self.get_settings()?;
        services::graph::analyze_tags_graph(
            &self.active_db_path()?, &root, &scope, advanced, tag_ids, excluded_tag_ids,
            &patterns::parse_patterns(&settings.exclusion_dir_patterns),
            &patterns::parse_patterns(&settings.exclusion_file_patterns),
        )
    }

    pub fn analyze_similarity_graph(
        &self,
        path: Option<&str>,
        advanced: bool,
        tag_ids: &[i64],
        excluded_tag_ids: &[i64],
    ) -> CoreResult<GraphData> {
        let root = self.require_root()?;
        let scope = match path {
            Some(path) => paths::canonicalize_within_root(&root, path)?,
            None => root.clone(),
        };
        if !scope.is_dir() {
            return Err(CoreError::InvalidPath(format!(
                "graph scope is not a directory: {}",
                scope.display()
            )));
        }
        let settings = self.get_settings()?;
        services::graph::analyze_similarity_graph(
            &self.active_db_path()?,
            &root,
            &scope,
            advanced,
            tag_ids,
            excluded_tag_ids,
            &patterns::parse_patterns(&settings.exclusion_dir_patterns),
            &patterns::parse_patterns(&settings.exclusion_file_patterns),
            &settings.graph_display,
        )
    }

    fn analyze_graph_mode(
        &self,
        path: Option<&str>,
        advanced: bool,
        tag_ids: &[i64],
        excluded_tag_ids: &[i64],
        tagged_only: bool,
    ) -> CoreResult<GraphData> {
        let root = self.require_root()?;
        let scope = match path {
            Some(path) => paths::canonicalize_within_root(&root, path)?,
            None => root.clone(),
        };
        if !scope.is_dir() {
            return Err(CoreError::InvalidPath(format!(
                "graph scope is not a directory: {}",
                scope.display()
            )));
        }
        let settings = self.get_settings()?;
        let analyze = if tagged_only {
            services::graph::analyze_tag_paths_graph
        } else {
            services::graph::analyze_graph_with_filters
        };
        analyze(
            &self.active_db_path()?,
            &root,
            &scope,
            advanced,
            tag_ids,
            excluded_tag_ids,
            &patterns::parse_patterns(&settings.exclusion_dir_patterns),
            &patterns::parse_patterns(&settings.exclusion_file_patterns),
        )
    }

    // --- Settings & Libraries ---

    pub fn get_settings(&self) -> CoreResult<AppSettings> {
        let db_path = self.active_db_path()?;
        services::settings::get_settings(&db_path)
    }

    pub fn update_settings(&self, next: &AppSettings) -> CoreResult<AppSettings> {
        let db_path = self.active_db_path()?;
        services::settings::update_settings(&db_path, next)
    }

    /// Directory bookmarks are stored with the library using portable path keys.
    pub fn directory_bookmarks(&self) -> CoreResult<Vec<PathBuf>> {
        let root = self.require_root()?;
        let conn = db::open_library_connection(&self.active_db_path()?)?;
        let paths = portable::LibraryPaths::load(&conn, &root)?;
        let keys: Vec<String> = db::read_setting(&conn, "directory_bookmarks")?
            .and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        keys.iter().map(|key| {
            if paths.portable && key == "." { Ok(root.clone()) } else { paths.decode(key) }
        }).collect()
    }

    pub fn set_directory_bookmark(&self, path: &Path, bookmarked: bool) -> CoreResult<()> {
        let root = self.require_root()?;
        let conn = db::open_library_connection(&self.active_db_path()?)?;
        let paths = portable::LibraryPaths::load(&conn, &root)?;
        let mut keys: Vec<String> = db::read_setting(&conn, "directory_bookmarks")?
            .and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        let key = if bookmarked {
            let path = paths::canonicalize_within_root(&root, &path.to_string_lossy())?;
            if !path.is_dir() { return Err(CoreError::InvalidPath("Bookmark must be a directory".into())); }
            if paths.portable && path == root { ".".to_owned() } else { paths.encode(&path)? }
        } else if paths.portable && path == root { ".".to_owned() } else { paths.encode(path)? };
        if bookmarked {
            if !keys.contains(&key) { keys.push(key); }
        } else { keys.retain(|k| k != &key); }
        let json = serde_json::to_string(&keys).map_err(|e| CoreError::InvalidInput(e.to_string()))?;
        db::upsert_setting(&conn, "directory_bookmarks", &json)
    }

    pub fn list_libraries(&self) -> CoreResult<Vec<Library>> {
        services::settings::list_libraries(&self.paths.registry_db_path)
    }

    /// Completes setup of the bootstrap library when it has no usable root.
    pub fn configure_initial_library(&self, name: &str, path: &str) -> CoreResult<PathBuf> {
        if self.get_root_directory()?.is_some() {
            return Err(CoreError::OperationBlocked(
                "library already has a root directory".into(),
            ));
        }
        let root = canonicalize_dir(path)?;
        let db = self.active_db_path()?;
        services::settings::configure_initial_library(
            &self.paths.registry_db_path,
            &db,
            name,
            &root,
        )?;
        *self
            .selected_root
            .lock()
            .map_err(|_| CoreError::LockPoisoned("selected_root"))? = Some(root.clone());
        Ok(root)
    }

    pub fn create_library(&self, name: &str, root_path: Option<String>) -> CoreResult<Library> {
        let db_path = self.active_db_path()?;
        services::settings::create_library(&self.paths.registry_db_path, &db_path, name, root_path)
    }

    /// Create and activate a package containing library.sqlite3 and files/.
    pub fn create_portable_library(&self, name: &str, directory: &Path) -> CoreResult<Library> {
        let (package, lease) = portable::create(name, directory)?;
        self.register_portable(package, lease)
    }

    /// Create a new directory named after the library inside the selected parent.
    /// An existing directory or file is never reused or overwritten.
    pub fn create_portable_library_in(&self, name: &str, parent: &Path) -> CoreResult<Library> {
        let parent = std::fs::canonicalize(parent)?;
        if !parent.is_dir() {
            return Err(CoreError::InvalidPath("Expected a parent directory".into()));
        }
        let directory = portable::library_directory(&parent, name)?;
        std::fs::create_dir(&directory).map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                CoreError::AlreadyExists(directory.display().to_string())
            } else {
                CoreError::Io(error)
            }
        })?;
        match portable::create(name, &directory) {
            Ok((package, lease)) => self.register_portable(package, lease),
            Err(error) => {
                // Remove only an empty directory created by this operation.
                let _ = std::fs::remove_dir(&directory);
                Err(error)
            }
        }
    }

    /// Open an existing package at its current mount location.
    pub fn open_portable_library(&self, directory: &Path) -> CoreResult<Library> {
        let package = portable::inspect(directory)?;
        let db = package.directory.join(portable::DATABASE);
        if db == self.active_db_path()? {
            return self
                .list_libraries()?
                .into_iter()
                .find(|lib| lib.is_active)
                .ok_or_else(|| CoreError::NotFound("active library".into()));
        }
        let lease = self.portable_lease(&db)?;
        let verified = portable::inspect(&package.directory)?;
        if verified.uuid != package.uuid {
            return Err(CoreError::InvalidInput(
                "Portable library identity changed".into(),
            ));
        }
        self.register_portable(verified, lease)
    }

    fn portable_lease(&self, db: &Path) -> CoreResult<Arc<File>> {
        let mut leases = self
            .leases
            .lock()
            .map_err(|_| CoreError::LockPoisoned("leases"))?;
        if let Some(lease) = leases.get(db).and_then(Weak::upgrade) {
            return Ok(lease);
        }
        let directory = db
            .parent()
            .ok_or_else(|| CoreError::InvalidPath("database has no parent".into()))?;
        let lease = portable::lock_directory(directory)?;
        leases.insert(db.to_path_buf(), Arc::downgrade(&lease));
        Ok(lease)
    }

    fn register_portable(
        &self,
        package: portable::PortableLibrary,
        lease: Arc<File>,
    ) -> CoreResult<Library> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        let current = self.active_db_path()?;
        let bootstrap = if current == self.paths.default_library_db_path
            && self.get_root_directory()?.is_none()
        {
            Some(current.as_path())
        } else {
            None
        };
        let id = portable::register(&self.paths.registry_db_path, &package, bootstrap)?;
        let db = package.directory.join(portable::DATABASE);
        let root = package.directory.join(portable::FILES);
        self.activate_portable(db, root, Some(lease))?;
        self.list_libraries()?
            .into_iter()
            .find(|lib| lib.id == id)
            .ok_or_else(|| CoreError::NotFound(format!("library id {id}")))
    }

    fn activate_portable(
        &self,
        db: PathBuf,
        root: PathBuf,
        lease: Option<Arc<File>>,
    ) -> CoreResult<()> {
        services::file_moves::recover(&root, &db)?;
        if let Some(lease) = &lease {
            self.leases
                .lock()
                .map_err(|_| CoreError::LockPoisoned("leases"))?
                .insert(db.clone(), Arc::downgrade(lease));
        }
        *self
            .active_db_path
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_db_path"))? = db.clone();
        *self
            .selected_root
            .lock()
            .map_err(|_| CoreError::LockPoisoned("selected_root"))? = Some(root);
        *self
            .active_lease
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_lease"))? = lease.clone();
        self.scan_worker.wake(db, lease)
    }

    pub fn switch_library(&self, library_id: i64) -> CoreResult<Library> {
        let _operation = self.file_operations.lock().map_err(|_| CoreError::LockPoisoned("file_operations"))?;
        let candidate = self
            .list_libraries()?
            .into_iter()
            .find(|lib| lib.id == library_id)
            .ok_or_else(|| CoreError::NotFound(format!("library id {library_id}")))?;
        let next_db = PathBuf::from(&candidate.db_path);
        if next_db == self.active_db_path()? {
            return Ok(candidate);
        }
        let lease = if let Some(expected) =
            portable::registered_uuid(&self.paths.registry_db_path, &next_db)?
        {
            if !next_db.is_file() {
                return Err(CoreError::InvalidPath(
                    "Portable library is unavailable; reconnect it or open it at its new location"
                        .into(),
                ));
            }
            let lease = self.portable_lease(&next_db)?;
            if portable::inspect(next_db.parent().unwrap())?.uuid != expected {
                return Err(CoreError::InvalidInput(
                    "Portable library identity changed".into(),
                ));
            }
            Some(lease)
        } else {
            None
        };
        if lease.is_some() {
            services::file_moves::recover(&portable::files_directory(&next_db)?, &next_db)?;
        } else if let Some(root) = services::settings::read_library_root_path(&self.paths.registry_db_path, &next_db)? {
            services::file_moves::recover(&root, &next_db)?;
        }
        let library = services::settings::switch_library(&self.paths.registry_db_path, library_id)?;
        let next_db = PathBuf::from(&library.db_path);
        if lease.is_some() {
            let root = portable::files_directory(&next_db)?;
            self.activate_portable(next_db, root, lease)?;
            return Ok(library);
        }
        {
            let mut db_guard = self
                .active_db_path
                .lock()
                .map_err(|_| CoreError::LockPoisoned("active_db_path"))?;
            *db_guard = next_db.clone();
        }
        let next_root =
            services::settings::read_library_root_path(&self.paths.registry_db_path, &next_db)?;
        {
            let mut root_guard = self
                .selected_root
                .lock()
                .map_err(|_| CoreError::LockPoisoned("selected_root"))?;
            *root_guard = next_root;
        }
        *self
            .active_lease
            .lock()
            .map_err(|_| CoreError::LockPoisoned("active_lease"))? = None;
        self.scan_worker.wake(next_db, None)?;
        Ok(library)
    }

    pub fn delete_library(
        &self,
        library_id: i64,
        delete_sqlite_file: bool,
    ) -> CoreResult<Vec<Library>> {
        if delete_sqlite_file {
            if let Some(library) = self
                .list_libraries()?
                .into_iter()
                .find(|lib| lib.id == library_id)
            {
                if portable::registered_uuid(
                    &self.paths.registry_db_path,
                    Path::new(&library.db_path),
                )?
                .is_some()
                {
                    return Err(CoreError::OperationBlocked("Remove the portable library from the registry first; delete its folder in Finder when it is closed".into()));
                }
            }
        }
        let db_path = self.active_db_path()?;
        services::settings::delete_library(
            &self.paths.registry_db_path,
            &db_path,
            library_id,
            delete_sqlite_file,
        )
    }

    /// Open a library item with its associated application.
    pub fn open_in_default_app(&self, path: &str) -> CoreResult<()> {
        let root = self.require_root()?;
        let target = paths::canonicalize_within_root(&root, path)?;
        services::filesystem::open_in_default_app(&target)
    }

    /// Reveal a file or directory in the operating system's file manager.
    pub fn reveal_in_file_manager(&self, path: &str) -> CoreResult<()> {
        let root = self.require_root()?;
        let target = paths::canonicalize_within_root(&root, path)?;
        services::filesystem::reveal_in_file_manager(&target)
    }

    pub fn run_library_health_check(&self) -> CoreResult<LibraryHealthReport> {
        let db_path = self.active_db_path()?;
        services::settings::run_library_health_check(&db_path)
    }

    pub fn open_library_storage_location(&self, library_id: i64) -> CoreResult<()> {
        services::settings::open_library_storage_location(&self.paths.registry_db_path, library_id)
    }

    // --- Tags & Hierarchy ---

    pub fn list_all_tags(&self) -> CoreResult<Vec<Tag>> {
        let db_path = self.active_db_path()?;
        services::tags::list_all_tags(&db_path)
    }

    pub fn list_tags_for_file(&self, path: &str) -> CoreResult<Vec<Tag>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::list_tags_for_file(&root, &db_path, path)
    }

    pub fn list_tags_for_files(&self, paths: &[String]) -> CoreResult<Vec<Tag>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::list_tags_for_files(&root, &db_path, paths)
    }

    pub fn list_tag_coverage(&self, paths: &[String]) -> CoreResult<Vec<(Tag, usize)>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::list_tag_coverage(&root, &db_path, paths)
    }

    pub fn create_tag(
        &self,
        name: &str,
        color: Option<String>,
        description: Option<String>,
    ) -> CoreResult<Tag> {
        let db_path = self.active_db_path()?;
        services::tags::create_tag(&db_path, name, color, description)
    }

    pub fn create_tag_with_parent(
        &self,
        name: &str,
        color: Option<String>,
        description: Option<String>,
        parent_tag_id: Option<i64>,
    ) -> CoreResult<Tag> {
        let db_path = self.active_db_path()?;
        services::tags::create_tag_with_parent(&db_path, name, color, description, parent_tag_id)
    }

    pub fn update_tag(
        &self,
        tag_id: i64,
        name: &str,
        color: Option<String>,
        description: Option<String>,
    ) -> CoreResult<Tag> {
        let db_path = self.active_db_path()?;
        services::tags::update_tag(&db_path, tag_id, name, color, description)
    }

    pub fn delete_tag(&self, tag_id: i64) -> CoreResult<()> {
        let db_path = self.active_db_path()?;
        services::tags::delete_tag(&db_path, tag_id)
    }

    pub fn list_tag_relations(&self) -> CoreResult<Vec<TagRelation>> {
        let db_path = self.active_db_path()?;
        services::tags::list_tag_relations(&db_path)
    }

    pub fn build_tag_tree(&self) -> CoreResult<Vec<TagTreeNode>> {
        let db_path = self.active_db_path()?;
        let tags = services::tags::list_all_tags(&db_path)?;
        let relations = services::tags::list_tag_relations(&db_path)?;
        Ok(services::tag_tree::build_tag_tree(&tags, &relations))
    }

    pub fn set_tag_parent(
        &self,
        child_tag_id: i64,
        parent_tag_id: Option<i64>,
    ) -> CoreResult<Vec<TagRelation>> {
        let db_path = self.active_db_path()?;
        services::tags::set_tag_parent(&db_path, child_tag_id, parent_tag_id)
    }

    pub fn add_tag_to_file(
        &self,
        path: &str,
        tag_name: &str,
        color: Option<String>,
        description: Option<String>,
    ) -> CoreResult<Vec<Tag>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::add_tag_to_file(&root, &db_path, path, tag_name, color, description)
    }

    pub fn remove_tag_from_file(&self, path: &str, tag_id: i64) -> CoreResult<Vec<Tag>> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::remove_tag_from_file(&root, &db_path, path, tag_id)
    }

    pub fn add_tag_to_files(
        &self,
        paths: &[String],
        tag_name: &str,
        color: Option<String>,
        description: Option<String>,
    ) -> CoreResult<usize> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::add_tag_to_files(&root, &db_path, paths, tag_name, color, description)
    }

    pub fn add_tags_to_files(&self, paths: &[String], names: &[String]) -> CoreResult<usize> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        let tags: Vec<_> = names
            .iter()
            .map(|name| (name.clone(), None, None))
            .collect();
        services::tags::add_tags_to_files(&root, &db_path, paths, &tags)
    }

    pub fn remove_tag_from_files(&self, paths: &[String], tag_id: i64) -> CoreResult<usize> {
        let root = self.require_root()?;
        let db_path = self.active_db_path()?;
        services::tags::remove_tag_from_files(&root, &db_path, paths, tag_id)
    }

    pub fn preview_duplicate_tags(&self) -> CoreResult<Vec<DuplicateTagGroup>> {
        let db_path = self.active_db_path()?;
        services::tags::preview_duplicate_tags(&db_path)
    }

    pub fn normalize_duplicate_tags(&self) -> CoreResult<usize> {
        let db_path = self.active_db_path()?;
        services::tags::normalize_duplicate_tags(&db_path)
    }

    pub fn get_tag_history_state(&self) -> CoreResult<TagHistoryState> {
        let db_path = self.active_db_path()?;
        services::tags::get_tag_history_state(&db_path)
    }

    pub fn undo_last_tag_operation(&self) -> CoreResult<TagHistoryState> {
        let db_path = self.active_db_path()?;
        services::tags::undo_last_tag_operation(&db_path)
    }

    pub fn redo_last_tag_operation(&self) -> CoreResult<TagHistoryState> {
        let db_path = self.active_db_path()?;
        services::tags::redo_last_tag_operation(&db_path)
    }

    pub fn suggest_tags(
        &self,
        query: &str,
        contexts: &[SuggestionContext<'_>],
        exclude_names_lower: &HashSet<String>,
        limit: usize,
    ) -> CoreResult<Vec<RankedTagSuggestion>> {
        let all_tags = self.list_all_tags()?;
        let tokens = services::suggestions::build_context_tokens(contexts);
        let lower_strings: Vec<String> = contexts
            .iter()
            .flat_map(|ctx| [ctx.name, ctx.path, ctx.mime_type])
            .flatten()
            .map(str::to_lowercase)
            .collect();
        let mut ranked = services::suggestions::rank_tag_suggestions(
            &all_tags,
            exclude_names_lower,
            query,
            &tokens,
            &lower_strings,
            usize::MAX,
        );
        if !self.get_settings()?.suggestions_include_root_tags {
            let children: HashSet<_> = self
                .list_tag_relations()?
                .into_iter()
                .map(|relation| relation.child_tag_id)
                .collect();
            ranked.retain(|item| children.contains(&item.tag.id));
        }
        if query.trim().is_empty()
            && !contexts.is_empty()
            && let Some(root) = self.get_root_directory()?
        {
            let boosts = services::suggestions::contextual_tag_boosts(
                &root,
                &self.active_db_path()?,
                contexts,
            )?;
            for item in &mut ranked {
                item.score += boosts.get(&item.tag.id).copied().unwrap_or_default();
            }
            ranked.sort_by(|a, b| {
                b.score
                    .total_cmp(&a.score)
                    .then_with(|| a.tag.name.to_lowercase().cmp(&b.tag.name.to_lowercase()))
            });
        }
        ranked.truncate(limit);
        Ok(ranked)
    }
}

pub fn core_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
