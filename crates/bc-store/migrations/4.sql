-- `state` is JSON with all of the plan, and it is everything needed to go on
-- after a restart. `source` is its plan.yml as it was submitted.
CREATE TABLE plans (
    id         TEXT PRIMARY KEY,
    project    INTEGER NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
    source     TEXT NOT NULL,
    state      TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    saved_at   INTEGER NOT NULL
) STRICT;
CREATE INDEX plans_project ON plans (project);

-- The plan that each one works for. Without a stage, the end of the plan.
ALTER TABLE sessions ADD COLUMN plan TEXT REFERENCES plans (id) ON DELETE SET NULL;
ALTER TABLE sessions ADD COLUMN stage TEXT;
CREATE INDEX sessions_plan ON sessions (plan);
ALTER TABLE agents ADD COLUMN plan TEXT REFERENCES plans (id) ON DELETE SET NULL;
ALTER TABLE agents ADD COLUMN stage TEXT;
CREATE INDEX agents_plan ON agents (plan);

-- Stages have flows too, and those outlive the session that does the stage:
-- `session` is only for the flows that belong to one.
ALTER TABLE flows RENAME TO old_flows;
CREATE TABLE flows (
    id       TEXT PRIMARY KEY,
    session  TEXT REFERENCES sessions (id) ON DELETE CASCADE,
    plan     TEXT REFERENCES plans (id) ON DELETE CASCADE,
    state    TEXT NOT NULL,
    saved_at INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
INSERT INTO flows (id, session, state, saved_at)
    SELECT session, session, json_set(state, '$.machine.flow.id', session), saved_at FROM old_flows;
DROP TABLE old_flows;
CREATE INDEX flows_session ON flows (session);
CREATE INDEX flows_plan ON flows (plan);
