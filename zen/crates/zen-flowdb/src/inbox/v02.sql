CREATE TABLE decision_briefs (
    session_id TEXT NOT NULL,
    task TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    brief TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL,
    PRIMARY KEY (session_id, task)
);
