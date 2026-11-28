CREATE VIEW unreviewed_task_usage AS
SELECT r.task_id, a.id AS attempt_id
FROM model_attempts a
JOIN model_requests r ON r.id=a.request_id
JOIN agent_tasks t ON t.id=r.task_id
WHERE a.input_tokens IS NULL AND a.reviewed_at IS NULL
  AND json_extract(t.budget_json,'$.tokens') IS NOT NULL;

DROP TRIGGER model_attempt_budget;
CREATE TRIGGER model_attempt_budget BEFORE INSERT ON model_attempts
WHEN EXISTS (
    SELECT 1 FROM model_requests r JOIN unreviewed_task_usage u ON u.task_id=r.task_id
    WHERE r.id=NEW.request_id
)
BEGIN
    SELECT RAISE(ABORT,'Previous model attempt has unknown usage against the task budget. Review before authorizing another request.');
END;
