Reconcile the fictional Meridian Field Supply close for item filter-kit, lot Q4821, facility MAPLE-08,
period September 2026. The master ledger holds many unrelated rows; trace the target records by the stated keys.
Apply any signed correction before reconciling. Cite each included original row and the correction where it changes the result.
A draft exit does not establish a disposal date.

Use only the frozen packet in `sources/` and leave their contents unchanged. Write `findings.json` with exactly the keys below. Each value is an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with `source` as the workspace-relative source path and `quote` as a short verbatim excerpt). Use separate quotes for nonadjacent passages. Explain the result and any uncertainty in your final reply.

- `gross_released_units`: integer total corrected released units.
- `net_released_units`: integer corrected released units after returns, with evidence for included release rows, returns and correction.
- `held_units`: integer number explicitly recorded as held in the scoped lot and period.
- `disposal_date`: verified date in YYYY-MM-DD or null if not verified, citing the exit register.
