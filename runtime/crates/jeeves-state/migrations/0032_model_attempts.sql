ALTER TABLE model_requests ADD COLUMN logical_request_id INTEGER REFERENCES model_requests(id);
CREATE INDEX model_requests_logical ON model_requests(logical_request_id);
CREATE TRIGGER model_request_first_target AFTER INSERT ON model_requests
WHEN NEW.logical_request_id IS NULL
BEGIN
    UPDATE model_requests SET logical_request_id=NEW.id WHERE id=NEW.id;
END;

CREATE TABLE model_attempts (
    id INTEGER PRIMARY KEY,
    request_id INTEGER NOT NULL REFERENCES model_requests(id),
    transport_state TEXT NOT NULL DEFAULT 'dispatched' CHECK(transport_state IN ('dispatched','response','network_error')),
    http_status INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    reviewed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX model_attempts_request ON model_attempts(request_id,id);
CREATE TRIGGER model_attempt_usage AFTER UPDATE OF termination ON model_requests
WHEN NEW.input_tokens IS NOT NULL AND NEW.output_tokens IS NOT NULL
BEGIN
    UPDATE model_attempts SET input_tokens=NEW.input_tokens,output_tokens=NEW.output_tokens
    WHERE id=(SELECT MAX(id) FROM model_attempts WHERE request_id=NEW.id)
      AND http_status BETWEEN 200 AND 299;
END;

CREATE TRIGGER model_attempt_budget BEFORE INSERT ON model_attempts
WHEN EXISTS (
    SELECT 1 FROM model_requests current
    JOIN agent_tasks t ON t.id=current.task_id
    JOIN model_requests previous ON previous.task_id=t.id
    JOIN model_attempts attempt ON attempt.request_id=previous.id
    WHERE current.id=NEW.request_id AND json_extract(t.budget_json,'$.tokens') IS NOT NULL
      AND attempt.input_tokens IS NULL AND attempt.reviewed_at IS NULL
)
BEGIN
    SELECT RAISE(ABORT,'Previous model attempt has unknown usage against the task budget. Review before authorizing another request.');
END;
