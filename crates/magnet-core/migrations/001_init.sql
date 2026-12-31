CREATE TABLE IF NOT EXISTS schema_version (
  version INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS files (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL,
  ext TEXT,
  kind TEXT NOT NULL,
  size INTEGER,
  mtime INTEGER
);

CREATE INDEX IF NOT EXISTS idx_files_name ON files(lower(name));
CREATE INDEX IF NOT EXISTS idx_files_ext ON files(lower(ext));

CREATE TABLE IF NOT EXISTS tags (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL UNIQUE,
  color TEXT,
  description TEXT,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tags_lower_name ON tags(lower(name));

CREATE TABLE IF NOT EXISTS tag_relations (
  parent_tag_id INTEGER NOT NULL,
  child_tag_id INTEGER NOT NULL,
  PRIMARY KEY (parent_tag_id, child_tag_id),
  CHECK (parent_tag_id != child_tag_id),
  FOREIGN KEY (parent_tag_id) REFERENCES tags(id) ON DELETE CASCADE,
  FOREIGN KEY (child_tag_id) REFERENCES tags(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_tag_relations_child ON tag_relations(child_tag_id);

CREATE TABLE IF NOT EXISTS file_tags (
  file_id INTEGER NOT NULL,
  tag_id INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (file_id, tag_id),
  FOREIGN KEY (file_id) REFERENCES files(id) ON DELETE CASCADE,
  FOREIGN KEY (tag_id) REFERENCES tags(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_file_tags_tag ON file_tags(tag_id);

CREATE TABLE IF NOT EXISTS file_sync_state (
  file_id INTEGER PRIMARY KEY,
  last_seen_at INTEGER,
  missing_since INTEGER,
  metadata_sync_status TEXT,
  FOREIGN KEY (file_id) REFERENCES files(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS graph_cache (
  scope_hash TEXT PRIMARY KEY,
  payload_json TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tag_operation_history (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  action_json TEXT NOT NULL,
  inverse_json TEXT NOT NULL,
  state TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS operation_audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  event_type TEXT NOT NULL,
  detail_json TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS library_snapshots (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  name TEXT NOT NULL,
  file_path TEXT NOT NULL,
  reason TEXT NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS reanalysis_queue (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL,
  event_kind TEXT NOT NULL,
  priority INTEGER NOT NULL DEFAULT 100,
  status TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reanalysis_queue_pending
  ON reanalysis_queue(status, priority, id);

CREATE TABLE IF NOT EXISTS permission_errors (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  path TEXT NOT NULL,
  error_message TEXT NOT NULL,
  created_at INTEGER NOT NULL
);
