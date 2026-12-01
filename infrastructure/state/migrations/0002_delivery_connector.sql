-- The dedicated `feishu` delivery kind is now an ordinary connector delivery.
-- Rewrite stored plans so they keep deserializing after the variant is removed.
UPDATE responsibilities
SET plan_json = json_set(
    plan_json,
    '$.delivery',
    json_object(
        'kind', 'connector',
        'connector', 'feishu',
        'recipient', json_extract(plan_json, '$.delivery.recipient')
    )
)
WHERE plan_json IS NOT NULL
  AND json_extract(plan_json, '$.delivery.kind') = 'feishu';
