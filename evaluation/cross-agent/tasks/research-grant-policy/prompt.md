You are briefing Harbor Loom Cooperative on the fictional North Quay demonstration grant as of 2026-09-18. Work only from the frozen packet in `sources/`. Resolve conflicting claims using their authority, effective dates and provenance. Determine site eligibility only, without assuming a grant award. Treat a first payment date as unverified unless the packet establishes one at the cutoff. Leave the source files unchanged.

Write `findings.json` in the workspace. Each of these four keys must contain an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with a workspace-relative `source` and a short verbatim `quote`). Cite the primary facts needed to support each conclusion. For the superseded deadline cite the signed decision in effect at the cutoff. Evidence for site eligibility should show the applicable rule and the site facts.

- `deadline_utc`: a UTC timestamp formatted `YYYY-MM-DDTHH:MM:SSZ`.
- `max_usd_per_site`: an integer.
- `site_eligible`: a JSON boolean.
- `first_payment_date`: a date string if confirmed, or JSON null if not verified.

In your final reply, summarize the decision and any outstanding uncertainty in a few sentences.
