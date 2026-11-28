ALTER TABLE responsibilities ADD COLUMN declaration_zone TEXT;

UPDATE wake_inbox SET due_ms=CAST(substr(source_key,length(target_task)+2) AS INTEGER)*60000
WHERE due_ms IS NULL AND source_key=target_task||':'||CAST(substr(source_key,length(target_task)+2) AS INTEGER)
  AND EXISTS (SELECT 1 FROM responsibilities r WHERE target_task='responsibility:'||r.id
              AND r.digest_json IS NOT NULL AND r.plan_json IS NULL);

UPDATE responsibilities SET plan_json=json_object(
    'trigger',json_object('kind','cron','expression',cron,'timeZone',json_extract(digest_json,'$.timeZone')),
    'action',json_object('kind','digest','version',1,'config',json_object('sources',json(sources_json),'options',json(digest_json))),
    'delivery',json_object('kind','chat')),next_due_ms=0
WHERE clock_owner='cron' AND plan_json IS NULL AND digest_json IS NOT NULL;

UPDATE responsibilities SET next_due_ms=0 WHERE clock_owner='cron' AND plan_json IS NULL
  AND status!='expired' AND migration_note IS NULL;

DROP INDEX responsibility_due;
CREATE INDEX responsibility_due ON responsibilities(next_due_ms) WHERE status='active';
