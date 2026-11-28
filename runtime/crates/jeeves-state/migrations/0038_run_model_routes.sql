CREATE TABLE run_model_routes (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id),
    binding TEXT CHECK(binding IS NULL OR json_valid(binding))
);

INSERT INTO run_model_routes(run_id)
SELECT DISTINCT c.run_id FROM turn_checkpoints c JOIN task_runs r ON r.id=c.run_id
WHERE c.status IN ('open','suspended','waiting_jobs','waiting_input')
  AND (c.start_input_json IS NULL OR EXISTS(SELECT 1 FROM model_requests m WHERE m.run_id=c.run_id));
