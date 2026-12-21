INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, context, status, answer_kind, answer_text, created_at, updated_at, answered_at, delivery, delivery_error, rev) VALUES
 ('12.1','12',1,0,'gone1','spec-old','Which way?','','answered','text','left','2026-12-01T10:00:00+00:00','2026-12-01T11:00:00+00:00','2026-12-01T11:00:00+00:00','failed','session gone1 is gone (dead, archived or missing)',2),
 ('13.1','13',1,0,'s9','spec-s9','Both?','','answered','text','yes','2026-12-01T10:00:00+00:00','2026-12-01T11:55:00+00:00','2026-12-01T11:55:00+00:00','waiting','session s9 is down',2),
 ('14.1','14',1,0,'s1','spec-s1','First?','','answered','text','ok','2026-12-01T10:00:00+00:00','2026-12-01T11:00:00+00:00','2026-12-01T11:00:00+00:00','held','',2),
 ('14.2','14',2,0,'s1','spec-s1','Second?','','open','','','2026-12-01T10:05:00+00:00','2026-12-01T10:05:00+00:00','','none','',1);
INSERT INTO notes (id, session_id, session_name, title, created_at, read_at, reply, replied_at, claimed_at, delivery, delivery_error) VALUES
 (1,'s8','report-s8','Weekly numbers','2026-12-01T10:30:00+00:00','','sounds good','2026-12-01T10:40:00+00:00','2026-12-01T10:40:00+00:00','failed','send refused');
INSERT INTO note_replies (note_id, text, replied_at) VALUES (1,'sounds good','2026-12-01T10:40:00+00:00');
INSERT INTO chats (id, text, sent_at, status, error) VALUES (1,'are you up?','2026-12-01T11:58:00+00:00','waiting','no live session named chief');
