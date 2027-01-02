//! Local MCP endpoint for the running Magnet application.
use axum::{
    Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::Response,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use magnet_core::{
    MagnetCore,
    error::{CoreError, CoreResult},
    models::{file::PreviewKind, tag::TagFilterMode},
    paths,
};
use rmcp::{
    ServerHandler,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
    transport::{
        StreamableHttpServerConfig, StreamableHttpService,
        streamable_http_server::session::local::LocalSessionManager,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::Cursor,
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use uuid::Uuid;

pub const PORT: u16 = magnet_core::models::settings::DEFAULT_MCP_PORT;
pub const TOKEN_FILE: &str = "mcp-session-token";
pub const PORT_FILE: &str = "mcp-port";

pub fn endpoint(port: u16) -> String {
    format!("http://127.0.0.1:{port}/mcp")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Permissions {
    pub images: bool,
    pub tag_writes: bool,
    pub tabs: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct TabFilter {
    /// Absolute directory path inside the active library; omit for library root.
    pub directory: Option<String>,
    pub query: Option<String>,
    pub included_tag_ids: Vec<i64>,
    pub excluded_tag_ids: Vec<i64>,
    pub include_subfolders: bool,
}

#[derive(Clone, Serialize)]
pub struct TabInfo {
    pub id: u64,
    pub filter: TabFilter,
    pub active: bool,
}

pub enum UiCommand {
    CreateTab {
        library: PathBuf,
        filter: TabFilter,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    Confirm {
        library: PathBuf,
        lines: Vec<String>,
        reply: oneshot::Sender<bool>,
    },
    Refresh {
        library: PathBuf,
    },
}

#[derive(Clone)]
struct Backend {
    core: Arc<MagnetCore>,
    library: PathBuf,
    permissions: Permissions,
    ui: mpsc::Sender<UiCommand>,
    tabs: Arc<RwLock<Vec<TabInfo>>>,
    plans: Arc<Mutex<HashMap<String, (Instant, Vec<TagAssignment>)>>>,
}

impl Backend {
    fn run<T>(&self, f: impl FnOnce(&MagnetCore) -> CoreResult<T>) -> CoreResult<T> {
        self.core.with_active_library(&self.library, f)
    }
    fn root(core: &MagnetCore) -> CoreResult<PathBuf> {
        core.get_root_directory()?.ok_or(CoreError::RootNotSelected)
    }
    fn validate_filter(core: &MagnetCore, filter: &TabFilter) -> CoreResult<TabFilter> {
        let root = Self::root(core)?;
        let mut filter = filter.clone();
        if let Some(dir) = &filter.directory {
            let path = paths::canonicalize_within_root(&root, dir)?;
            if !path.is_dir() {
                return Err(CoreError::InvalidPath("Expected a directory".into()));
            }
            filter.directory = Some(path.to_string_lossy().into_owned());
        }
        if filter.query.as_ref().is_some_and(|q| q.len() > 1024) {
            return Err(CoreError::InvalidInput("Query too long".into()));
        }
        let ids: std::collections::HashSet<_> =
            core.list_all_tags()?.iter().map(|t| t.id).collect();
        if filter
            .included_tag_ids
            .iter()
            .chain(&filter.excluded_tag_ids)
            .any(|id| !ids.contains(id))
        {
            return Err(CoreError::InvalidInput("Unknown tag ID".into()));
        }
        if filter
            .included_tag_ids
            .iter()
            .any(|id| filter.excluded_tag_ids.contains(id))
        {
            return Err(CoreError::InvalidInput(
                "A tag cannot be both included and excluded".into(),
            ));
        }
        Ok(filter)
    }
    fn validate_assignments(
        core: &MagnetCore,
        items: &[TagAssignment],
    ) -> CoreResult<Vec<TagAssignment>> {
        if items.is_empty() || items.len() > 100 {
            return Err(CoreError::InvalidInput(
                "Provide 1 to 100 file assignments".into(),
            ));
        }
        let root = Self::root(core)?;
        let mut seen = std::collections::HashSet::new();
        let mut result = Vec::new();
        for item in items {
            let file = paths::canonical_file_in_root(&root, &item.path)?;
            if !seen.insert(file.clone()) {
                return Err(CoreError::InvalidInput("Duplicate file".into()));
            }
            if item.tags.is_empty()
                || item.tags.len() > 20
                || item
                    .tags
                    .iter()
                    .any(|t| t.trim().is_empty() || t.len() > 100)
            {
                return Err(CoreError::InvalidInput(
                    "Provide 1 to 20 nonempty tags per file, at most 100 bytes each".into(),
                ));
            }
            result.push(TagAssignment {
                path: file.to_string_lossy().into_owned(),
                tags: item.tags.iter().map(|t| t.trim().to_owned()).collect(),
            });
        }
        Ok(result)
    }
    fn refresh(&self) {
        let _ = self.ui.send(UiCommand::Refresh {
            library: self.library.clone(),
        });
    }
    async fn confirm(&self, lines: Vec<String>) -> bool {
        let (reply, rx) = oneshot::channel();
        if self
            .ui
            .send(UiCommand::Confirm {
                library: self.library.clone(),
                lines,
                reply,
            })
            .is_err()
        {
            return false;
        }
        matches!(
            tokio::time::timeout(Duration::from_secs(120), rx).await,
            Ok(Ok(true))
        )
    }
}

#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TagAssignment {
    pub path: String,
    pub tags: Vec<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct Search {
    #[serde(default)]
    filter: TabFilter,
    /// Maximum number of results, from 1 to 200.
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    offset: usize,
}
fn default_limit() -> usize {
    50
}
#[derive(Deserialize, schemars::JsonSchema)]
struct FilePath {
    path: String,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct FilePaths {
    paths: Vec<String>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Plan {
    items: Vec<TagAssignment>,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct PlanId {
    plan_id: String,
}
#[derive(Deserialize, schemars::JsonSchema)]
struct Remove {
    paths: Vec<String>,
    tag_id: i64,
}

fn failure(error: impl ToString) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(error.to_string())])
}
fn output(result: CoreResult<Value>) -> CallToolResult {
    match result {
        Ok(value) => CallToolResult::success(vec![ContentBlock::text(value.to_string())]),
        Err(error) => failure(error),
    }
}
fn value<T: Serialize>(v: T) -> CoreResult<Value> {
    Ok(serde_json::to_value(v)?)
}

#[derive(Clone)]
struct MagnetServer {
    backend: Backend,
}

#[tool_router]
impl MagnetServer {
    #[tool(
        description = "Get the active Magnet library and available permissions.",
        annotations(read_only_hint = true)
    )]
    fn get_library_status(&self) -> CallToolResult {
        output(self.backend.run(|core| value(json!({
            "root": core.get_root_directory()?.map(|p| p.to_string_lossy().into_owned()),
            "permissions": { "images": self.backend.permissions.images, "tagWrites": self.backend.permissions.tag_writes, "tabs": self.backend.permissions.tabs }
        }))))
    }

    #[tool(
        description = "Search the indexed library. Use absolute paths and tag IDs. Results are paginated.",
        annotations(read_only_hint = true)
    )]
    fn search_files(&self, Parameters(p): Parameters<Search>) -> CallToolResult {
        output(self.backend.run(|core| {
            if !(1..=200).contains(&p.limit) { return Err(CoreError::InvalidInput("Limit must be 1 to 200".into())); }
            let f = Backend::validate_filter(core, &p.filter)?;
            let entries = core.search_index_excluding(f.directory.as_deref(), f.query.as_deref(), &f.included_tag_ids, &f.excluded_tag_ids, TagFilterMode::And)?;
            let scoped_only = !f.include_subfolders && f.query.as_deref().unwrap_or("").trim().is_empty()
                && f.included_tag_ids.is_empty() && f.excluded_tag_ids.is_empty();
            let entries: Vec<_> = entries.into_iter().filter(|e| !scoped_only || f.directory.as_deref().map_or_else(
                || core.get_root_directory().ok().flatten().is_some_and(|root| std::path::Path::new(&e.path).parent() == Some(root.as_path())),
                |dir| std::path::Path::new(&e.path).parent() == Some(std::path::Path::new(dir))
            )).collect();
            let total = entries.len();
            Ok(json!({"total": total, "files": entries.into_iter().skip(p.offset).take(p.limit).collect::<Vec<_>>()}))
        }))
    }

    #[tool(
        description = "List existing tags and parent relationships.",
        annotations(read_only_hint = true)
    )]
    fn list_tags(&self) -> CallToolResult {
        output(self.backend.run(|core| {
            Ok(json!({"tags": core.list_all_tags()?, "relations": core.list_tag_relations()?}))
        }))
    }

    #[tool(
        description = "Get the current tags for up to 100 files.",
        annotations(read_only_hint = true)
    )]
    fn get_file_tags(&self, Parameters(p): Parameters<FilePaths>) -> CallToolResult {
        output(self.backend.run(|core| {
            if p.paths.len() > 100 {
                return Err(CoreError::InvalidInput("Too many paths".into()));
            }
            let root = Backend::root(core)?;
            let mut rows = Vec::new();
            for path in p.paths {
                let path = paths::canonical_file_in_root(&root, &path)?
                    .to_string_lossy()
                    .into_owned();
                rows.push(json!({"path": path, "tags": core.list_tags_for_file(&path)?}));
            }
            value(rows)
        }))
    }

    #[tool(
        description = "Read a resized image for visual analysis. Requires image sharing permission. Returns image content to the connected client.",
        annotations(read_only_hint = true)
    )]
    fn get_image_preview(&self, Parameters(p): Parameters<FilePath>) -> CallToolResult {
        if !self.backend.permissions.images {
            return failure("Image sharing is disabled in Magnet settings");
        }
        let result = self.backend.run(|core| {
            let path = paths::canonical_file_in_root(&Backend::root(core)?, &p.path)?;
            let preview = core.get_file_preview(&path.to_string_lossy())?;
            if preview.preview_kind != PreviewKind::Image {
                return Err(CoreError::InvalidInput("Expected an image".into()));
            }
            let decode = |path: &std::path::Path| -> CoreResult<image::DynamicImage> {
                let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(32768);
                limits.max_image_height = Some(32768);
                limits.max_alloc = Some(256 * 1024 * 1024);
                reader.limits(limits);
                reader
                    .decode()
                    .map_err(|e| CoreError::OperationBlocked(format!("Cannot decode image: {e}")))
            };
            let image = match decode(&path) {
                Ok(image) => image,
                Err(error) => {
                    let Some(thumbnail) = preview.thumbnail_path else {
                        return Err(error);
                    };
                    let cache =
                        std::fs::canonicalize(core.active_db_path()?.with_extension("thumbnails"))?;
                    let thumbnail = std::fs::canonicalize(thumbnail)?;
                    if !thumbnail.starts_with(cache) {
                        return Err(CoreError::InvalidPath("Invalid thumbnail location".into()));
                    }
                    decode(&thumbnail)?
                }
            }
            .thumbnail(1024, 1024);
            let mut bytes = Cursor::new(Vec::new());
            image
                .write_to(&mut bytes, image::ImageFormat::Png)
                .map_err(|e| CoreError::OperationBlocked(e.to_string()))?;
            Ok(STANDARD.encode(bytes.into_inner()))
        });
        match result {
            Ok(data) => CallToolResult::success(vec![ContentBlock::image(data, "image/png")]),
            Err(error) => failure(error),
        }
    }

    #[tool(
        description = "Validate proposed per-file tag additions and return a plan ID for review. Does not modify tags. Ask the user to approve the displayed plan before applying.",
        annotations(read_only_hint = true)
    )]
    fn preview_tag_plan(&self, Parameters(p): Parameters<Plan>) -> CallToolResult {
        if !self.backend.permissions.tag_writes {
            return failure("Tag editing is disabled in Magnet settings");
        }
        output(self.backend.run(|core| {
            let items = Backend::validate_assignments(core, &p.items)?;
            let mut plans = self
                .backend
                .plans
                .lock()
                .map_err(|_| CoreError::LockPoisoned("plans"))?;
            plans.retain(|_, (time, _)| time.elapsed() < Duration::from_secs(300));
            if plans.len() >= 100 {
                return Err(CoreError::OperationBlocked("Too many pending plans".into()));
            }
            let id = Uuid::new_v4().to_string();
            plans.insert(id.clone(), (Instant::now(), items.clone()));
            Ok(json!({"plan_id": id, "items": items, "expires_in_seconds": 300}))
        }))
    }

    #[tool(
        description = "Apply a previously reviewed tag plan only after the user approves it. The plan is single use.",
        annotations(destructive_hint = false)
    )]
    async fn apply_tag_plan(&self, Parameters(p): Parameters<PlanId>) -> CallToolResult {
        if !self.backend.permissions.tag_writes {
            return failure("Tag editing is disabled in Magnet settings");
        }
        let plan = self.backend.run(|core| {
            let (_, items) = self
                .backend
                .plans
                .lock()
                .map_err(|_| CoreError::LockPoisoned("plans"))?
                .remove(&p.plan_id)
                .filter(|(time, _)| time.elapsed() < Duration::from_secs(300))
                .ok_or_else(|| {
                    CoreError::InvalidInput("Plan expired or unknown; preview again".into())
                })?;
            Backend::validate_assignments(core, &items)
        });
        let items = match plan {
            Ok(items) => items,
            Err(error) => return failure(error),
        };
        let lines = items
            .iter()
            .map(|item| format!("{} → {}", item.path, item.tags.join(", ")))
            .collect();
        if !self.backend.confirm(lines).await {
            return failure("Tag changes were not approved");
        }
        let result = self.backend.run(|core| {
            let items = Backend::validate_assignments(core, &items)?;
            let mut results = Vec::new();
            for item in items {
                match core.add_tags_to_files(std::slice::from_ref(&item.path), &item.tags) {
                    Ok(count) => results.push(json!({"path": item.path, "count": count})),
                    Err(error) => {
                        results.push(json!({"path": item.path, "error": error.to_string()}))
                    }
                }
            }
            value(results)
        });
        self.backend.refresh();
        output(result)
    }

    #[tool(
        description = "Remove a tag from specified files. Only call after explicit user approval.",
        annotations(destructive_hint = true)
    )]
    async fn remove_tags(&self, Parameters(p): Parameters<Remove>) -> CallToolResult {
        if !self.backend.permissions.tag_writes {
            return failure("Tag editing is disabled in Magnet settings");
        }
        if p.paths.is_empty() || p.paths.len() > 100 || p.tag_id <= 0 {
            return failure("Invalid paths or tag ID");
        }
        let lines = p
            .paths
            .iter()
            .map(|path| format!("Remove tag #{} from {}", p.tag_id, path))
            .collect();
        if !self.backend.confirm(lines).await {
            return failure("Tag removal was not approved");
        }
        let result = self.backend.run(|core| {
            if p.paths.is_empty() || p.paths.len() > 100 || p.tag_id <= 0 {
                return Err(CoreError::InvalidInput("Invalid paths or tag ID".into()));
            }
            let root = Backend::root(core)?;
            let files = p
                .paths
                .iter()
                .map(|path| {
                    paths::canonical_file_in_root(&root, path)
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .collect::<CoreResult<Vec<_>>>()?;
            value(json!({"count": core.remove_tag_from_files(&files, p.tag_id)?}))
        });
        self.backend.refresh();
        output(result)
    }

    #[tool(
        description = "List browser tabs and their current filters.",
        annotations(read_only_hint = true)
    )]
    fn list_browser_tabs(&self) -> CallToolResult {
        output(self.backend.run(|_| {
            let tabs = self
                .backend
                .tabs
                .read()
                .map_err(|_| CoreError::LockPoisoned("tabs"))?;
            value(&*tabs)
        }))
    }

    #[tool(
        description = "Create and display a new browser tab with the given search and tag filters.",
        annotations(destructive_hint = false)
    )]
    async fn create_filtered_tab(
        &self,
        Parameters(filter): Parameters<TabFilter>,
    ) -> CallToolResult {
        if !self.backend.permissions.tabs {
            return failure("Tab control is disabled in Magnet settings");
        }
        let filter = match self
            .backend
            .run(|core| Backend::validate_filter(core, &filter))
        {
            Ok(filter) => filter,
            Err(error) => return failure(error),
        };
        let (reply, rx) = oneshot::channel();
        if self
            .backend
            .ui
            .send(UiCommand::CreateTab {
                library: self.backend.library.clone(),
                filter,
                reply,
            })
            .is_err()
        {
            return failure("Magnet window is unavailable");
        }
        match tokio::time::timeout(Duration::from_secs(10), rx).await {
            Ok(Ok(Ok(id))) => {
                CallToolResult::success(vec![ContentBlock::text(json!({"tab_id": id}).to_string())])
            }
            Ok(Ok(Err(error))) => failure(error),
            _ => failure("Magnet did not acknowledge the tab request"),
        }
    }
}

#[tool_handler]
impl ServerHandler for MagnetServer {}

async fn authenticate(
    State(token): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let expected = format!("Bearer {token}");
    if request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some(expected.as_str())
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(request).await)
}

/// Owns the server thread; dropping it stops accepting connections.
pub struct ServerHandle {
    pub token: String,
    pub endpoint: String,
    token_file: PathBuf,
    port_file: PathBuf,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.token_file);
        let _ = std::fs::remove_file(&self.port_file);
    }
}

pub fn start(
    core: Arc<MagnetCore>,
    port: u16,
    permissions: Permissions,
    ui: mpsc::Sender<UiCommand>,
    tabs: Arc<RwLock<Vec<TabInfo>>>,
) -> Result<ServerHandle, String> {
    let library = core.active_db_path().map_err(|e| e.to_string())?;
    if port == 0 {
        return Err("MCP port must be between 1 and 65535".into());
    }
    let endpoint = endpoint(port);
    let listener = TcpListener::bind(("127.0.0.1", port))
        .map_err(|e| format!("Cannot bind {endpoint}: {e}"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let token_file = core.data_dir().join(TOKEN_FILE);
    let port_file = core.data_dir().join(PORT_FILE);
    // Replace stale files without following a preexisting symlink.
    let write_private = |path: &std::path::Path, contents: &[u8]| -> Result<(), String> {
        use std::io::Write;
        match std::fs::remove_file(path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot replace MCP file: {e}")),
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(path)
            .map_err(|e| format!("Cannot create MCP file: {e}"))?;
        file.write_all(contents)
            .map_err(|e| format!("Cannot write MCP file: {e}"))
    };
    write_private(&token_file, token.as_bytes())?;
    if let Err(error) = write_private(&port_file, port.to_string().as_bytes()) {
        let _ = std::fs::remove_file(&token_file);
        return Err(error);
    }
    let backend = Backend {
        core,
        library,
        permissions,
        ui,
        tabs,
        plans: Arc::default(),
    };
    let (shutdown, rx) = oneshot::channel();
    let auth = token.clone();
    let thread = std::thread::Builder::new()
        .name("magnet-mcp".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("MCP runtime: {e}");
                    return;
                }
            };
            runtime.block_on(async move {
                let service = StreamableHttpService::new(
                    move || {
                        Ok(MagnetServer {
                            backend: backend.clone(),
                        })
                    },
                    Arc::new(LocalSessionManager::default()),
                    StreamableHttpServerConfig::default()
                        .with_legacy_session_mode(false)
                        .with_json_response(true)
                        .enforce_origin_validation(),
                );
                let app = Router::new()
                    .route_service("/mcp", service)
                    .layer(middleware::from_fn_with_state(auth, authenticate));
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(l) => l,
                    Err(e) => {
                        eprintln!("MCP listener: {e}");
                        return;
                    }
                };
                tokio::select! {
                    result = axum::serve(listener, app) => {
                        if let Err(e) = result { eprintln!("MCP server: {e}"); }
                    }
                    _ = rx => {}
                }
            });
        })
        .map_err(|e| {
            let _ = std::fs::remove_file(&token_file);
            let _ = std::fs::remove_file(&port_file);
            e.to_string()
        })?;
    Ok(ServerHandle {
        token,
        endpoint,
        token_file,
        port_file,
        shutdown: Some(shutdown),
        thread: Some(thread),
    })
}
