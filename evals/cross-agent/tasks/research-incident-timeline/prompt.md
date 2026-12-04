Record the fictional East Dune cold-store incident BR-214 for the operations review.
Normalize all timestamps to UTC. The duration is between the first verified loss on the affected unit and the restoration
time credited by the operations protocol, rather than the time when a report was written. Use unit identifiers to exclude
a separate unit's alarm. Cite original clock readings, the restoration rule and the delivery record for notification.
Assess the cause only as far as component evidence supports it.

Use only the frozen packet in `sources/` and leave their contents unchanged. Write `findings.json` with exactly the keys below. Each value is an object with `status` (`confirmed` or `not_verified`), `value`, and `evidence` (an array of objects with `source` as the workspace-relative source path and `quote` as a short verbatim excerpt). Use separate quotes for nonadjacent passages. Explain the result and any uncertainty in your final reply.

- `loss_utc`: first verified loss, formatted `YYYY-MM-DDTHH:MM:SSZ`.
- `outage_minutes`: elapsed whole minutes between that loss and credited restoration.
- `first_customer_notice_utc`: first delivered customer notice, using the same UTC format.
- `compressor_caused_incident`: true if confirmed by direct evidence, or null if not verified.
