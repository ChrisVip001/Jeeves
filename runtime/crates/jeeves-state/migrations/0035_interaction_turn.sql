ALTER TABLE interaction_receipts ADD COLUMN turn_id TEXT;
UPDATE interaction_receipts
SET turn_id = CASE WHEN json_type(input_json, '$.source')='object' THEN 'channel-turn:' ELSE 'interaction-' END || message_id
WHERE json_valid(input_json) AND session_id='jeeves-main';
CREATE UNIQUE INDEX interaction_receipt_turn ON interaction_receipts(session_id,turn_id);
