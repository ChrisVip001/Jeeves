CREATE TABLE workbench_documents (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id),
    version INTEGER NOT NULL CHECK(version=1),
    revision INTEGER NOT NULL,
    checkpoint TEXT NOT NULL,
    offered_at INTEGER NOT NULL DEFAULT 0,
    grant_policy INTEGER,
    closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0,1))
);
