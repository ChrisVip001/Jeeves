ALTER TABLE periodic_runs ADD COLUMN generate_report INTEGER NOT NULL DEFAULT 0
    CHECK(generate_report IN (0,1));
UPDATE periodic_runs SET generate_report=1 WHERE action_kind='verifiedSummary';
ALTER TABLE periodic_runs DROP COLUMN action_kind;
