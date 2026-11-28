CREATE TABLE trigger_executions (
    wake_key TEXT PRIMARY KEY REFERENCES wake_inbox(source_key),
    kind TEXT NOT NULL CHECK(kind IN ('cron','action')),
    input TEXT NOT NULL,
    phase TEXT NOT NULL DEFAULT 'ready' CHECK(phase IN ('ready','leased','executing','prepared','settled')),
    generation INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER NOT NULL DEFAULT 0,
    started_ms INTEGER,
    result TEXT,
    completed_reply TEXT
);
CREATE INDEX trigger_execution_queue ON trigger_executions(kind,phase,lease_until);
CREATE TABLE schedule_skips (
    name TEXT NOT NULL,
    minute TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY(name,minute,reason)
);
