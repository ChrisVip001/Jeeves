CREATE TABLE periodic_reminders (
    wake_key TEXT PRIMARY KEY REFERENCES responsibility_runs(wake_key),
    text TEXT NOT NULL,
    deadline_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    checkpoint TEXT
);

CREATE VIEW authorized_periodic_reminders AS
SELECT p.wake_key FROM periodic_reminders p
JOIN wake_inbox w ON w.source_key=p.wake_key
JOIN responsibility_runs a ON a.wake_key=w.source_key
JOIN responsibilities r ON r.id=a.responsibility_id
WHERE a.status='preparing' AND w.state='pending' AND r.status='active'
AND r.revision=w.responsibility_revision
AND min(p.deadline_ms,r.expires_ms)>unixepoch('subsec')*1000;
