-- The version of better-code that the work was done with. Null is for what was
-- written before this column.
ALTER TABLE usage ADD COLUMN version TEXT;

-- The checks that ended, for the report of what they found.
CREATE INDEX events_checks ON events (at) WHERE kind = 'flow.check';
