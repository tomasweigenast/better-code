-- Tasks that wait for a session; without one, the first that is free. Those of
-- a project are done by `position`.
CREATE TABLE tasks (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session    TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    text       TEXT NOT NULL,
    position   INTEGER NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX tasks_project ON tasks (project, position);
CREATE INDEX tasks_session ON tasks (session);

-- What each session does with its task. `state` is JSON, and it is everything
-- needed to go on after a restart.
CREATE TABLE flows (
    session  TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE,
    state    TEXT NOT NULL,
    saved_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
