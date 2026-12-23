ALTER TABLE notes ADD COLUMN claimed_at TEXT NOT NULL DEFAULT '';
UPDATE notes SET claimed_at = replied_at WHERE reply != '';
