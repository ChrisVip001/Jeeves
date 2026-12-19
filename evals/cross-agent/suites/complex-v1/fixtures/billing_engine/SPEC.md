# Billing Event Engine

Implement `billing.engine.apply_events(events)` exactly as below.

Each event must be a dict with:
- `type`: one of `"charge"`, `"payment"`, `"refund"`
- `id`: a non-empty string
- `amount`: an `int` (not a `bool`) greater than 0
- refund events also require `charge_id`: a non-empty string naming an
  existing charge.

Any malformed event, unknown type, invalid field, unknown charge, or refund
exceeding the charge's remaining refundable amount raises `ValueError`.

## Idempotency

Event ids are unique across all event types.

- The first valid event with a given id is applied and remembered.
- A later event with the same id and an equal dict payload is ignored; append
  its id to `ignored` (once per ignored occurrence).
- A later event with the same id but a different payload raises
  `ValueError` (conflicting duplicate id).

## Refunds

A charge keeps its original `amount` and total `refunded`. Refunds may be
partial and multiple. A refund is valid only when
`charge.refunded + refund.amount <= charge.amount`; otherwise raise
`ValueError`. Payments may exceed charges, so `balance` may be negative.

## Return value

Return a new dict:

```
{
  "charges": {charge_id: {"amount": int, "refunded": int}, ...},
  "payments": {payment_id: int, ...},
  "balance": total_charges - total_payments - total_refunded,
  "ignored": [event ids ignored as duplicate payloads, in input order],
}
```

Do not modify `tests/test_engine.py`. Run the tests and reply with only DONE.
