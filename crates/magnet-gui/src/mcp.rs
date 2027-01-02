//! Lifecycle and GUI command bridge for the embedded MCP server.
use magnet_core::MagnetCore;
use magnet_mcp::{Permissions, ServerHandle, TabInfo, UiCommand};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, RwLock, mpsc},
};

struct Runtime {
    tx: mpsc::Sender<UiCommand>,
    rx: mpsc::Receiver<UiCommand>,
    tabs: Arc<RwLock<Vec<TabInfo>>>,
    server: Option<ServerHandle>,
    config: Option<(PathBuf, Permissions, u16)>,
    error: Option<String>,
}
static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();

fn runtime() -> &'static Mutex<Runtime> {
    RUNTIME.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        Mutex::new(Runtime {
            tx,
            rx,
            tabs: Arc::default(),
            server: None,
            config: None,
            error: None,
        })
    })
}

pub fn sync(core: &Arc<MagnetCore>) {
    let Ok(mut rt) = runtime().lock() else { return };
    let config = core.get_settings().ok().and_then(|s| {
        if !s.mcp_enabled {
            return None;
        }
        Some((
            core.active_db_path().ok()?,
            Permissions {
                images: s.mcp_allow_images,
                tag_writes: s.mcp_allow_tag_writes,
                tabs: s.mcp_allow_tabs,
            },
            s.mcp_port,
        ))
    });
    if rt.config == config && (rt.server.is_some() || config.is_none()) {
        return;
    }
    rt.server.take();
    if let Ok(mut tabs) = rt.tabs.write() {
        tabs.clear();
    }
    rt.config = config.clone();
    rt.error = None;
    if let Some((_, permissions, port)) = config {
        match magnet_mcp::start(core.clone(), port, permissions, rt.tx.clone(), rt.tabs.clone()) {
            Ok(server) => rt.server = Some(server),
            Err(error) => rt.error = Some(error),
        }
    }
}

pub fn stop() {
    if let Ok(mut rt) = runtime().lock() {
        rt.server.take();
        rt.config = None;
        rt.error = None;
    }
}

pub fn status() -> (String, Option<(String, String)>) {
    let Ok(rt) = runtime().lock() else {
        return ("MCP unavailable".into(), None);
    };
    if let Some(server) = &rt.server {
        (
            format!("Listening at {}", server.endpoint),
            Some((server.endpoint.clone(), server.token.clone())),
        )
    } else if let Some(error) = &rt.error {
        (error.clone(), None)
    } else {
        ("Stopped".into(), None)
    }
}

/// The endpoint is present only while the local server is listening.
pub fn listening_endpoint() -> Option<String> {
    runtime().lock().ok()?.server.as_ref().map(|server| server.endpoint.clone())
}

pub fn commands() -> Vec<UiCommand> {
    runtime()
        .lock()
        .map(|rt| rt.rx.try_iter().collect())
        .unwrap_or_default()
}

pub fn accepts(library: &PathBuf, tab: bool) -> bool {
    runtime().lock().ok().is_some_and(|rt| {
        rt.server.is_some()
            && rt
                .config
                .as_ref()
                .is_some_and(|(db, p, _)| db == library && (!tab || p.tabs))
    })
}

pub fn accepts_tag_writes(library: &PathBuf) -> bool {
    runtime().lock().ok().is_some_and(|rt| {
        rt.server.is_some()
            && rt
                .config
                .as_ref()
                .is_some_and(|(db, p, _)| db == library && p.tag_writes)
    })
}

pub fn publish(tabs: Vec<TabInfo>) {
    if let Ok(rt) = runtime().lock() {
        if let Ok(mut current) = rt.tabs.write() {
            *current = tabs;
        }
    }
}
