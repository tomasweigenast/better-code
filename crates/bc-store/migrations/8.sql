-- The memory that took its place, when the user said so.
ALTER TABLE memories ADD COLUMN replaced_by INTEGER REFERENCES memories (id) ON DELETE SET NULL;
CREATE INDEX memories_replaced_by ON memories (replaced_by);
-- When its files were noted. Null is for one that was just written, or was
-- there before this column: the core notes them.
ALTER TABLE memories ADD COLUMN files_at INTEGER;
-- Since when its uses are counted. Null is for since it was created.
ALTER TABLE memories ADD COLUMN uses_since INTEGER;
UPDATE memories SET uses_since = unixepoch() * 1000;

-- The files that a memory names, as they were when it was last taken for true.
CREATE TABLE memory_files (
    memory INTEGER NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    folder INTEGER NOT NULL REFERENCES project_folders (id) ON DELETE CASCADE,
    path   TEXT NOT NULL,
    hash   TEXT NOT NULL,
    PRIMARY KEY (memory, folder, path)
) STRICT, WITHOUT ROWID;
CREATE INDEX memory_files_folder ON memory_files (folder);

-- When a memory was given to an agent or a session (`shown`), or somebody
-- opened it (`opened`).
CREATE TABLE memory_uses (
    memory INTEGER NOT NULL REFERENCES memories (id) ON DELETE CASCADE,
    at     INTEGER NOT NULL,
    how    TEXT NOT NULL
) STRICT;
CREATE INDEX memory_uses_memory ON memory_uses (memory, at);
