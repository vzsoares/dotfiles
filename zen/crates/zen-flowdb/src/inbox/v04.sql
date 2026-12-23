CREATE TABLE decision_drafts (
    decision_id TEXT PRIMARY KEY REFERENCES decisions(id),
    kind TEXT NOT NULL,
    option TEXT NOT NULL DEFAULT '',
    text TEXT NOT NULL DEFAULT '',
    rev INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);
