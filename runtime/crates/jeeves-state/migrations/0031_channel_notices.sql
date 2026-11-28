ALTER TABLE task_sources ADD COLUMN account_id TEXT;

CREATE TABLE channel_notices (
    id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
    task_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    reason TEXT,
    claimed_at TEXT,
    remote_id TEXT
);
CREATE INDEX pending_channel_notices ON channel_notices(account_id) WHERE claimed_at IS NULL;

CREATE TRIGGER queue_origin_notice AFTER UPDATE OF status ON agent_tasks
WHEN NEW.status <> OLD.status AND NEW.status IN ('done','failed','cancelled','needs_attention')
BEGIN
    INSERT INTO channel_notices(task_id,account_id,chat_id,message_id,status,title,reason)
    SELECT NEW.id,s.account_id,s.chat_id,s.message_id,NEW.status,NEW.title,NEW.last_stop_reason
    FROM task_sources s WHERE s.task_id=NEW.id AND s.channel='lark' AND length(s.account_id)>0;
END;
