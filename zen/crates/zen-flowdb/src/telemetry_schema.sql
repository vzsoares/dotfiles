-- The Go zen-telemetry's schema (scripts/telemetry db.go + usage.go).
CREATE TABLE IF NOT EXISTS telemetry_meta (
	key   TEXT PRIMARY KEY,
	value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS tool_calls (
	id              INTEGER PRIMARY KEY,
	session_id      TEXT NOT NULL,
	tool_use_id     TEXT NOT NULL,
	am_session      TEXT NOT NULL DEFAULT '',
	agent_id        TEXT NOT NULL DEFAULT '',
	agent_type      TEXT NOT NULL DEFAULT '',
	prompt_id       TEXT NOT NULL DEFAULT '',
	host            TEXT NOT NULL DEFAULT '',
	cwd             TEXT NOT NULL DEFAULT '',
	effort          TEXT NOT NULL DEFAULT '',
	permission_mode TEXT NOT NULL DEFAULT '',
	ts              TEXT NOT NULL,
	duration_ms     INTEGER,
	tool            TEXT NOT NULL,
	mcp_server      TEXT NOT NULL DEFAULT '',
	exe             TEXT NOT NULL DEFAULT '',
	exes            TEXT NOT NULL DEFAULT '',
	input           TEXT NOT NULL DEFAULT '',
	ok              INTEGER NOT NULL,
	exit_code       INTEGER,
	error           TEXT NOT NULL DEFAULT '',
	interrupted     INTEGER NOT NULL DEFAULT 0,
	timed_out       INTEGER NOT NULL DEFAULT 0,
	background      INTEGER NOT NULL DEFAULT 0,
	out_bytes       INTEGER NOT NULL DEFAULT 0,
	in_bytes        INTEGER NOT NULL DEFAULT 0,
	source          TEXT NOT NULL,
	UNIQUE (session_id, tool_use_id)
);
CREATE INDEX IF NOT EXISTS tool_calls_ts ON tool_calls (ts);
CREATE INDEX IF NOT EXISTS tool_calls_session_ts ON tool_calls (session_id, ts);
CREATE TABLE IF NOT EXISTS tool_sessions (
	session_id TEXT PRIMARY KEY,
	am_session TEXT NOT NULL DEFAULT '',
	name       TEXT NOT NULL DEFAULT '',
	grp        TEXT NOT NULL DEFAULT '',
	role       TEXT NOT NULL DEFAULT '',
	model      TEXT NOT NULL DEFAULT '',
	repo       TEXT NOT NULL DEFAULT '',
	updated    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS telemetry_weeks (
	week    TEXT PRIMARY KEY,
	done_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS telemetry_filed (
	week     TEXT NOT NULL,
	sink_key TEXT NOT NULL,
	task_id  TEXT NOT NULL,
	filed_at TEXT NOT NULL,
	PRIMARY KEY (week, sink_key)
);
CREATE TABLE IF NOT EXISTS telemetry_entries (
	sink_key  TEXT PRIMARY KEY,
	added_at  TEXT NOT NULL,
	closed_at TEXT NOT NULL DEFAULT ''
);
INSERT OR IGNORE INTO telemetry_meta (key, value) VALUES ('schema_version', '1');
CREATE TABLE IF NOT EXISTS tool_usage (
	session_id         TEXT NOT NULL,
	agent_id           TEXT NOT NULL DEFAULT '',
	agent_type         TEXT NOT NULL DEFAULT '',
	model              TEXT NOT NULL,
	day                TEXT NOT NULL,
	messages           INTEGER NOT NULL,
	input_tokens       INTEGER NOT NULL,
	output_tokens      INTEGER NOT NULL,
	cache_read_tokens  INTEGER NOT NULL,
	cache_write_tokens INTEGER NOT NULL,
	PRIMARY KEY (session_id, agent_id, model, day)
);
CREATE INDEX IF NOT EXISTS tool_usage_day ON tool_usage (day);
