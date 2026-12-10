-- M9: items and locations can be deleted. An operation that lost some of its lines or
-- unit changes to a delete records when, and can no longer be undone.
ALTER TABLE operation ADD COLUMN pruned_at TEXT;
