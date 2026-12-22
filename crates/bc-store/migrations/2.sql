-- Headless agents. `status` is JSON; `ended_at` is null while one works.
CREATE TABLE agents (
    id         TEXT PRIMARY KEY,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session    TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    role       TEXT NOT NULL,
    title      TEXT NOT NULL,
    brief      TEXT NOT NULL,
    cwd        TEXT NOT NULL,
    backend    TEXT NOT NULL,
    model      TEXT,
    effort     TEXT,
    status     TEXT NOT NULL,
    answer     TEXT,
    started_at INTEGER NOT NULL,
    ended_at   INTEGER
) STRICT;
CREATE INDEX agents_project ON agents (project);
CREATE INDEX agents_session ON agents (session);
CREATE INDEX agents_ended ON agents (ended_at);

-- `seq` counts from 0, without gaps.
CREATE TABLE transcript_entries (
    agent TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    seq   INTEGER NOT NULL,
    at    INTEGER NOT NULL,
    what  TEXT NOT NULL,
    PRIMARY KEY (agent, seq)
) STRICT;

-- Closed without an answer: dismissed, or whoever asked ended.
CREATE TABLE questions (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    project   INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session   TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    agent     TEXT REFERENCES agents (id) ON DELETE SET NULL,
    text      TEXT NOT NULL,
    choices   TEXT,
    asked_at  INTEGER NOT NULL,
    answer    TEXT,
    closed_at INTEGER
) STRICT;
CREATE INDEX questions_project ON questions (project);
CREATE INDEX questions_session ON questions (session);
CREATE INDEX questions_agent ON questions (agent);
CREATE INDEX questions_closed ON questions (closed_at);

CREATE TABLE notes (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    project INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    agent   TEXT REFERENCES agents (id) ON DELETE SET NULL,
    author  TEXT NOT NULL,
    kind    TEXT NOT NULL,
    title   TEXT NOT NULL,
    body    TEXT NOT NULL,
    at      INTEGER NOT NULL
) STRICT;
CREATE INDEX notes_project ON notes (project, id);
CREATE INDEX notes_session ON notes (session);
CREATE INDEX notes_agent ON notes (agent);

CREATE TABLE backends (
    name TEXT PRIMARY KEY,
    spec TEXT NOT NULL
) STRICT, WITHOUT ROWID;

-- What the user wrote instead of our prompts.
CREATE TABLE prompt_overrides (
    key  TEXT PRIMARY KEY,
    text TEXT NOT NULL
) STRICT, WITHOUT ROWID;
