ALTER TABLE turn_checkpoints ADD COLUMN start_input_json TEXT;
ALTER TABLE model_requests ADD COLUMN retry_authorized_at TEXT;
