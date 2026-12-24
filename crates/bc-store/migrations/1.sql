-- AUTOINCREMENT: ids of removed rows are never used again, so whatever still
-- mentions one (the activity log, an open window) can't point to another.
CREATE TABLE projects (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    -- The name as it is compared: SQLite's NOCASE only knows ASCII.
    name_key   TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
) STRICT;

-- The order of the ids is the user's order.
CREATE TABLE project_folders (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    alias      TEXT NOT NULL,
    alias_key  TEXT NOT NULL,
    path       TEXT NOT NULL,
    repo       TEXT,
    is_primary INTEGER NOT NULL DEFAULT 0,
    UNIQUE (project, alias_key),
    UNIQUE (project, path)
) STRICT;
CREATE UNIQUE INDEX project_folders_primary ON project_folders (project) WHERE is_primary;

CREATE TABLE project_settings (
    project INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    key     TEXT NOT NULL,
    value   TEXT NOT NULL,
    PRIMARY KEY (project, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE ui_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE sessions (
    id         TEXT PRIMARY KEY,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    folder     INTEGER NOT NULL REFERENCES project_folders (id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    name       TEXT,
    title      TEXT,
    cwd        TEXT NOT NULL,
    status     TEXT NOT NULL,
    exit_code  INTEGER,
    claude_id  TEXT,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;
CREATE INDEX sessions_project ON sessions (project);
CREATE INDEX sessions_folder ON sessions (folder);
CREATE INDEX sessions_started ON sessions (started_at);

-- No foreign keys: the log outlives what it talks about.
CREATE TABLE events (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    at      INTEGER NOT NULL,
    project INTEGER,
    session TEXT,
    kind    TEXT NOT NULL,
    data    TEXT NOT NULL
) STRICT;
CREATE INDEX events_project ON events (project, id);
CREATE INDEX events_at ON events (at);
