-- What each project remembers. Removed ones stay, for their history, but are
-- not in the index. No foreign key for `plan`: it only says where it came from.
CREATE TABLE memories (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    folder     INTEGER REFERENCES project_folders (id) ON DELETE SET NULL,
    kind       TEXT NOT NULL,
    title      TEXT NOT NULL,
    -- The title as it is compared.
    title_key  TEXT NOT NULL,
    content    TEXT NOT NULL,
    topic      TEXT,
    pinned     INTEGER NOT NULL DEFAULT 0,
    revision   INTEGER NOT NULL DEFAULT 1,
    author     TEXT NOT NULL,
    source     TEXT NOT NULL,
    session    TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    agent      TEXT REFERENCES agents (id) ON DELETE SET NULL,
    plan       TEXT,
    stage      TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    removed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX memories_topic ON memories (project, topic) WHERE topic IS NOT NULL AND removed_at IS NULL;
CREATE INDEX memories_project ON memories (project, updated_at) WHERE removed_at IS NULL;
CREATE INDEX memories_folder ON memories (folder);
CREATE INDEX memories_session ON memories (session);
CREATE INDEX memories_agent ON memories (agent);

CREATE TABLE memory_revisions (
    memory   INTEGER NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    folder   INTEGER REFERENCES project_folders (id) ON DELETE SET NULL,
    kind     TEXT NOT NULL,
    title    TEXT NOT NULL,
    content  TEXT NOT NULL,
    topic    TEXT,
    author   TEXT NOT NULL,
    at       INTEGER NOT NULL,
    PRIMARY KEY (memory, revision)
) STRICT, WITHOUT ROWID;
CREATE INDEX memory_revisions_folder ON memory_revisions (folder);

-- `status` is pending, approved (then `memory` is what it became) or rejected.
CREATE TABLE memory_proposals (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    project   INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    folder    INTEGER REFERENCES project_folders (id) ON DELETE SET NULL,
    kind      TEXT NOT NULL,
    title     TEXT NOT NULL,
    title_key TEXT NOT NULL,
    content   TEXT NOT NULL,
    topic     TEXT,
    author    TEXT NOT NULL,
    source    TEXT NOT NULL,
    session   TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    agent     TEXT REFERENCES agents (id) ON DELETE SET NULL,
    plan      TEXT,
    stage     TEXT,
    at        INTEGER NOT NULL,
    status    TEXT NOT NULL DEFAULT 'pending',
    reason    TEXT,
    memory    INTEGER REFERENCES memories (id) ON DELETE SET NULL,
    closed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX memory_proposals_pending ON memory_proposals (project, title_key) WHERE status = 'pending';
CREATE INDEX memory_proposals_folder ON memory_proposals (folder);
CREATE INDEX memory_proposals_session ON memory_proposals (session);
CREATE INDEX memory_proposals_agent ON memory_proposals (agent);
CREATE INDEX memory_proposals_memory ON memory_proposals (memory);

-- `rowid` is the id of the memory. `words` has the ones that the others only
-- have in another form: parts of identifiers, singulars...
CREATE VIRTUAL TABLE memory_index USING fts5 (
    title, topic, content, words,
    tokenize = "unicode61 remove_diacritics 2"
);

-- Work that ended and was not looked at yet for memories. `text` has no
-- secrets. It goes when somebody has looked at it, so a core that starts again
-- goes on.
CREATE TABLE memory_jobs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session    TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    plan       TEXT,
    stage      TEXT,
    text       TEXT NOT NULL,
    attempts   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX memory_jobs_project ON memory_jobs (project);
CREATE INDEX memory_jobs_session ON memory_jobs (session);

-- How far a session was read for memories: the `until` of its last job.
ALTER TABLE sessions ADD COLUMN remembered_to TEXT;

-- Counts the changes to the memory of each project: its revision.
CREATE TABLE memory_versions (
    project INTEGER PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
    changes INTEGER NOT NULL
) STRICT;

-- Each time that a session worked on a task.
CREATE TABLE task_runs (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    title      TEXT NOT NULL,
    started_at INTEGER NOT NULL
) STRICT;
CREATE INDEX task_runs_project ON task_runs (project);

-- What was used, in rows that add up. `source` says who told it:
--   otel    a session, by OpenTelemetry
--   status  a session, by its status line: only the cost, and never next to
--           an `otel` of the same run
--   result  an agent, when it ended
--   recall  a model that chose memories
-- A null `cost` is unknown. It is in billionths of a dollar. What it was for
-- can be removed; the use stays.
CREATE TABLE usage (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    source      TEXT NOT NULL,
    project     INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    session     TEXT REFERENCES sessions (id) ON DELETE SET NULL,
    run         INTEGER,
    agent       TEXT REFERENCES agents (id) ON DELETE SET NULL,
    plan        TEXT REFERENCES plans (id) ON DELETE SET NULL,
    stage       TEXT,
    task        INTEGER REFERENCES task_runs (id) ON DELETE SET NULL,
    role        TEXT,
    backend     TEXT NOT NULL,
    model       TEXT,
    at          INTEGER NOT NULL,
    cost        INTEGER,
    input       INTEGER,
    output      INTEGER,
    cache_read  INTEGER,
    cache_write INTEGER
) STRICT;
CREATE INDEX usage_project ON usage (project, at);
CREATE INDEX usage_at ON usage (at);
CREATE INDEX usage_session ON usage (session, run);
CREATE INDEX usage_agent ON usage (agent);
CREATE INDEX usage_plan ON usage (plan);
CREATE INDEX usage_task ON usage (task);

-- The last total in the status line of a session. The next one is counted from
-- there.
ALTER TABLE sessions ADD COLUMN cost_seen INTEGER;
