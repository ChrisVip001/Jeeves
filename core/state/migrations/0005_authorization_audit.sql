-- Ledger of authorization decisions before dispatch. Resources are digests of the requested arguments.
CREATE TABLE authorization_decisions (
    id INTEGER PRIMARY KEY,
    subject TEXT NOT NULL,
    run_id TEXT,
    action TEXT NOT NULL,
    resource_digest TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('allow', 'deny', 'approval')),
    recorded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX authorization_run ON authorization_decisions(run_id, id);
