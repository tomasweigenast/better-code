-- Whether a session asked for the agent, and is told when it ends: "no", "yes"
-- or "notify".
ALTER TABLE agents ADD COLUMN delegated TEXT NOT NULL DEFAULT 'no';

-- What a session and the agents that it delegated to say to each other. `kind`
-- is "text", or what better-code says of the agent: "end" or "stalled".
CREATE TABLE messages (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    agent    TEXT NOT NULL REFERENCES agents (id) ON DELETE CASCADE,
    session  TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    to_agent INTEGER NOT NULL,
    kind     TEXT NOT NULL,
    text     TEXT NOT NULL,
    at       INTEGER NOT NULL,
    read     INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX messages_agent ON messages (agent);
CREATE INDEX messages_session ON messages (session);
CREATE INDEX messages_unread ON messages (read) WHERE read = 0;
