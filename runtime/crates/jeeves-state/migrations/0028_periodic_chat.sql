ALTER TABLE periodic_runs ADD COLUMN delivery_kind TEXT NOT NULL DEFAULT 'draft'
    CHECK (delivery_kind IN ('draft','chat','feishu'));
UPDATE periodic_runs SET delivery_kind='feishu' WHERE recipient IS NOT NULL;
ALTER TABLE periodic_runs ADD COLUMN chat_message_id INTEGER;
