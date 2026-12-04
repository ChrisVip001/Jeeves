-- Run-scoped operation lookups (unresolved intents, fetch records, observed reads) run inside
-- BEGIN IMMEDIATE transactions; without an index each one scans every operation ever recorded.
CREATE INDEX IF NOT EXISTS tool_operations_run ON tool_operations(run_id, status);
-- The heartbeat resolves the task a turn carries by current_turn_id.
CREATE INDEX IF NOT EXISTS agent_tasks_current_turn ON agent_tasks(current_turn_id) WHERE current_turn_id IS NOT NULL;
