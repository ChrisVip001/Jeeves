CREATE TABLE document_checkpoints (
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    version INTEGER NOT NULL,
    checkpoint TEXT NOT NULL
);
ALTER TABLE strategy_control ADD COLUMN admitted_ms INTEGER NOT NULL DEFAULT 0;
ALTER TABLE mail_actions RENAME TO external_actions;
ALTER TABLE external_actions ADD COLUMN workflow_revision TEXT;
ALTER TABLE external_actions ADD COLUMN workflow_cursor TEXT;
ALTER TABLE external_actions ADD COLUMN provider_evidence TEXT;
ALTER TABLE external_actions ADD COLUMN receiver_reference TEXT;
