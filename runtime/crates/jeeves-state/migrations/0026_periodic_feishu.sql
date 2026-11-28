ALTER TABLE periodic_reminders ADD COLUMN recipient TEXT;
ALTER TABLE periodic_reminders ADD COLUMN send_started INTEGER NOT NULL DEFAULT 0;
ALTER TABLE periodic_reminders ADD COLUMN message_id TEXT;
