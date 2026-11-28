ALTER TABLE responsibility_event_positions ADD COLUMN disposition TEXT;
ALTER TABLE responsibility_event_positions ADD COLUMN duplicates INTEGER NOT NULL DEFAULT 0;
