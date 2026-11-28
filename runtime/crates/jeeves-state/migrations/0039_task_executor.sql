ALTER TABLE task_runs ADD COLUMN executor TEXT NOT NULL DEFAULT 'react'
    CHECK(executor IN ('react','reviewed_document'));

UPDATE task_runs SET executor='reviewed_document'
WHERE id='document:'||task_id AND turn_id=id
  AND EXISTS(SELECT 1 FROM workbench_documents d WHERE d.task_id=task_runs.task_id);

CREATE VIEW active_document_runs AS
SELECT r.id,r.task_id,r.turn_id FROM task_runs r
WHERE r.executor='reviewed_document' AND r.status IN ('running','waiting','suspended')
  AND r.id=(SELECT latest.id FROM task_runs latest WHERE latest.task_id=r.task_id
            ORDER BY latest.started_at DESC,latest.rowid DESC LIMIT 1);

CREATE TRIGGER immutable_task_executor BEFORE UPDATE OF executor ON task_runs
WHEN NEW.executor<>OLD.executor BEGIN SELECT RAISE(ABORT,'Task run executor is immutable'); END;

CREATE TRIGGER check_checkpoint_executor BEFORE INSERT ON turn_checkpoints
WHEN EXISTS (SELECT 1 FROM task_runs WHERE executor='reviewed_document'
             AND (id=NEW.run_id OR turn_id=NEW.turn_id))
BEGIN SELECT RAISE(ABORT,'Turn checkpoint belongs to a different executor'); END;

CREATE TRIGGER check_checkpoint_rebinding BEFORE UPDATE OF run_id,turn_id ON turn_checkpoints
WHEN EXISTS (SELECT 1 FROM task_runs WHERE executor='reviewed_document'
             AND (id=NEW.run_id OR turn_id=NEW.turn_id))
BEGIN SELECT RAISE(ABORT,'Turn checkpoint belongs to a different executor'); END;
