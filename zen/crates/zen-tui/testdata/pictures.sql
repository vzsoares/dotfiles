INSERT INTO decision_briefs (session_id, task, title, brief, updated_at) VALUES
 ('s1','570','Zen board','Briefs live in the db today and are read by every panel once a poll. The board has them too.','2026-12-01T08:00:00+00:00'),
 ('s1','843','Phone cockpit setup','Reach the cockpit from the phone over SSH.','2026-12-01T09:00:00+00:00'),
 ('s2','680','Ship it','','2026-12-01T09:00:00+00:00');
INSERT INTO decisions (id, task, seq, gate, session_id, session_name, question, body, context, rec, kind, created_at, updated_at, rev) VALUES
 ('570.1','570',1,0,'s1','spec-s1','Where do **briefs** live?','','Both options keep the panel fast. The db is `WAL` and has one writer at a time, and files need their own locks to be safe when two panels run.','b','','2026-12-01T10:00:00+00:00','2026-12-01T10:00:00+00:00',1),
 ('570.2','570',2,0,'s1','spec-s1','Which cache?','','','a','','2026-12-01T10:01:00+00:00','2026-12-01T10:01:00+00:00',1),
 ('570.g','570',1,1,'s1','spec-s1','Go ahead with the spec?','','','','','2026-12-01T10:02:00+00:00','2026-12-01T10:02:00+00:00',1),
 ('680.1','680',1,0,'s2','spec-s2','release dotfiles prod@0123456789ab?','','Tests pass.','a','','2026-12-01T11:00:00+00:00','2026-12-01T11:00:00+00:00',1),
 ('680.2','680',2,0,'s2','spec-s2','run in core: just migrate --env prod?','','','a','','2026-12-01T11:01:00+00:00','2026-12-01T11:01:00+00:00',1),
 ('929.1','929',1,0,'s3','spec-s3','Turn on the key in the console?','1. Open the console' || char(10) || '2. Run:' || char(10) || char(10) || '```' || char(10) || 'just enable --key main' || char(10) || '```','','a','manual','2026-12-01T11:30:00+00:00','2026-12-01T11:30:00+00:00',1),
 ('926.1','926',1,0,'s4','spec-s4','Run the deploy steps now?','Two commands:' || char(10) || char(10) || '```sh' || char(10) || 'just build' || char(10) || '```' || char(10) || char(10) || 'then' || char(10) || char(10) || '```sh' || char(10) || 'just deploy' || char(10) || '```','','','agent-runs','2026-12-01T11:40:00+00:00','2026-12-01T11:40:00+00:00',1),
 ('843.1','843',1,0,'s1','spec-s1','Keep the old key?','','','','','2026-11-30T10:00:00+00:00','2026-11-30T11:00:00+00:00',3);
UPDATE decisions SET status='answered', answer_kind='pick', answer_option='a', answered_at='2026-11-30T11:00:00+00:00', delivery='sent' WHERE id='843.1';
INSERT INTO decision_options (decision_id, letter, text) VALUES
 ('570.1','a','a file per task, written next to the db and removed when the task closes'),
 ('570.1','b','keep them in the db'),
 ('570.2','a','sqlite'),('570.2','b','redis'),('570.2','c','none'),
 ('680.1','a','Approve'),('680.1','b','Hold'),
 ('680.2','a','Approve'),('680.2','b','Hold'),
 ('929.1','a','Done'),('929.1','b','Later'),
 ('926.1','a','Run'),('926.1','b','Hold'),
 ('843.1','a','Yes'),('843.1','b','No');
INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) VALUES
 ('680.1','release','dotfiles','prod','0123456789abcdef0123456789abcdef01234567',''),
 ('680.2','run','core','','','just migrate --env prod');
INSERT INTO notes (id, task, session_id, session_name, title, body, created_at, read_at) VALUES
 (1,'843','c1','chief','Phone step 1','Set up step 1.','2026-11-30T12:00:00+00:00','2026-12-01T06:00:00+00:00'),
 (2,'843','c1','chief','Phone step 2','Set up `step 2`:' || char(10) || char(10) || '- install the app' || char(10) || '- scan the code' || char(10) || char(10) || '## Then' || char(10) || 'log in.','2026-12-01T09:30:00+00:00',''),
 (3,'','c1','chief','Swept 6 finished agents','Kept 5.','2026-12-01T11:50:00+00:00',''),
 (4,'','c1','chief','Nightly report is ready','All green.','2026-12-01T07:00:00+00:00','2026-12-01T08:00:00+00:00');
UPDATE notes SET reply='done, **thanks**', replied_at='2026-11-30T13:00:00+00:00', delivery='sent' WHERE id=1;
INSERT INTO note_replies (note_id, text, replied_at) VALUES (1,'done, **thanks**','2026-11-30T13:00:00+00:00');
INSERT INTO chats (id, task, text, sent_at, message_id, status) VALUES
 (1,'843','How far is it?','2026-12-01T09:45:00+00:00','41','delivered');
INSERT INTO task_projects (task, project, checked_at) VALUES
 ('570','Fakeproj','2026-12-01T11:00:00+00:00'),('843','Otherproj','2026-12-01T11:00:00+00:00'),
 ('680','','2026-12-01T11:00:00+00:00'),('929','','2026-12-01T11:00:00+00:00'),('926','','2026-12-01T11:00:00+00:00');
INSERT INTO delivery_log (id, kind, source, source_id, sender, recipient_id, recipient_name, body, reason, sent_at, first_seen, last_seen, state, resolution, closed_at) VALUES
 (1,'lost','am_inbox','90','chief','s1','spec-s1','Please rebase and send the range again.','dropped; not in its transcripts','2026-12-01T10:10:00+00:00','2026-12-01T10:11:00+00:00','2026-12-01T10:11:00+00:00','open','',''),
 (2,'refused','telemetry','91','spec-s2','','','','send_session failed: too long','2026-12-01T10:20:00+00:00','2026-12-01T10:21:00+00:00','2026-12-01T10:21:00+00:00','open','',''),
 (3,'false_drop','am_inbox','92','chief','s2','spec-s2','','marked dropped','2026-12-01T09:20:00+00:00','2026-12-01T09:21:00+00:00','2026-12-01T09:21:00+00:00','resolved','auto','2026-12-01T09:21:00+00:00');
INSERT INTO attachments (owner, kind, name, path, bytes, created_at) VALUES
 ('d570.1','image','before.png','/nonexistent/before.png',3,'2026-12-01T10:00:00+00:00'),
 ('d570.1','image','after.png','/nonexistent/after.png',3,'2026-12-01T10:00:00+00:00'),
 ('n2','image','phone.png','/nonexistent/phone.png',3,'2026-12-01T09:30:00+00:00'),
 ('n3','image','agents.png','/nonexistent/agents.png',3,'2026-12-01T11:50:00+00:00');
UPDATE notes SET body='Kept 5.' || char(10) || char(10) || '```mermaid' || char(10) || 'graph TD' || char(10) || ' A-->B' || char(10) || '```' WHERE id=3;
