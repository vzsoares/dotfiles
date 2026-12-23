CREATE TABLE send_log (
    target TEXT NOT NULL,
    at TEXT NOT NULL
);
CREATE INDEX send_log_target ON send_log (target, at);
CREATE TABLE send_retry (
    target TEXT PRIMARY KEY,
    attempts INTEGER NOT NULL,
    first_at TEXT NOT NULL,
    next_at TEXT NOT NULL,
    error TEXT NOT NULL
);
