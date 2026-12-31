use crate::error::{CoreError, CoreResult};
use std::fs;
use std::path::{Path, PathBuf};

/// Filesystem locations managed by `MagnetCore`.
#[derive(Debug, Clone)]
pub struct CorePaths {
    pub data_dir: PathBuf,
    pub registry_db_path: PathBuf,
    pub default_library_db_path: PathBuf,
}

impl CorePaths {
    /// Resolves standard platform data paths for Magnet.
    pub fn resolve_default() -> CoreResult<Self> {
        let base = dirs::data_local_dir().ok_or_else(|| {
            CoreError::InvalidPath("failed to resolve platform local data directory".to_string())
        })?;
        Ok(Self::from_data_dir(base.join("magnet")))
    }

    /// Builds paths rooted inside a custom directory (useful for tests or portable runs).
    pub fn from_data_dir(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let registry_db_path = data_dir.join("registry.sqlite3");
        let default_library_db_path = data_dir.join("library-default.sqlite3");
        Self {
            data_dir,
            registry_db_path,
            default_library_db_path,
        }
    }
}

/// Expands a leading `~` or `~/` to the current user's home directory.
pub fn resolve_user_path(raw: &str) -> CoreResult<PathBuf> {
    // Spaces at either end can be part of a real filename. In particular,
    // trimming an absolute path changes its final component.
    if raw.is_empty() {
        return Err(CoreError::InvalidPath("path cannot be empty".to_string()));
    }
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = dirs::home_dir().ok_or_else(|| {
            CoreError::InvalidPath("failed to resolve user home directory".to_string())
        })?;
        if raw == "~" {
            return Ok(home);
        }
        return Ok(home.join(&raw[2..]));
    }
    Ok(PathBuf::from(raw))
}

/// Canonicalizes `raw` and verifies it points to an existing directory.
pub fn canonicalize_dir(raw: &str) -> CoreResult<PathBuf> {
    let resolved = resolve_user_path(raw)?;
    let canonical = fs::canonicalize(&resolved).map_err(|err| {
        CoreError::InvalidPath(format!("invalid directory '{}': {err}", resolved.display()))
    })?;
    if !canonical.is_dir() {
        return Err(CoreError::InvalidPath(format!(
            "selected path is not a directory: {}",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Canonicalizes `raw` and ensures it stays inside `root`.
pub fn canonicalize_within_root(root: &Path, raw: &str) -> CoreResult<PathBuf> {
    let resolved = resolve_user_path(raw)?;
    let canonical = fs::canonicalize(&resolved).map_err(|err| {
        CoreError::InvalidPath(format!(
            "failed to resolve path '{}': {err}",
            resolved.display()
        ))
    })?;
    if !is_within_root(root, &canonical) {
        return Err(CoreError::OutsideRoot(canonical.display().to_string()));
    }
    Ok(canonical)
}

/// Canonicalizes `raw` and ensures it is an existing regular file inside `root`.
pub fn canonical_file_in_root(root: &Path, raw: &str) -> CoreResult<PathBuf> {
    let canonical = canonicalize_within_root(root, raw)?;
    if !canonical.is_file() {
        return Err(CoreError::InvalidPath(format!(
            "requested path is not a file: {}",
            canonical.display()
        )));
    }
    Ok(canonical)
}

/// Returns `true` when `path` equals `root` or is a descendant of `root`.
pub fn is_within_root(root: &Path, path: &Path) -> bool {
    path == root || path.starts_with(root)
}

/// Converts a human library name into a filesystem-safe slug.
pub fn slugify(value: &str) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_ascii_whitespace() || ch == '-' || ch == '_' {
            out.push('-');
        }
    }
    let normalized = out.trim_matches('-').to_string();
    if normalized.is_empty() {
        "library".to_string()
    } else {
        normalized
    }
}
