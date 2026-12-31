use serde::{Deserialize, Serialize};

/// Entry kind within a browsed directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileKind {
    File,
    Directory,
    Symlink,
}

/// An indexed file no longer found after a successful scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingFile {
    pub id: i64,
    pub path: String,
}

/// Filesystem item returned by directory browsing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: FileKind,
    pub size: Option<u64>,
    pub modified_unix_secs: Option<u64>,
}

/// Supported preview categories for the detail inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewKind {
    Image,
    Video,
    Unsupported,
}

/// Metadata and preview classification for a selected file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePreview {
    pub path: String,
    pub name: String,
    pub size: Option<u64>,
    pub modified_unix_secs: Option<u64>,
    pub mime_type: Option<String>,
    pub preview_kind: PreviewKind,
    #[serde(default)]
    pub thumbnail_path: Option<String>,
    #[serde(default)]
    pub image_width: Option<u32>,
    #[serde(default)]
    pub image_height: Option<u32>,
}
