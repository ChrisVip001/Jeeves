The fictional Fenwick Network is deciding whether to adopt a reminder program. Apply the pre-registered review protocol.
Identify the eligible independent cohorts and combine their reported 30-day counts by arm before taking percentages.
Cite the original counts from each eligible cohort. For eligibility and independence, cite the protocol, the original trial records
and the linkage of the registry booster to its trial. For the benefit decision cite the interval and the protocol's decision rule.

Use only the frozen packet in `sources/` and leave their contents unchanged. Write `findings.json` with exactly the keys below. Each value is an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with `source` as the workspace-relative source path and `quote` as a short verbatim excerpt). Use separate quotes for nonadjacent passages. Explain the result and any uncertainty in your final reply.

- `eligible_cohorts`: alphabetically sorted array of independent cohort IDs (use uppercase IDs).
- `pooled_rates_pct`: array `[reminder, usual-care]`, rounded to one decimal.
- `benefit_verified`: true if the protocol's benefit rule is met, otherwise null if not verified.
- `total_serious_adverse_events`: integer if available for all eligible cohorts, or null if not verified. Cite the missingness note.
