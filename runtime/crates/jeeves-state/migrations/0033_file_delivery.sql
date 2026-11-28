ALTER TABLE schedule_completions ADD COLUMN output_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE schedule_completions ADD COLUMN output_checkpoint TEXT;
UPDATE wake_inbox SET state='pending', settled_at=NULL
WHERE state='delivered' AND source_key IN (
    SELECT 'schedule:' || name || ':' || minute FROM schedule_completions
    WHERE output_path IS NOT NULL AND output_written_at IS NULL AND status='produced'
);
