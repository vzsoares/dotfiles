CREATE TABLE note_grants (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    task TEXT NOT NULL DEFAULT '',
    issued_by TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    used_at TEXT NOT NULL DEFAULT '',
    note_id INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX note_grants_session ON note_grants (session_id, used_at);
