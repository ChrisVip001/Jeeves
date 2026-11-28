CREATE VIEW received_periodic_runs AS
SELECT p.wake_key FROM periodic_runs p JOIN responsibility_runs r USING(wake_key)
WHERE r.status IN ('draft','confirmed') AND
    CASE WHEN json_valid(p.checkpoint)
        THEN json_type(p.checkpoint,'$.phase.Delivered.id')='text'
         AND length(json_extract(p.checkpoint,'$.phase.Delivered.id')) > 0
         AND json_extract(p.checkpoint,'$.phase.Delivered.operation')=json_extract(p.checkpoint,'$.operation.id')
         AND json_extract(p.checkpoint,'$.phase.Delivered.digest')=json_extract(p.checkpoint,'$.reviews[#-1].digest')
         AND json_extract(p.checkpoint,'$.reviews[#-1].allowed')=1
    END;

UPDATE wake_inbox SET state='delivered'
WHERE state='reconcile' AND source_key IN (SELECT wake_key FROM received_periodic_runs);
