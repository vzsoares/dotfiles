CREATE TABLE task_projects (
    task TEXT PRIMARY KEY,
    project TEXT NOT NULL DEFAULT '',
    checked_at TEXT NOT NULL
);
