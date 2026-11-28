ALTER TABLE task_amendments ADD COLUMN run_id TEXT REFERENCES task_runs(id);
CREATE INDEX task_amendments_run ON task_amendments(run_id) WHERE run_id IS NOT NULL;
ALTER TABLE agent_tasks ADD COLUMN evidence_reads TEXT;

UPDATE task_amendments AS a
SET run_id = (
    SELECT r.id FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id
    WHERE t.id=a.task_id AND r.executor='react' AND t.current_turn_id=coalesce(r.turn_id,r.id)
)
WHERE a.revision IS NULL AND (SELECT count(*) FROM task_runs r WHERE r.task_id=a.task_id)=1;
