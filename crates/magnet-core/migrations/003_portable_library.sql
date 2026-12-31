-- Empty for legacy libraries. A row identifies a relocatable library package.
CREATE TABLE IF NOT EXISTS portable_library (
  singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
  uuid TEXT NOT NULL UNIQUE,
  name TEXT NOT NULL
);
