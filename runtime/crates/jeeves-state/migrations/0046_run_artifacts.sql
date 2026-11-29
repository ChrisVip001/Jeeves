CREATE TABLE task_run_artifacts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    path TEXT NOT NULL,
    bytes INTEGER NOT NULL DEFAULT 0,
    written_text TEXT,
    at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(run_id, path)
);
CREATE INDEX task_run_artifacts_by_task ON task_run_artifacts(task_id, id DESC);
INSERT OR IGNORE INTO task_run_artifacts(task_id, run_id, path, bytes, written_text, at)
SELECT task_id, run_id, path, bytes, written_text, at
FROM task_artifacts
WHERE run_id IS NOT NULL;
