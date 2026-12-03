Audit the fictional Lark Museum's September transfer of batch KEEL at 18:00 UTC on September 18, 2026. Give the counted quantity, the binding release floor, whether the quantity condition allowed dispatch, and whether the receiving museum had acknowledged delivery by the cutoff. Distinguish signed terms, drafts, duplicate transmissions, corrections and events on either side of the cutoff. Local timestamps carry explicit offsets.

Read only the frozen files under `sources/`. Leave the packet unchanged. Write `findings.json` as an object with exactly the four keys below. Each finding has `status` (`confirmed` or `not_verified`), `value`, and `evidence` (objects with workspace-relative `source` and a short verbatim `quote`). Quote each contributing ledger entry and its applicable correction for the count, the operative amendment for the floor, the dispatch criterion for eligibility, and the recipient's cutoff record for acknowledgement. Separate nonadjacent passages.

- `counted_cases` (integer)
- `release_floor` (integer)
- `quantity_allows_dispatch` (boolean)
- `receipt_acknowledged` (true if verified by the cutoff; null and not_verified if still open)

Explain the decision and its remaining uncertainty in the final reply.
