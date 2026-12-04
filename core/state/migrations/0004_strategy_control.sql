-- Strategy metadata extends the shared run, checkpoint, and operation ledgers.
CREATE TABLE strategy_control (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    binding TEXT NOT NULL,
    gate TEXT NOT NULL DEFAULT 'null'
);
ALTER TABLE tool_operations ADD COLUMN strategy_observation TEXT;
