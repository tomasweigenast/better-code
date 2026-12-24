-- Words that a memory is searched with and that its text does not have. They
-- are in `words` of the index, and empty for what was saved before.
ALTER TABLE memories ADD COLUMN keywords TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_revisions ADD COLUMN keywords TEXT NOT NULL DEFAULT '';
ALTER TABLE memory_proposals ADD COLUMN keywords TEXT NOT NULL DEFAULT '';
