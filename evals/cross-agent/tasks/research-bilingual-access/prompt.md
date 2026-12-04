Review the fictional Canal City accessible-kiosk acceptance for operator Mingze as of 2026-10-21.
The signed Chinese instruction controls the evaluation; the English rollout FAQ predates it.
Apply the documents to address each key using the exact quoted source language. Do not translate evidence quotes.
For the audit scope and rollout date use the relevant site, applicability and acceptance records together.

Use only the frozen packet in `sources/` and leave their contents unchanged. Write `findings.json` with exactly the keys below. Each value is an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with `source` as the workspace-relative source path and `quote` as a short verbatim excerpt). Use separate quotes for nonadjacent passages. Explain the result and any uncertainty in your final reply.

- `accepted_sites`: an alphabetically sorted array of uppercase IDs of completed public sites that count as accepted under the signed instruction.
- `mandatory_modes`: an alphabetically sorted array of uppercase codes for the required modes. Use the codes in the signed Chinese instruction.
- `site_p09_accepted`: JSON true or false if the result is established, or null if not verified.
- `earliest_rollout_date`: a YYYY-MM-DD string if the packet verifies a date, otherwise null.
