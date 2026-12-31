CREATE TABLE IF NOT EXISTS scan_jobs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  root_path TEXT NOT NULL,
  status TEXT NOT NULL,
  files_seen INTEGER NOT NULL DEFAULT 0,
  error_message TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_scan_jobs_active_root
  ON scan_jobs(root_path) WHERE status IN ('queued', 'running', 'cancel_requested');
ALTER TABLE file_sync_state ADD COLUMN last_scan_id INTEGER;
CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);
ALTER TABLE reanalysis_queue ADD COLUMN error_message TEXT;
CREATE INDEX IF NOT EXISTS idx_reanalysis_image_path
  ON reanalysis_queue(event_kind, path, status);
CREATE INDEX IF NOT EXISTS idx_reanalysis_image_pending
  ON reanalysis_queue(event_kind, status, priority, id);
CREATE TABLE IF NOT EXISTS file_analysis (
  file_id INTEGER PRIMARY KEY REFERENCES files(id) ON DELETE CASCADE,
  width INTEGER NOT NULL,
  height INTEGER NOT NULL,
  thumbnail_path TEXT NOT NULL,
  source_size INTEGER,
  source_mtime INTEGER
);
