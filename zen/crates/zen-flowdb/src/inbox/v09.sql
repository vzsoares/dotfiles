CREATE TABLE note_replies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    note_id INTEGER NOT NULL,
    text TEXT NOT NULL,
    replied_at TEXT NOT NULL
);
CREATE INDEX note_replies_note ON note_replies (note_id, id);
INSERT INTO note_replies (note_id, text, replied_at)
    SELECT id, reply, replied_at FROM notes WHERE reply != '' ORDER BY id;
