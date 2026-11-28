ALTER TABLE research_evidence RENAME TO research_legacy_evidence;

CREATE TABLE research_run_evidence (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
    state_json TEXT NOT NULL
);
CREATE INDEX research_evidence_by_task ON research_run_evidence(task_id);
ALTER TABLE task_dispatch ADD COLUMN research_parent_run TEXT REFERENCES task_runs(id);

CREATE VIEW research_evidence AS
SELECT e.task_id,e.state_json FROM research_run_evidence e
WHERE e.rowid=(SELECT MAX(r.rowid) FROM research_run_evidence r WHERE r.task_id=e.task_id)
UNION ALL
SELECT h.task_id,h.state_json FROM research_legacy_evidence h
WHERE NOT EXISTS (SELECT 1 FROM research_run_evidence r WHERE r.task_id=h.task_id);
