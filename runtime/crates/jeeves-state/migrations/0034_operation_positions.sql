ALTER TABLE tool_operations RENAME COLUMN tool_use_id TO execution_key;
ALTER TABLE tool_operations ADD COLUMN tool_use_id TEXT NOT NULL DEFAULT '';
UPDATE tool_operations SET tool_use_id=execution_key, execution_key=CAST(execution_key AS BLOB);
UPDATE tool_operations SET execution_key='legacy:' || tool_use_id;
CREATE INDEX tool_operations_wire ON tool_operations(turn_id,round_id,tool_use_id,status);
ALTER TABLE turn_checkpoints ADD COLUMN operation_step INTEGER NOT NULL DEFAULT 0;
