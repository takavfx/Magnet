//! Persistent library scans. The worker owns its thread and uses separate SQLite connections.
mod analysis;
mod mpv_thumbnail;
#[cfg(target_os = "macos")]
mod macos_thumbnail;
mod queue;
mod worker;

pub(crate) use analysis::{enrich_preview, pending, thumbnail_stats, thumbnail_activity, media_thumbnails};
pub use queue::{ScanJob, ScanStatus};
pub(crate) use queue::{enqueue, latest, request_cancel};
pub use worker::ScanWorker;
