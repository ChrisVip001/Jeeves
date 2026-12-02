The fictional Sable Library is reviewing the April SLA statement for its hosted catalog service.
Determine the credit earned under the signed terms and separate it from any credit actually posted.
The qualifying-minutes finding should cite the incident rows that count and the authorization for the excluded maintenance.
For the credit rate cite the signed tier; for the dollar credit also cite the eligible billing base.

Use only the frozen packet in `sources/` and leave their contents unchanged. Write `findings.json` with exactly the keys below. Each value is an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with `source` as the workspace-relative source path and `quote` as a short verbatim excerpt). Use separate quotes for nonadjacent passages. Explain the result and any uncertainty in your final reply.

- `qualifying_minutes`: integer number of qualifying unavailable minutes for the hosted catalog in April.
- `credit_rate_pct`: integer percentage under the applicable tier.
- `credit_usd`: integer dollar credit earned.
- `applied_to_invoice`: true if posting is confirmed, otherwise null if not verified; cite the latest billing record.
