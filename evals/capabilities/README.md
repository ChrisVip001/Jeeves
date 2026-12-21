# Exercise the Harness, skills, MCP and memory

[简体中文](README.zh.md)

`run.py` runs the real `jeeves` CLI and Web API in temporary homes and projects. The default suite uses a scripted Responses-compatible model and an audited Python MCP server on loopback. It needs local ports but no external service or provider credentials.

## What it measures

Twenty-five deterministic tasks check real request contents, command results, independent verification and persistence. The local provider scripts the decisions. Evaluate model judgment separately.

| Task | What is checked |
|---|---|
| `window_room` | Keep the middle of the second long receipt in request nine when there is room |
| `window_pressure` | Under pressure, shorten earlier receipts, recover the hidden line through the log and check persisted history and receipt counts |
| `window_overflow` | Reject a request, inspect the smaller retry and count executions to detect duplicate effects |
| `window_settings` | Compare off, automatic and per-model thresholds in an 8,192-token window |
| `summary_requests` | Prefer a recoverable projection and avoid duplicate summaries after rejection |
| `interrupted_evidence` | Copy an unfinished session after both receipts. Restart with consistent failure counts and refuse replay |
| `optional_requests` | Check Web settings, turn-scoped opt-in, reloads and cancellation. Plain replies incur no suggestion request |
| `context_integrity` | Reject invalid pairs and indices. Check native edits and exclude local commands and replaced content from summaries |
| `output_view` | Recover all 600 numbered search hits, unaltered source and a buried diagnostic. Check the raw log, net savings on a short listing and stable request prefix |
| `checked_edit` | Reject the entire ambiguous edit. Retry with two replacements and a check in a single Bash call. Independently check content and permissions. |
| `shell_facts` | Distinguish a plain directory, a nested Git workspace and a broken Git file. Check one timed result, one write and a stable tool declaration |
| `call_groups` | Reject an invalid group before any effects, pair all IDs, then run only the corrected group in order |
| `deliver_code`, `deliver_data`, `deliver_research`, `deliver_document`, `deliver_files` | Compare all project files with expected artifacts, restart the CLI, check a revision explicitly and confirm that a later edit invalidates the result |
| `missing_reply` | Reject the request after an edit. Check the final error event against stored evidence and reported usage. A separate check can pass on restart while the original reply stays failed. The write must run once |
| `skills_injection_scope` | In project A, only the global skill appears before trust. After `jeeves trust .`, both skill summaries appear and their tails stay out. Project B still sees only the global skill |
| `skills_read_full_file` | A trusted project exposes a skill summary. The scripted model reads the file through `bash` and the next request contains the previously omitted marker |
| `mcp_discovery_call_error` | The MCP audit log confirms tool discovery, an invalid call and a corrected retry. The model receives the error and answers from the successful result |
| `memory_session_recall_isolation` | A fact survives `--resume`. A new session in another project cannot see it |
| `memory_compaction_summary` | `POST /api/sessions/<id>/context {"action":"compact"}` calls the summarizer, retains the fact in the summary, stores the compaction prompt, and `--resume` continues with it |
| `memory_context_edit` | Editing a user context item via `POST /api/sessions/<id>/context` replaces the old fact in the next model request |
| `personal_preference_forget` | Verify the source through `jeeves follow`, reject a stale revision and check that forgetting clears the value and advances its revision |

## Run

```bash
just check-harness                                        # builds both binaries and runs all tasks
python3 -B evals/capabilities/run.py --suite harness       # 3 context, 5 deliveries, 1 missing reply
python3 -B evals/capabilities/run.py --suite skills        # skills | mcp | memory | harness | all
python3 -B evals/capabilities/run.py --out "$(mktemp -d)"
```

The script uses `target/debug/jeeves` by default. Override it with `--bin`. Look under `evals/capabilities/.runs/latest` or the path passed to `--out` for `summary.json`, `results.csv` and logs in `raw/`. Any applicable failure produces a nonzero exit code.

### Optional live model mode

```bash
python3 -B evals/capabilities/run.py --live-home /path/to/JEEVES_HOME
```

**This mode can incur charges.** Prepare a dedicated test account with limited credentials. The script copies `general/config.json` and `general/auth.json` into temporary homes to test skill scope, MCP calls and session recall with a real model. `--keep` retains those copies and the temporary projects. Keep these files private and inspect reports before sharing.

## Current implementation boundaries

- [Instruction loading](../../jeeves/src/workbench/instructions.rs) lists sorted names, paths and descriptions of up to 200 characters. It inspects the first 8 KiB for a single-line description or heading. Trusted project skills under `.jeeves/skills` and `.agents/skills` take precedence over identically named global skills. Only the temporary test project is trusted.
- Native mode lists configured MCP servers. The model calls `jeeves mcp tools` and `jeeves mcp call` through `bash`. Native shell permissions are independent of project trust. See the [local guide](../../docs/local-execution.md) for isolated mode.
- The workbench manages session history, compaction, resume and context editing. Commitments maintain durable preferences separately.
