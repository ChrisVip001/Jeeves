ALTER TABLE periodic_reminders RENAME TO periodic_runs;
ALTER TABLE periodic_runs RENAME COLUMN text TO input;
ALTER TABLE periodic_runs ADD COLUMN action_kind TEXT NOT NULL DEFAULT 'reminder';
DROP VIEW authorized_periodic_reminders;
CREATE VIEW authorized_periodic_runs AS
SELECT p.wake_key FROM periodic_runs p
JOIN wake_inbox w ON w.source_key=p.wake_key
JOIN responsibility_runs a ON a.wake_key=w.source_key
JOIN responsibilities r ON r.id=a.responsibility_id
WHERE a.status='preparing' AND w.state='pending' AND r.status='active'
AND r.revision=w.responsibility_revision
AND min(p.deadline_ms,r.expires_ms)>unixepoch('subsec')*1000;
