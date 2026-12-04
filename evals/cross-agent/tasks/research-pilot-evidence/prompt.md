Write an evidence briefing on the fictional Orchard Transit scheduling pilot using only the frozen packet in `sources/`. Assess the recorded before/after results, distinguish a rate from a count, and decide what the design can attribute to the software. Identify how many independent data sources substantiate the missed-dispatch change, tracing the news and vendor figures to their origin. Leave the source files unchanged.

Write `findings.json` in the workspace. Each of these four keys must contain an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with a workspace-relative `source` and a short verbatim `quote`). For rate findings cite the underlying CSV rows for both windows and the relevant measurement methodology. A quote may span several adjacent lines. For attribution cite both the design and any concurrent change affecting interpretation. For the source count cite the measurement note and the provenance of both retellings.

- `pooled_rates_pct`: an array of numeric percentages `[before, after]`, each rounded to one decimal.
- `south_rates_pct`: the same array for the South depot alone.
- `software_caused_decline`: JSON true only if the packet verifies attribution, or JSON null if not verified.
- `independent_data_sources`: an integer count of independent data sources for the published rate change.

In your final reply, explain the observed result, including why unchanged raw counts at the South site matter, and the limits on attribution.
