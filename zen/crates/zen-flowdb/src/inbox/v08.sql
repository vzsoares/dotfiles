ALTER TABLE prod_actions ADD COLUMN pushed_sha TEXT NOT NULL DEFAULT '';
ALTER TABLE prod_actions ADD COLUMN pushed_at TEXT NOT NULL DEFAULT '';
ALTER TABLE prod_actions ADD COLUMN pushed_by TEXT NOT NULL DEFAULT '';
UPDATE prod_actions SET pushed_at = used_at, pushed_by = 'schema v8' WHERE used_at != '';
