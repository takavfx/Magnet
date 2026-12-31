//! Persistent library scans. The worker owns its thread and uses separate SQLite connections.
mod analysis;
mod queue;
mod worker;

pub(crate) use analysis::{enrich_preview, pending};
pub use queue::{ScanJob, ScanStatus};
pub(crate) use queue::{enqueue, latest, request_cancel};
pub use worker::ScanWorker;
