INSERT INTO decision_briefs (session_id, task, title, brief, updated_at) VALUES
 ('s1','570','Zen board','','2026-12-01T09:00:00+00:00'),
 ('s2','680','Ship it','','2026-12-01T09:00:00+00:00');
INSERT INTO decisions (id, task, seq, session_id, session_name, question, context, rec, status, replaced_by, created_at, updated_at, answered_at, rev) VALUES
 ('570.1','570',1,'s1','spec-s1','push dotfiles master@fedcba987654?','Board fix, tests pass.','a','withdrawn','680.1','2026-12-01T10:00:00+00:00','2026-12-01T11:00:00+00:00','2026-12-01T11:00:00+00:00',1),
 ('680.1','680',1,'s2','spec-s2','push dotfiles master@0123456789ab?','Replaces 570.1 (#570)' || char(10) || 'Tests pass.','a','open','','2026-12-01T11:00:00+00:00','2026-12-01T11:00:00+00:00','',0);
INSERT INTO decision_options (decision_id, letter, text) VALUES
 ('570.1','a','Approve'),('570.1','b','Hold'),
 ('680.1','a','Approve'),('680.1','b','Hold');
INSERT INTO prod_actions (decision_id, action, repo, branch, sha, cmd) VALUES
 ('570.1','push','dotfiles','master','fedcba9876543210fedcba9876543210fedcba98',''),
 ('680.1','push','dotfiles','master','0123456789abcdef0123456789abcdef01234567','');
