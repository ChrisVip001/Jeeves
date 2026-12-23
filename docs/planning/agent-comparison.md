# Jeeves five-project benchmark audit and improvement roadmap

**English** · [简体中文](agent-comparison.zh.md) · [Architecture](../architecture.md) · [Harness plan](harness.md) · [Evaluation guide](../evaluation.md) · [Unified product plan](unified-agent.md)

This document records a source-level benchmark of Codex, OpenCode, Hermes Agent and FreeHand against Jeeves, together with a prioritized gap analysis and staged implementation plan. Its goal is to improve real delivery rates, cost per successful delivery, long-running task capability and interaction reliability without breaking Jeeves's [thin harness principle](../architecture.md#what-makes-a-harness-thin). It is a specification for review and incremental work, not a mandate to land everything at once. Every candidate change still needs its own regression tests and matched evidence.

## 1. Purpose, scope and executive summary

### 1.1 Audit scope and evidence standard

The audit was performed on 2026-12-23 against these local revisions:

| Repository | Local path | Audited commit | Subject (excerpt) |
|---|---|---|---|
| Codex | `/Users/chirslarn/AI-Agent/codex` | `bd37f2316d` | Add Vim’s `~` command to toggle case in the TUI composer |
| OpenCode | `/Users/chirslarn/AI-Agent/opencode` | `5cd0747733` | stop a prompt left by a failed run from keeping the tab busy |
| Hermes Agent | `/Users/chirslarn/AI-Agent/hermes-agent` | `04033c29c63` | preserve default model on provider re-login/add |
| FreeHand | `/Users/chirslarn/AI-Agent/FreeHand` | `e8dfbed` | Use patched plist 5 for Electron packaging |
| Jeeves | `/Users/chirslarn/AI-Agent/Jeeves` | `0749c65a` | Add matched desktop motion evaluation and skydive paired study |

Standards used throughout:

- **Code over READMEs and docs.** OpenCode's current checkout has no LSP runtime (`opencode/packages/core/src/tool/plugin/edit.ts` still carries a TODO), so LSP mentions in schemas or prose are not evidence of runtime capability. Some Codex docs pages are external links only. FreeHand's OSWorld scores come from external evaluation integration; the model has no built-in GUI grounding tools.
- **Separate the main path from the periphery.** Hermes has an enormous tool and channel surface; only the main loop, recovery, security, context and evaluation paths are treated as primary evidence.
- **Separate static audit from measured results.** No code was changed and no paid model was called during this audit. Success rates, latencies and token counts are quoted from archived Jeeves studies or FreeHand's published aggregate tables, always with their sample size, model, budget and statistical limits.
- **Account for Jeeves's dirty worktree.** At audit time the Jeeves worktree contained uncommitted desktop-control, voice and Responses changes, mainly in `jeeves/src/workbench/desktop/`, `clients/desktop/` and `engine/models/src/responses.rs`. Judgments about those paths reflect the current files, not a frozen commit.

### 1.2 Executive summary

**Jeeves already belongs in the top tier of these five on kernel simplicity, call pairing, uncertain-write protection, approval binding and delivery/evidence separation. Its real gaps are not missing tools or missing platforms: they are hard protocol and transport self-healing defects, an information-losing compaction implementation, incomplete managed background-job and durable-steering support, and cost runaway from "source found but not edited / check passed but not delivered".**

Priorities in one view:

1. **Fix correctness leaks first.** Anthropic neither replays thinking signatures nor sends reasoning settings and hardcodes `max_tokens` to 8192; `max_tokens`/`length`/`incomplete` map to `Incomplete` and are blindly re-sent unchanged up to three times; 429/5xx and `Retry-After` are ignored; budget refusal can return a stale empty reply; compaction truncating an older prefix at 60,000 characters drops the middle segment immediately before the retained tail.
2. **Repair CI and doc drift.** CI invokes `just rehearse`, whose recipe was deleted with the kernel example in `738a2f00`. The capability suite actually has 24 cases (17 Harness), while docs say 25/18. TUI `!` contradicts the docs. `weekly.cjs` is absent from `check-ui`, and browser tests are not in CI.
3. **Improve facts and transport, not supervision or prompt forcing.** Jeeves's own paired studies show that forced steps, workflow edits and repeat markers often lose deliveries. Prefer denser factual observations (exit cause, workspace delta, budget headroom), protocol recovery and searchable compaction.
4. **Build long-task skeleton in the host layer.** Managed background jobs (PID + start-time adoption), durable inbox (`steer`/`queue`), turn-bound steering and ACP `session/request_permission` belong in host/environment/client code, never in the kernel state machine.
5. **Invest in replay and targeted evaluation.** HTTP/WS cassette replay, model-visible request snapshots, compaction recall with a retrieval arm and deterministic usage-replay gates are more reliable than continuing to tune prompts on six public tasks.

### 1.3 Path and evidence conventions

- Jeeves files use clickable relative links. Line numbers such as `:92-100` are from the audited revision and may drift; symbol names are provided alongside them.
- External paths appear in inline code relative to `/Users/chirslarn/AI-Agent/`, such as `codex/codex-rs/core/src/session/turn.rs:3439`. They are not repository-external relative links, yet resolve precisely in this workspace.
- Priority definitions:
  - **P0**: correctness, task completion, safety invariants or current primary-path cost defects and bottlenecks.
  - **P1**: structural gaps in long-running work, unattended reliability, cross-platform availability or iteration speed.
  - **P2**: useful optional UX or autonomy experiments that must prove net benefit before adoption; off by default and never in the kernel by default.

## 2. Deep profiles of the five projects

### 2.1 Codex

Codex is the broadest engineering platform of the five (roughly 2.77M lines of Rust, around 127 Cargo crates, and roughly 265 `Feature` enum variants; line counts are descriptive only). Its strength is end-to-end completeness and its weakness is accumulated platform complexity.

Core mechanisms and sources:

- **Tool start while streaming.** Outer `run_turn` drives sampling (`codex/codex-rs/core/src/session/turn.rs:626`). `try_run_sampling_request` spawns a tool future into `FuturesOrdered` on `OutputItemDone` while continuing to read the stream (`turn.rs:3439,3789`), returning outputs in order.
- **Capability-based concurrency.** `parallel_tool_calls` is requested as true, but execution is governed by each tool's `supports_parallel_tool_calls()` declaration: parallel-safe tools take a read lock and others a write lock (`codex/codex-rs/core/src/tools/parallel.rs:343-357`, `registry.rs:797-799`).
- **Compaction.** Local compaction retains the summary plus recent real user messages (about 20,000-token budget) and fixed items (`codex/codex-rs/core/src/compact.rs:267-370,765-850`). Remote V2 has a 64,000-token retention budget and 10,000 per agent message, gated by provider capability (`compact_remote_v2.rs`).
- **Sandbox-first, then exact escalation.** The orchestrator tries sandboxed execution first and escalates to approval only on sandbox denial (`codex/codex-rs/core/src/tools/orchestrator.rs:432-525`). Approval cache keys serialize the full action scope; multi-file patches cache approval per file key (`tools/sandboxing.rs:46-120`).
- **Patch matching and partial-success reporting.** `apply-patch` tries exact, line-end whitespace, surrounding whitespace and Unicode punctuation matches (`codex/codex-rs/apply-patch/src/seek_sequence.rs:9-135`). A non-atomic multi-file failure returns the exact committed `AppliedPatchDelta` (`apply-patch/src/lib.rs:213-301`) so the model does not blindly replay the whole patch.
- **Durable rollout.** The append queue pops items only after write success, keeps the exact unwritten suffix on failure, flushes with `sync_data`, syncs the directory on key events and holds a single-writer lock (`codex/codex-rs/rollout/src/recorder.rs:1937-2030,2149-2171`, `writer_lock.rs`). Resume reconstructs from the newest safe compaction boundary (`core/src/session/rollout_reconstruction.rs:62-100`). `SeenIds` is a probabilistic filter, not an external side-effect idempotency ledger.
- **Steer, interrupt and subagents.** App-server `turn/steer` requires a non-empty `expectedTurnId` and rejects mismatched turns structurally (`codex/codex-rs/app-server/src/request_processors/turn_processor.rs:1345-1425`). Interrupt claims abort ownership, cleans up, persists an interruption marker, flushes rollout, then emits termination (`core/src/tasks/mod.rs:584-620`). Multi-agent V2 has spawn/send/followup/wait/interrupt/stop/resume with depth and thread limits (`core/src/agent/registry.rs`).
- **Retry and startup.** `RetryPolicy` retries 429, 5xx, timeouts and selected transport errors, preferring `Retry-After` over exponential backoff with jitter (`codex/codex-rs/codex-client/src/retry.rs:9-140`). Retries distinguish `SamplingOutput::Provisional` from `Accepted` (`core/src/client_common.rs:180-225`). Startup prewarms the model client session (`core/src/session/startup_prewarm.rs`).
- **Testing and diagnostics.** Context snapshot tests render the model-visible request into normalized readable text (`codex/codex-rs/core/tests/common/context_snapshot.rs:264-375`). Rollout-trace records ordered raw events on the hot path and builds graphs in an offline reducer without uploading (`codex/codex-rs/rollout-trace/README.md`).

Highest-value lessons for Jeeves are request snapshots, `Retry-After` boundaries, `expectedTurnId` steering and scope-precise approval caching — not its multi-agent or hook platform scale.

### 2.2 OpenCode

OpenCode is a large TS/Effect client-server platform (roughly 2.59M lines of TS/TSX across packages). For Jeeves its most valuable ideas are **explicit step-outcome algebra and a persistent session inbox**.

Core mechanisms and sources:

- **Layered loop and explicit `Outcome` union.** `drain` (turn) → `runStep` (logical step) → `attempt` (one model stream) (`opencode/packages/core/src/session/runner/llm.ts:97-548`, `step.ts:76-430`). One attempt returns `Completed / Retry / RecoverFull / Compacted / TrimMedia / RequireSignature / OutputLimit / EmptyResponse` (`step.ts:22-36`), separating output limits, media errors, signature requirements and transport failures. Startup settles stale compactions and tool calls.
- **Durable inbox.** `opencode/packages/core/src/session/inbox.ts` stores queued messages with `delivery: steer | queue`, idempotent IDs and loop-boundary delivery planning instead of in-memory `Vec<String>` queues.
- **Measured anchor and compaction ladder.** `opencode/packages/core/src/session/compaction.ts` uses the latest reported provider usage as an input-token anchor plus incremental deltas (`:1193-1237`). Overflow uses a 0.85/0.7/0.5/0.35 shrink ladder, and `flattenAndDropOldest` degrades oldest exchanges first while never omitting the newest (`:760-828`). Summaries are checked for required headings (`:519-555`).
- **Output ceiling and retry classes.** `opencode/packages/core/src/session/model-request.ts` fits `max_output` to remaining context. `opencode/packages/core/src/model-retry.ts` classifies rate limits, overloads and network errors.
- **Anthropic and compatibility data.** `opencode/packages/ai/src/protocols/anthropic-messages.ts` handles thinking signatures, redacted thinking, effort, cache breakpoints and media limits. `opencode/packages/schema/src/model-compatibility.ts` expresses provider quirks as data.
- **Shell parser approvals.** `opencode/packages/core/src/shell/scan.ts` and `shell/permissions.ts` lex shell commands, detect chains and substitutions, refuse "always allow" on opaque parse results and escalate them to review.
- **Clarification on LSP.** `opencode/packages/core/src/tool/plugin/edit.ts:271-274` is still a TODO; do not treat built-in LSP diagnostics as a realized OpenCode advantage.
- **Record and replay.** `opencode/packages/http-recorder` records HTTP and WebSocket traffic with secret redaction and request matching, fails CI when a cassette is missing and shares fixtures across TypeScript and Rust tests.

### 2.3 Hermes Agent

Hermes is large and carries historical baggage, but has deep practical machinery for **unattended long-running operation, error recovery, guardrails, background process adoption and recoverable compaction**.

Core mechanisms and sources:

- **Compaction with retrieval pointers.** `hermes-agent/agent/context_compressor.py` runs an LLM-free `_prune_old_tool_results` pass first (deduplicating/pruning old tool output while protecting skill bodies and pending tool rounds, around `:2968`). `_build_verbatim_user_section` preserves key user wording (`:817`) and `_build_recovery_footer` gives an exact recovery pointer via `session_search` (`:847`). Deterministic fallback handles summary failure.
- **Loop guardrails.** `hermes-agent/agent/tool_guardrails.py` detects exact repeated calls, periodic patterns, no-progress loops, consecutive failures, per-turn tool caps, stream degeneration and idle stalls. Caveat for Jeeves: byte-exact loop guards catch exact repetition, whereas Jeeves's measured failures are semantic stalls.
- **Error classification ladder.** `hermes-agent/agent/error_classifier.py:41-85` separates rate limits, billing/quota, auth, context length, server overload and transport failures to drive distinct backoff, credential rotation, compaction or fallback policies.
- **Managed background processes and adoption.** `hermes-agent/terminal_backends/process_registry_checkpoint.py` atomically persists PID, process start-time fingerprint, redacted command, log path and ownership. Adoption verifies both PID and host start time and never signals a mismatched PID, preventing PID-reuse accidents. `hermes-agent/tools/terminal_tool.py:1436-1458` promotes timed-out foreground commands to managed background jobs with explicit log/wait/kill operations instead of untracked `nohup`.
- **Conflict-aware batching.** `hermes-agent/agent/tool_dispatch_helpers.py:389` segments tool calls by file-path read/write conflicts. It relies on explicit path arguments of dedicated read/write tools and does not transfer cleanly to opaque bash strings.
- **Safety floors and approvals.** `hermes-agent/approval/gate.py:1688-1840` enforces user deny rules and hardline commands that approve-all/yolo cannot override, routes incomplete command scans to humans, scrubs child environments and guards Docker mounts and egress. Untrusted external tool output is wrapped with explicit untrusted-data framing.
- **Model-blind credential vault.** `hermes-agent/tools/browser_vault_tool.py` gives the model only opaque handles. Secrets never enter model context, tool logs or session DBs; `fill` enforces origin binding and cross-origin fills require separate approval.
- **Skill governance and ACP.** `hermes-agent/tools/skill_manager_tool.py` validates skill frontmatter, size limits and security scans with pin/backup/archive management. `hermes-agent/acp_adapter/permissions.py` bridges tool permission requests into ACP `session/request_permission`.
- **Hidden-cost warning.** Background skill reviews consume roughly 30K tokens per event (`hermes-agent/agent/turn_finalizer.py:648-660`), and cache warmers issue billable requests. Neither fits Jeeves's rules.
- **Targeted evaluation suite.** `hermes-agent/evals/` covers compaction recall with a retrieval arm (pure summary vs prune+summary vs summary+retrieval), real-agent A/B, first-token overhead, fake-usage accounting replay gates, hostile file-read fixtures and forensic postmortems.

### 2.4 FreeHand

FreeHand is philosophically closest to Jeeves: **minimal framework, one `bash` tool, and decisions left to frontier models**. Its core runtime is about 25K lines of Python (`FreeHand/src`), and `FreeHand/src/freehand/prompt.md` is only 7 lines long.

Two common misreadings to avoid:

1. **FreeHand is not a GUI-first agent.** It has no screenshot grounding tools; the model only has bash. Its OSWorld score comes from an external harness driving the environment.
2. **It explicitly forbids plan/todo/subagent tools** (`FreeHand/AGENTS.md`). Its published benchmark aggregates (e.g., 57.1% and $3.34/task on Terminal-Bench 4 with GPT-6-astra; 29.2% in the GPT-6 Sol reference row) are author-reported summaries without public per-task trajectories and scorers, and use an 8-hour budget. They cannot be compared directly with locally capped pilots. Jeeves's own paired runs are a sounder same-model comparison.

Core mechanisms and sources:

- **Model-editable context (frontier-specific).** The model can edit the on-disk transcript file directly, and the next request sends the edited version (`prompt.md:5`). To protect weaker-model mistakes, `FreeHand/src/freehand/runtime/agent.py` includes `repair_tool_pairs` (placeholder replies for unpaired calls, dropping orphan tool results), archives pre-compaction transcripts and rejects empty or non-shrinking summaries. FreeHand's README acknowledges traditional harnesses can beat it on weaker models.
- **Per-turn metering line.** Each turn appends one line with turn number, context size, cumulative tokens/cost and elapsed time (`agent.py`), informing model decisions without forcing a stop.
- **`description` on bash.** Interactive mode requires a short human-readable `description` used as the UI step title; headless mode omits it (`FreeHand/src/freehand/runtime/agent.py:277-324`) without extra model calls.
- **Model and transport self-healing.** `FreeHand/src/freehand/runtime/providers.py` cleans unsigned thinking blocks, malformed image blocks and adjacent same-role tool results on the **wire only** without mutating stored history (`:1370-1414`). Image or reasoning rejections retry with those parts stripped (`agent.py:1947-1971`). `_StallWatch` counts only real reply data as activity and ignores SSE heartbeats (`providers.py:564-630`). Anthropic cache breakpoints track stable prefixes (`providers.py:1284-1312,1466-1575`).
- **Retries.** `agent.py:1212-1302` backs off by error class and honors `Retry-After`, but defaults to unbounded network-loss retries — fine for an experiment harness, unsafe for hard-budget products.
- **Lossless calltrace.** `FreeHand/src/freehand/runtime/calltrace.py` uses content-addressed blobs and incremental hashes per attempt; `freehand trace --verify` reconstructs the exact wire request by SHA while deduplicating unchanged context.
- **Persistent MCP stdio daemon.** `FreeHand/src/freehand/mcp.py:48-55` keeps stdio MCP servers alive while models continue calling a CLI via bash.
- **Workbench and undo UX.** `FreeHand/docs/workbench.md` offers diff line comments routed to composer drafts, three-way rewind preserving later user edits, "Put them back" restoring overwritten edits, and cross-provider `/model` switching (converting the transcript, dropping incompatible reasoning and saying so). Note `run_headless` bypasses interactive undo snapshots, so benchmark timings do not price snapshots.

### 2.5 Current Jeeves baseline

See [architecture.md](../architecture.md) for the architecture. Seven crates in four layers: `clients/` (CLI/TUI/ACP, Web, Desktop Electron), `jeeves/` (one product crate with `GeneralHost`, `workbench/`, identity, task, memory, commitments, followups, handoff, service and `jeevesd`), `engine/` (`kernel`, `models`, `runtime`) and `environments/` (`digital` shell/desktop pipe and `physical` simulation).

Verified current capabilities:

- **Kernel state.** `AgentState` holds only `history/phase/usage`. Multiple `bash` calls in one reply are validated as a group, executed sequentially by the environment and check cancellation between calls (`jeeves/src/workbench/env.rs:396-412`).
- **Model transports.** OpenAI Chat (including DeepSeek), OpenAI Responses (WebSocket with HTTP fallback; desktop lane already implements `response.steer`) and Anthropic Messages. Provisional streamed text is retracted on failure via `StreamReset` (`jeeves/src/workbench/turn.rs:60-71`).
- **Approvals.** The workbench exposes only `bash`. `clarify`/`review` calls and sensitive commands pause the whole group. Release revalidates `cwd` dev+ino, config, hooks and snapshot revision and durably consumes approval before execution (`jeeves/src/workbench/decision.rs:187-308`). Inline command edits (`revise`) are supported.
- **Recovery and snapshots.** The journal writes intent before receipt, distinguishes confirmed from unconfirmed and stops for human review on missing or uncertain records. Private bare-Git snapshots provide preview plan tokens, three-way merge, selective restore and `put-back` (`jeeves/src/workbench/rewind.rs`).
- **Context.** `Window::view` keeps the latest 6 groups complete and folds older successful receipts with backing logs into head/tail previews with log references. Overflow or manual compaction calls `compact_stored` (`jeeves/src/workbench/context.rs`). The host exposes `context_action("drop"/"edit")` for projection edits. `$JEEVES_TURN_STATUS` exposes elapsed/context/usage.
- **Security defaults.** Native runs with local account permissions by default; new macOS sessions can opt into `sandbox-exec` isolation (no network, no resume switching, no hooks/MCP). Linux rejects unsupported isolation explicitly. Child env whitelisting exists (`jeeves/src/workbench/shell.rs`). `read-public` enforces HTTPS GET without redirects, a 2 MiB limit and untrusted-data framing.

## 3. Cross-project comparison matrices

### 3.1 Loop, tools and context

| Dimension | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves status and gap verdict |
|---|---|---|---|---|---|
| Model tool surface | Multiple tools, dynamic MCP, plugins | Multiple tools and plugins (no LSP runtime today) | 41+ tools, 49 toolsets | Single `bash` | Single `bash` matches FreeHand's proven route; **not a deficit** |
| In-group / reply scheduling | Starts tools mid-stream with read/write locks | Metadata-driven concurrency and events | Path-conflict segments plus guardrails | bash multi-call / serial | Group validation and serial execution are conservative and sound; opaque bash should not be blindly parallelized |
| Steering and interrupt | `turn/steer` with `expectedTurnId`, abort claim | Durable inbox `steer/queue`, boundary consumption | Channel interrupts and loop checks | Interactive cancel and request IDs | Interrupt and inter-decision input collection exist; lacks durable inbox, `expectedTurnId` and normal-lane mid-generation steer; ACP approvals disconnected |
| Compaction | Local and remote V2 paths, recent user budget | Usage anchor, shrink ladder, drop oldest, heading checks | LLM-free pre-prune, verbatim user text, search pointer, deterministic fallback | Model edits or LLM summary, archive and non-shrink rejection | Optional LLM summary (off by default), **but 60k cut drops middle segment, recent groups flattened to text, no heading/size check, vague archive pointer** |
| Token budgeting | Window and compaction thresholds separated | Provider usage anchor, deltas and `max_output` fitting | Classified compression and token guards | Metering line and cost status | Kernel `bytes/3` vs host `chars/4` mismatch; `keep_recent` does not change `Window`'s 6-group constant; no fitted `max_output` on normal turns |
| Cache economics | Shared cache keys and prefix-ordered prompt | Per-model cache breakpoints and effort tags | TTL tracking (plus paid warmer) | Prefix-stable breakpoints built in | DeepSeek/Responses prefix care exists; Anthropic has no `cache_control`; prefix reset cost of compaction/edits unquantified |

### 3.2 Reliability, safety and long tasks

| Dimension | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves status and gap verdict |
|---|---|---|---|---|---|
| Retries and rate limits | `RetryPolicy` classes with `Retry-After` | Classified `model-retry` backoff | Error classifier, credential rotation and fallback ladder | Classified backoff and `Retry-After`, unbounded network retry | **429/5xx and `Retry-After` unhandled**, `Incomplete` re-sent unchanged 3 times, output limits conflated with truncation |
| Stream liveness and interruption | Provisional/accepted split, startup prewarm | Explicit attempt outcomes, stale state settling | Data-only stall watchdog, idle timeout and degeneration checks | `_StallWatch` ignores heartbeats | `StreamReset` works; fixed 120s read timeout, no data-only activity watchdog or UI retry countdown events |
| Crash and side-effect recovery | Strong rollout, not side-effect idempotency | Durable DB message/tool settlement | Multi-layer ledgers, restart breakers and process adoption | Placeholder errors suggest model re-run | **Jeeves leads**: intent/receipt journal, `Waiting` on unknown, never auto-replay |
| Background and long tasks | Task lifecycle and background agent control | Durable Job table and background states | Managed background jobs with PID/start-time adoption and timeout promotion | Mostly single foreground bash | **Clear gap**: timeout kills process group; model-driven `nohup` escapes journal tracking |
| Sandboxing and approvals | OS sandbox then exact escalation, execpolicy | Shell-parser rules, opaque commands barred from permanent allow | Hardline floor, incomplete scan to human, container guards | No sandbox or approvals (trust model plus undo) | Strongest approval binding; Native lacks sandbox by default, Linux has no built-in isolation, `sensitive()` is keyword-based |
| Secret protection | Credential file rules, env policies | Env and permission rules | Child env scrubbing and browser vault handles | Env scrubbing/redaction | Env whitelist exists; CLI key input echoes; no blind-fill vault for browser/desktop |

### 3.3 Extensibility, product and evaluation

| Dimension | Codex | OpenCode | Hermes Agent | FreeHand | Jeeves status and gap verdict |
|---|---|---|---|---|---|
| MCP and skills | Deferred tool exposure and byte budgets, skills, hooks platform | MCP pools, skills, plugin lifecycle | Task-specific toolsets, skill create/patch/curator governance | Persistent stdio daemon, skills | Skills read on demand (good); MCP via bash CLI respawns stdio per call and lacks persistent sessions |
| Editor and protocols | Rich app-server JSON-RPC, TUI, IDE | TUI/Web/Desktop/SDK and event streams | 21 channel gateways, ACP permission bridge | ACP, CLI/TUI, `freehand web`, Electron | CLI/Web/Desktop share host path (good); ACP returns text and `end_turn` on `waiting_for_user` without `request_permission` |
| Review and undo | TUI diff, rewind/fork | Snapshot/revert (simplified on some paths) | File-change tracking | Three-way rewind, Put them back, diff line comments | Snapshots, three-way merge and put-back already strong; can add diff comments and non-Git fallback |
| Evaluation discipline | Extensive wiremock and snapshot tests | Strong protocol and cassette tests; fewer quality benchmarks | Rich targeted eval suite and postmortem culture | Self-reported 5-benchmark totals, no public per-task logs | Rigorous hidden-grader and pass/delivery separation; public six tasks overused for tuning, no fresh HEAD live baseline, lacks cassettes and compaction recall gates |
| CI and offline gates | Large automated CI | Replay in CI | Large unit test suite | Runtime unit tests and trace verify | **Current HEAD CI fails at missing `just rehearse`**; `check-ui` absent from CI and misses `weekly.cjs` |

## 4. Jeeves invariants that must not regress

Any optimization that requires breaking one of these invariants is disqualified by default:

1. **The model decides, the kernel records facts, the host owns authority and recovery** ([AGENTS.md](../../AGENTS.md), [architecture.md](../architecture.md)). The kernel owns `history/phase/usage`, transitions and pairing. Approval policy, sandbox mechanics, provider retry routing and background process registries live in host, environment and adapter code.
2. **One model-facing `bash` action.** Multiple calls per reply are allowed after side-effect-free group validation. Do not add a second parallel shell environment or a parallel read/edit/grep tool surface.
3. **Never auto-replay an uncertain write.** `Pending` stays in `Waiting`. Command journals persist intent before dispatch and receipts on completion; missing or uncertain records on restart require review. Managed background jobs must obey the same rule.
4. **Approvals are human-granted and bound to original context.** Models can request but never grant approval. Release revalidates directory inode, config, hooks and snapshot revision; authorization is durably consumed before execution; rewind/branch never copy consumed authorization.
5. **Delivery, command success and independent verification stay separate.** A model claim is not acceptance; `verify` binds a revision and goes stale when files change. Neither failed exit codes nor unverified work may be relabeled as success by the host.
6. **No hidden model calls, no paid cache warmers, no default-on model supervisors.** Any added model call (compaction, suggestions, skill drafts) must be explicit or opt-in, separately metered, budgeted and auditable.
7. **Execution boundaries are described honestly.** Cwd is not a sandbox; approval is not a sandbox; unavailable isolation fails explicitly instead of silently falling back to Native.

## 5. Prioritized findings and verified defects

### 5.1 P0-A Engineering gate and documentation drift

Verified line-by-line facts requiring no model spend:

1. **CI calls a deleted recipe.** [.github/workflows/ci.yml](../../.github/workflows/ci.yml) line 24 runs `just rehearse`. That recipe used to run `cargo run --locked -p jeeves-kernel --example minimal` and was removed with the example in `738a2f00` ("Remove the offline kernel example references"). `just --summary` has no `rehearse` entry, so CI fails at that step.
2. **Stale capability counts and content.** Current `evals/capabilities/run.py` registers **24 cases (17 Harness)** and `replace` has been removed, yet [evaluation.md](../evaluation.md):41, [harness.md](harness.md):106 and [evals/capabilities/README.md](../../evals/capabilities/README.md) still say 25/18 and mention checked replacements. Although that README says tests verify its counts, nothing checks the numbers.
3. **TUI `!` contradicts docs.** [clients/cli/src/tui.rs](../../clients/cli/src/tui.rs):947-952 calls `run_shell_command(..., false)` for `!`, always `share=false`. [local-execution.md](../local-execution.md):143 says `!` joins the next model input and `!!` does not. Web matches the docs.
4. **Browser tests absent from CI and missing `weekly.cjs`.** `justfile`'s `check-ui` omits the existing `clients/web/tests/weekly.cjs`. CI's `check-web` runs syntax/embedded-asset checks rather than Chromium interaction tests, and Chromium tests run only optionally on developer machines.
5. **CLI API key echo.** [local-execution.md](../local-execution.md):106 acknowledges API keys typed into the CLI are echoed, exposing them to terminal capture or onlookers.
6. **Live baseline lags HEAD.** [evaluation.md](../evaluation.md) still points to `66c8eb21` as the reference baseline while HEAD has advanced through decision UI and approval changes to `0749c65a`, with additional uncommitted edits. There is no fresh same-protocol live baseline for current code.

### 5.2 P0-B Anthropic and model protocol correctness

1. **Anthropic thinking state is dropped.** In [engine/models/src/anthropic.rs](../../engine/models/src/anthropic.rs):
   - `encode` (`:27-101`) emits only `text` and `tool_use` blocks at `:59-74`, never historical thinking blocks or `signature`;
   - `Stream::push_with` (`:165-171`) forwards `thinking_delta` to `Delta::Reasoning` for UI display only, does not store it in state and ignores `signature_delta` and `redacted_thinking`;
   - `finish` (`:228`) hardcodes `Reply.state` to `Value::Array(vec![])`;
   - Requests never send `thinking` or effort parameters, hardcode `max_tokens: 8192` (`:86`) and set no `cache_control` breakpoints. Claude extended thinking and effort are therefore unusable or fragile across tool turns.
2. **Output limit truncation is misclassified as stream interruption and blindly retried.**
   - Anthropic `stop_reason == "max_tokens"` returns `Error::Incomplete` (`anthropic.rs:205-207`).
   - Chat `finish_reason == "length"` returns `Error::Incomplete` (`engine/models/src/chat.rs`).
   - Responses `status == "incomplete"` returns `Error::Incomplete` outside desktop `steered` (`engine/models/src/gpt.rs`, `responses.rs`).
   - `Client::send` ([engine/models/src/lib.rs](../../engine/models/src/lib.rs):583-588) retries `Incomplete` up to twice more (three total requests) with the same input and the same output cap, neither increasing `max_tokens` nor continuing the response. This usually fails three times and triples input billing. OpenCode instead models `OutputLimit` separately and fits `max_output`.
3. **`ContextLimit` recognition is too narrow.** `receive` (`lib.rs:657-675`) returns `Error::ContextLimit` only for HTTP 400 with `error.code == "context_length_exceeded"` and null `usage`/`output`/`choices`. Anthropic `invalid_request_error` (`prompt is too long`), Bedrock variants and compatible-gateway shapes bypass `window.on_overflow` and compaction recovery.

### 5.3 P0-C Rate limits, stream liveness, retries and budget exhaustion

1. **No 429/5xx retry and no `Retry-After` parsing.** `lib.rs:677-679` immediately returns `Error::Http(status)` for non-2xx responses other than special-cased 400; nothing in `engine/models` reads `Retry-After`. In Jeeves's Harbor run, 7/14 tasks failed on 429 (`evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md:26-40`), and a decision study lost 11/40 slots to TLS interruptions ([harness.md](harness.md):129). Those 429s mixed `insufficient_quota/credit_balance_exhausted` (never retry until top-up) with ordinary RPM/TPM limits (honor `Retry-After`); Jeeves distinguishes neither.
2. **Retries have no UI signal and no jitter.** Fixed `250ms * 2^(attempt-1)` sleeps lack jitter and `Retry-After`; no `RetryScheduled` event is emitted, leaving the UI apparently frozen during retry waits.
3. **Liveness relies on socket read timeout.** The fixed 120s read timeout resets whenever SSE `: ping` comments or keepalive bytes arrive, so a proxy that emits heartbeats while producing zero model tokens can hang indefinitely. FreeHand's `_StallWatch` explicitly tracks real reply data only.
4. **External budget refusal (`allow(bytes) == false` → `Error::NotSent`) is mishandled.** In `send_reply` (`lib.rs:605-611`), `Err(Error::NotSent) if last.is_some()` returns the previously cached empty reply `last`! Otherwise `NotSent` surfaces as a generic model error. In the P0–P3 study both undelivered tasks hit reserve overflow above the 192,000 input limit and stopped without a final answer ([flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md):49-50).

### 5.4 P0-D Compaction information loss and budget mismatch

1. **60k truncation drops the newest part of the summarized segment (verified code bug).** `compaction_split` ([jeeves/src/workbench/context.rs](../../jeeves/src/workbench/context.rs):72-103) keeps `recent` from the end, then builds `older` iterating `history` forward from index 0 and breaks at `:94-96` when `left` runs out:
   - The summary model receives the oldest ~60k characters.
   - **Everything after character 60k and before the retained tail is omitted from both summary input and retained text.** That middle segment typically holds the task's later debugging conclusions, failed attempts and direction changes.
   - The replacement prompt at `:343` nevertheless states `"earlier files, decisions and constraints are preserved."`
2. **Retained recent groups are not native verbatim messages.** `group_text(group, true)` (`:45-66`) serializes user text, tool name/command and outputs into labeled plain text, appended into the single `stored.prompt` user string at `:345-349`, while `stored.state = None` (`:341`) drops native replay state. Tool pairs become flat text inside one user turn, and the original user goal is preserved only if the summary captured it from the truncated prefix.
3. **Summary validation and failure handling are loose.**
   - Only `summary.is_empty()` is checked (`:334-337`); required headings and actual context shrinkage are not checked.
   - Effort is hardcoded to `"low"` (`:311`).
   - Preemptive compaction ignores its result with `let _ = self.compact_stored(...).await;` (`jeeves/src/workbench/turn.rs:289`) while `summary_attempted` is already true. Consequently, a later genuine `ContextLimit` in the same turn skips compaction recovery via `!summary_attempted`. Avoiding duplicate summary charges is intentional, but a failed compaction that changed nothing should not consume the recovery attempt blindly.
4. **Budget accounting mismatch.** `engine/kernel/src/context.rs` sets `const RECENT_GROUPS: usize = 6;` and estimates with `bytes.div_ceil(3)`. Host `context.rs` uses `chars.div_ceil(4)` in `needs_summary`. `keep_recent_tokens` applies only to compaction splitting, not to `Window::view`'s fixed six-group window.

### 5.5 P0-E Delivery efficiency, tail cost and desktop evidence

Public marketing claims and controlled local evidence must stay separate:

1. **Same-model six-task DeepSeek Flash comparison** ([flash-paired README](../../evals/cross-agent/studies/flash-paired-20261221/README.md)):

| Arm | Accepted / delivered | Requests | Total tokens | Seconds |
|---|---|---|---|---|
| Jeeves baseline | 5/6 / 5 | 55 | 403,876 | 178.211 |
| FreeHand 0.1.6 | 4/6 / 4 | 53 | 514,503 | 126.768 |
| Pi 1.5.0 | 5/6 / 5 | 54 | 625,817 | 155.719 |

   On the four tasks all arms delivered, Jeeves used 39 requests and 102.558s vs FreeHand's 29 requests and 52.110s, a 50.448s deficit of which **70.9% is model wait** (`:28-43`). The relay buffered full responses, so existing data cannot separate TTFT, queueing, reasoning and generation.

2. **The P0–P3 candidate failed full-cohort acceptance** ([flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md)). The four common tasks dropped to 30 requests and 44.774s, but six-task deliveries fell from 5 to 4 and total tokens rose 27.64% (403,876 to 515,509). Two undelivered tasks burned 370,274 tokens: Django 11087 had all 20 identifiable reference source lines visible by request 3, saw no new source/test matches in 6 of the next 10 requests and never edited; Sphinx 10466 had an independently verified passing patch at action 11, then spent four non-revising actions after extra failure signals until budget ran out (`:45-51`). `replace`, the repeat marker and changed instructions were later reverted to baseline.

3. **Failure mode is semantic stalling, not exact-repeat loops.** The same report (`:51`) notes **zero** of 58 tool starts repeated an identical command or non-empty output. Hermes-style byte-exact duplicate guards therefore will not address Jeeves's core failure mode.

4. **Terminal-Bench 4 evidence.**
   - Single-task five-agent pilot (`foodstuff-beta-activity`, 288s cap, x86 under Rosetta): all agents scored 0 on both models; Jeeves was the only agent to terminate normally on both DeepSeek and GPT ([freehand-harbor-pilot README](../../evals/cross-agent/studies/freehand-harbor-pilot/README.md)).
   - Multi-task GPT-6.2-sol sample (480.96s cap): 3/7 valid completions passed (3/9 including timeouts), statistically indistinguishable from FreeHand's published GPT-6 Sol reference row of 29.2% (one-sided binomial p ≈ 0.335); 7 more tasks were blocked by API credit exhaustion. `intrastat-meldung` alone took 78 model calls, 2,985,674 input tokens and an estimated ~$30.6, pushing estimated mean cost to ~$6.99/task (`cad-model` and `interleaved-vigenere` hit 481s timeouts) ([harbor-tb4-gpt-multitask README](../../evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md)). FreeHand's 57.1% uses a different model (GPT-6-astra), all 63 tasks and an 8-hour budget, so it is background only.

5. **Desktop and real-time voice evidence.** Public [results.md](../../evals/desktop/results.md) records 0/12 on public Arena games with pass criteria (the desktop notes attribute the main limit away from raw GUI speed), and [skydive-paired README](../../evals/studies/skydive-paired/README.md) has Jeeves ahead of MiniSkydive overall but behind on Audio-visual (91 vs 286). Current uncommitted work is actively changing desktop and voice code, so those scores belong only to their recorded builds.

### 5.6 P1-A Background jobs, durable queues, steering and ACP

1. **No managed background jobs.** Command timeout kills the process group (`environments/digital/src/shell.rs`), and the host has no background job registry. If the model resorts to `nohup`, the shell command exits 0 and produces a confirmed receipt while the real worker continues untracked by journal, cancellation or service lifetime. Harbor tasks hitting 481s timeouts and long builds need managed background execution.
2. **Queues live in memory.** `jeeves/src/workbench/session.rs` stores steer and next-turn queues in `HashMap<String, Arc<Mutex<Vec<String>>>>` inside `HostInner`. Daemon or service restart loses them. Entries have no durable IDs, no idempotent deduplication and no `expected_turn_id` binding.
3. **Normal workbench steering waits for decision boundaries.** `steer` input is collected between decisions. Native Responses `response.steer` exists only in the desktop lane. Codex and OpenCode cleanly separate urgent steer into active generation from queueing for the next turn.
4. **ACP approvals disconnect.** `clients/cli/src/acp.rs:566-578` turns `turn.status == "waiting_for_user"` into a plain-text note and `stopReason: "end_turn"`, without issuing `session/request_permission`. Editor users must leave the editor and turn recovery context, and the turn is already over. ACP errors also collapse to `-32603 "The turn failed or reached a usage limit."`, discarding structured reasons.
5. **Cancellation boundaries.** Sequential execution within a bash group is a sound safety choice; opaque shell strings should not be blindly parallelized. Cancellation between commands must still clearly distinguish rejected, cancelled-before-start and outcome-unknown calls in UI and ACP. Process termination currently sends SIGKILL to the group without a brief SIGTERM grace for temporary-file cleanup or buffer flushing.

### 5.7 P1-B Isolation scope, approval parsing, secrets and MCP lifecycle

1. **Narrow built-in isolation coverage.** Native runs by default. macOS `sandbox-exec` is new-session-only and blocks network, MCP, hooks and resume; Linux rejects isolation requests (`jeeves/src/workbench/shell.rs` and [SECURITY.md](../../SECURITY.md)). Users handling untrusted repos need external containers or VMs, and the workbench has no explicit built-in container profile.
2. **`sensitive()` is keyword heuristics.** `jeeves/src/workbench/decision.rs:41` scans command text against `EFFECTS` lists and simple quoting wrappers. Shell variables, indirection through scripts, encoded payloads and obfuscation can bypass it, while benign text containing keywords can trigger it.
3. **No non-bypassable hardline floor.** Jeeves has approval modes (`confirm`, `always`, `confirm_all`), but lacks a hardline floor that even approve-all cannot bypass (for example wiping `$JEEVES_HOME`, overwriting running Jeeves binaries or raw block-device writes), nor a rule sending unparsable commands to review.
4. **Secret exposure and model-blind filling.** Child env whitelisting exists (good), but CLI key input echoes. For web or desktop login tasks the model must handle raw passwords itself, putting secrets into context, journal command lines and transcripts. Hermes's `browser_vault` keeps the model at an opaque handle while the executor checks origin and injects the secret.
5. **MCP stdio respawns per call.** `jeeves/src/workbench/mcp.rs:222-327` spawns a fresh stdio child per bash CLI tool call (60s timeout). Stateful servers (logged-in browser sessions, database connections) lose state and slow servers pay startup costs repeatedly.

### 5.8 P1-C Replay tests, request snapshots and compaction recall evaluation

Jeeves's hidden grader and offline capability runner are stronger than most peers, but protocol-level model testing lacks three foundations:

1. **No HTTP/WebSocket cassette recorder with secret redaction in CI.** Adapter tests rely mostly on hand-authored JSON/SSE strings. They rarely exercise interleaved Anthropic thinking/signature streams, Responses WS reconnects, `Retry-After` headers, `response.incomplete` or unusual compatible-gateway error bodies. OpenCode's `packages/http-recorder` (fails CI without cassettes) and Codex's wiremock SSE tests show the pattern.
2. **No golden snapshots of the full model-visible request.** Tests assert state fields rather than the whole projected request (instructions, messages/history, tools and native replay fields). Compaction segment loss, resume reordering and context-edit native-state corruption are caught immediately by Codex-style `context_snapshot.rs` golden requests.
3. **No compaction recall or usage-replay gates.** Jeeves has no gate comparing compacted-context factual recall (pure summary vs summary + retrieval) as in Hermes's compaction recall eval, nor fake-usage replay tests proving compaction and budget logic follow reported provider tokens instead of `chars/4`. Public six tasks are overused for tuning and lack a frozen unseen generalization set.

### 5.9 P2 Optional UX and model-autonomy experiments

Not first priority; evaluate after P0/P1 with controlled experiments:

1. **`description` field on `bash`.** Follow FreeHand `agent.py:277-324` by adding a short human-readable summary for interactive UI step titles. Because this changes tool schema and request prefixes and could alter model behavior, gate it behind offline A/B and omit it on headless benchmark paths.
2. **Context detail visualization and diff comments.** Backend `context_detail` already returns per-item characters, estimated tokens and editability (`workbench/context.rs:105-180`). Web can display per-item token share, folded groups and compaction savings. Changes/diff panels can add line comments to composer drafts, sent only after user confirmation.
3. **Controlled model context self-management (frontier-only experiment).** FreeHand edits raw transcripts and admits weaker models regress. Jeeves should not allow raw session-file writes. A possible experiment is a restricted model-initiated wrapper over the existing kernel-validated `context_action("drop"/"edit")`, executed only at safe idle decision points and journaled with receipts. Adopt only if matched A/B improves delivery or cost per success.
4. **Explicit user-triggered skill draft distillation.** Borrow Hermes `skill_manager_tool.py` frontmatter, size limits, security scans and pin/backup handling for a manual "draft a skill from this session into a review folder" command. Never run automatic per-N-turn background reviews (~30K tokens per hidden call).
5. **Non-Git snapshot fallback and worktree flows.** For directories without Git, offer bounded content-addressed small-file rollback. For Git repos, offer explicit user-triggered worktree/branch isolation through host operations, outside the kernel.

## 6. Detailed implementation cards

Each card states boundaries, design, target files, tests and acceptance or rollback conditions. Cards are numbered D0–D9 by dependency, not as one batch to merge together.

### 6.1 D0 CI and documentation baseline repair

- **Scope and boundary.** CI, `justfile`, localized CLI behavior, docs and static checks only. No kernel or model wire changes.
- **Actions:**
  1. Remove `- run: just rehearse` from [.github/workflows/ci.yml](../../.github/workflows/ci.yml). To preserve the intent of an offline recovery walkthrough, run an existing explicit test such as `cargo test --locked -p jeeves --test workbench` (verify test target and runtime first).
  2. Single-source capability counts: assert in `evals/capabilities/run.py` or its tests that the count documented in the README matches the case registry. Update [evaluation.md](../evaluation.md) (and `.zh.md`), [harness.md](harness.md) (and `.zh.md`) and [evals/capabilities/README.md](../../evals/capabilities/README.md). Remove present-tense `replace` references (keep historical study logs as historical, marked as such).
  3. Align TUI and Web `!`/`!!` behavior: either pass `share=true` for TUI `!` as documented (recommended, matching Web) with a regression test, or update the docs. Do not leave code and docs contradictory.
  4. Add `node clients/web/tests/weekly.cjs` to `check-ui` in `justfile`. Evaluate a CI Linux `ui` job with Playwright Chromium against loopback fixtures (no external model calls); if deferred for CI time, require `just check-ui` explicitly in PR review guidance and [CONTRIBUTING.md](../../CONTRIBUTING.md).
  5. Read CLI secrets without echo (termios ECHO toggle with guaranteed restore or a minimal audited crate; verify non-TTY pipe input still works).
- **Tests and acceptance:** `just check-docs`, `just check`, and harness capability runs pass; a script check confirms every `just <recipe>` in CI exists in `just --summary`.
- **Rollback.** Pure gate and docs repair; `!` alignment is visible and covered by tests.

### 6.2 D1 Model error taxonomy, retry budgets and budget terminal state

- **Scope and boundary.** All in `engine/models` (error variants, status/header parsing, backoff) plus `jeeves/src/workbench/turn.rs` / `usage.rs` event projection. The kernel sees only final `Model` results and gains no retry loop.
- **Error taxonomy:**
  - `Incomplete`: transport/SSE stream ended before a terminal event; safe to retry pre-dispatch with provisional `StreamReset`.
  - `OutputLimit`: normal model termination due to `max_tokens`/`length`/`max_output_tokens` (never retried as an unchanged request).
  - `RateLimited { retry_after_ms: Option<u64>, quota_exhausted: bool }`: parse `Retry-After` (seconds or HTTP date) and body codes such as `insufficient_quota`, `credit_balance_exhausted` or `billing`.
  - `Overloaded` (503/529 etc.), `ContextLimit` (adapter-specific wire matchers), `Http(StatusCode)` for non-retryable 4xx, and existing `Transport`/`Interrupted`.
- **Bounded retry policy (adapter/client layer):**
  - Retryable: pre-acceptance connection failures, pre-dispatch stream interruption (Jeeves dispatches tools only after a complete `Reply`), non-quota `RateLimited`, and transient 502/503/504/529 overloads.
  - Non-retryable: quota/billing exhaustion, 401/403 auth, 400 request errors, `ContextLimit`, `OutputLimit` and `NotSent` budget refusal.
  - Backoff: prefer `Retry-After` (capped, e.g. 60s), else 0.5/1/2/4s exponential with ±20% jitter. Cap attempts (default 3 retries after first) and total retry wait budget (e.g. 90s). Sleeps remain cancellable by future drop or explicit interrupt selection.
  - Observability: emit `RetryScheduled { attempt, delay_ms, reason }` (or equivalent `RequestEvent` mapped to UI events) so Web/TUI can show a countdown. Preserve `RequestEvent::Reported` usage deduplication across attempts.
- **Budget-exhaustion terminal state:**
  - Remove the `Err(Error::NotSent) if last.is_some()` stale-empty-return branch; `NotSent` must never become a model reply.
  - Map turns terminated by external budget reserve refusal to an explicit `budget_stopped` status, distinct from `completed` and transport/model errors. Default behavior makes **no** extra wrap-up model request; instead it returns a local structured summary of completed groups, failed commands, uncertain effects, changed snapshot revision and the last error. Only if an explicit opt-in policy enables a final summary call inside remaining hard budget may a single bounded summary be attempted.
  - Never count `budget_stopped` as delivery success.
- **Stream liveness watchdog:** Track the timestamp of the last decoded SSE data event carrying model content (ignoring comments and pure ping events). If no data event arrives for a configurable threshold (e.g. 90–120s) before termination, return `Interrupted` to drive a safe reconnect. User interrupt and overall turn deadlines still apply.
- **Tests:** Loopback HTTP fixtures: 429 `Retry-After: 1` then 200; 429 `insufficient_quota` fails once with one request; two 503s then success; mid-SSE cut retried once after `StreamReset`; heartbeats-only stream triggers stall; budget refusal (`NotSent`) returns `budget_stopped` with no stale reply.
- **Acceptance and rollback.** No prompt or tool schema change; all tests run free of real API calls. A config switch can cap retry attempts back to legacy counts if a gateway mislabels errors.

### 6.3 D2 Anthropic protocol completion and cache breakpoints

- **Scope and boundary.** `engine/models/src/anthropic.rs` and tests/catalog mappings only. `Reply.state: Value` is adapter-owned opaque JSON and can store native Anthropic content blocks without changing `AgentState`.
- **Native thinking replay:**
  - Track block types by `content_block` index in `Stream`: accumulate `thinking` text and `signature` (including `signature_delta`), retain `redacted_thinking.data`, and preserve text and `tool_use` ordering.
  - Store the complete ordered native block array in `Reply.state` (for example `{"content": blocks}`) and emit it verbatim in `anthropic::encode` for assistant turns, avoiding duplicate `tool_use` blocks.
  - Group consecutive `tool_result` blocks from one assistant reply into a single user `content` array, preserving pairing order per Anthropic requirements.
  - Clean invalid or unsigned thinking blocks at **wire encoding time** after cross-provider switch or context edit, without mutating stored state (FreeHand's approach).
- **Request parameters:** Map `Request` reasoning settings to supported Anthropic `thinking` / effort fields gated by model capability (do not send unknown fields to older models). Set `max_tokens` to `min(catalog_max_output, remaining_window_budget)` instead of 8192.
- **`cache_control` breakpoints:** Place ephemeral breakpoints (max 4 per Anthropic limits) on stable boundaries: system instructions end, tool definitions end and the last stable history block before the volatile tail. Adjust placement from cache-hit telemetry; never issue paid keep-alive calls. Record `cache_creation_input_tokens` and `cache_read_input_tokens` separately in usage/pricing.
- **`ContextLimit` matcher:** Recognize Anthropic `error.type == "invalid_request_error"` with official context-overflow messages (`prompt is too long` and known equivalents), implemented per adapter so Chat/Responses compatible gateways can supply their own matchers too.
- **Tests:** SSE fixtures covering `thinking` start → `thinking_delta` → `signature_delta` → `tool_use` start → `input_json_delta` → `message_delta` → `message_stop`: assert `Reply.state` completeness, exact thinking/signature on re-encoded second turn, merged tool results, catalog `max_tokens`, and separate mapping of 429 vs `prompt is too long`. Add cross-provider switch tests in both directions.

### 6.4 D3 Compaction correctness, LLM-free pre-pruning and searchable archive

- **Scope and boundary.** `jeeves/src/workbench/context.rs` and `engine/kernel/src/context.rs` projection logic. Raw session/checkpoint history is not destructively rewritten; pre-compaction checkpoints remain intact with an explicit pointer.
- **Splitting and verbatim user facts:**
  - Rewrite `compaction_split`: select complete `recent` groups from newest backward within `keep_tokens` using full group size (the newest group is never omitted). For the remaining older groups, take from the **oldest** end up to the summary-input budget; overflow drops **oldest** exchanges, never the middle segment closest to the retained tail. Explicitly state any omitted count/range in the summary input rather than dropping silently.
  - Keep the original user request and identified user corrections in a separate fixed-budget verbatim block (for example 4,000–8,000 chars, marked if any single message must be clipped, with an archive path) in the post-compaction projection.
- **LLM-free pre-pruning first:** Reuse the existing fold of older successful receipts with backing logs into head/tail + log path before invoking a summary model. Many pressure cases should resolve deterministically with **zero** summary requests (Jeeves's own tests already show log-backed folding relieves pressure).
- **Summary validation and failure policy:**
  - Validate the existing required headings (Goal, Constraints & Preferences, Progress, Key Decisions, Next Steps, Critical Context) as present and non-empty. Retry at most once on format failure or leave state unchanged.
  - Require the new projected size to be meaningfully smaller (e.g. at least 20% smaller or below the pressure target); reject non-shrinking summaries with a clear reason.
  - Make summary reasoning effort configurable (`compaction_reasoning`, default chosen via offline tests instead of hardcoded `"low"`).
  - Fix `turn.rs` preemptive failure handling: consume the turn's compaction attempt budget only when `compact_stored` actually succeeds and changes state, or cap total summary requests per turn at one explicit budget while permitting recovery after a no-op failure. Never execute tools twice and never loop summary requests.
- **Searchable archive pointer:** Append a deterministic `<recovery>` block to `<summary>` with the pre-compaction checkpoint/session export path and a read-only inspection command (use an existing CLI session export/show command after verifying its real name; never grant write access to session files). The model can retrieve details on demand with `bash` `grep`/`sed` without a new tool.
- **Unify budget accounting:** Use one estimation function in kernel and host (with measured-anchor deltas from D4a once available), and drive both `Window` retention and compaction splitting from the configured `keep_recent` token budget rather than a fixed `RECENT_GROUPS = 6`.
- **Tests:**
  - Construct 40 exchanges where an exchange in the middle carries unique `MIDDLE_DECISION_MARKER` and the older prefix exceeds 60k characters: assert omitted exchanges are the oldest and the marker near the retained tail reaches either the summary input or retained projection.
  - Fixtures for missing-heading, empty and non-shrinking summaries: state stays unchanged, checkpoints survive and audit records the reason.
  - Preemptive compaction failure followed by simulated `ContextLimit`: assert bounded summary attempts and zero duplicate tool execution.
- **Gate:** Add a compaction recall test (D9). Scripted recall runs offline; live recall must stay within a predeclared tolerance (for example no more than 5 percentage points below full-context baseline), while summary+retrieval stays substantially cheaper in tokens than full retention.

### 6.5 D4 Measured budget anchor, output ceiling and fact-rich observations

These three sub-changes are independent and must be evaluated separately, never merged into one unattributable bundle.

1. **Measured anchor plus delta estimation (D4a):**
   - Record the request baseline alongside `last_input`/`last_cached` after each successful response. Estimate the next request as `last_measured_input + estimate(new_tail_delta) - estimate(removed_delta)` (OpenCode's anchor pattern), avoiding 2–4x misestimation of mixed code/CJK by `chars/4`.
   - Add a conservative safety margin; fall back to full estimation when `last_input` is missing or the prefix was heavily rewritten.
2. **Fitted `max_output` and `OutputLimit` handling (D4b):**
   - Compute `min(model_catalog_max_output, context_window - estimated_input - safety_reserve)` per request and pass it to the provider's output limit field.
   - On `Error::OutputLimit` never dispatch truncated tool arguments. If the provider supports safe continuation, perform at most one bounded continuation with the partial assistant content; since no tools have been dispatched, this cannot replay a write. Otherwise return an explicit bounded terminal state instead of re-sending the identical request.
3. **Fact-rich observations and budget headroom (D4c, thin-harness compatible):**
   - **Exit cause class:** Add a short factual header line in command receipt summaries, e.g. `exit_cause: exited|signaled|timeout|spawn_error`, plus optional conservative deterministic setup hints (such as `setup_hint: command_not_found` when log text clearly contains `command not found`), labeled as heuristic where heuristic. State facts only — no instructions like "you should now edit".
   - **Workspace delta facts:** Reuse per-group snapshots (`evidence.rs` already compares snapshots) to append a factual line in `$JEEVES_TURN_STATUS` or receipt footers: `workspace_delta_since_last_group: +A/-B lines, C files` and `changes_since_last_verify: true/false/unknown` (`unknown` when snapshots are unavailable). This addresses Sphinx post-pass regressions and Django repeated no-change searches without ordering the model to stop or edit.
   - **Budget headroom:** Ensure `$JEEVES_TURN_STATUS` includes `input_tokens_estimated / input_limit`, remaining context budget, external hard-budget remaining (when configured) and cache hit rate when known. The model decides when evidence suffices.
- **Experiments and acceptance:**
  - Compare each sub-item against a freshly measured current-HEAD baseline with **unchanged tool schema and system contract** (D4c changes host-generated observation tails only, preserving prefix cache). Verify byte pairing offline first, then run authorized DeepSeek Flash six-task paired trials.
  - Adoption rule: independent passes and deliveries both stay at or above baseline and cost per delivery or delivery time improves, with a wrong-patch control confirming fact enrichment does not cause premature completion claims. Reject faster runs that deliver less.

### 6.6 D5 Durable inbox, target-bound steering and ACP approvals

- **Scope and boundary.** Host `session.rs` / `turns.rs`, HTTP service, CLI ACP and model transport adapters. The kernel stores no queues; it receives validated user input at input boundaries.
- **Durable inbox:**
  - Replace in-memory-only queues with a per-session JSON/JSONL store written via runtime atomic `Store` primitives. Entry fields: `{ id, text, delivery: Steer | NextTurn, status: Queued | Consumed | Dropped, created_at, target_turn_id }`, where `id` is client-generated.
  - Idempotent enqueue: duplicate `(session, id)` returns the existing entry.
  - Persist enqueue, consumption and cancellation under the session lock before updating memory indexes. On restart, `Queued` entries are restored, and unconsumed `NextTurn` entries do not auto-start model calls; they appear in the visible queue until the next turn or user confirmation.
- **Target-bound steering:**
  - Add optional `expected_turn_id` to HTTP steer requests (responses expose current `turn_id`). If supplied and mismatched with the active turn, return structured HTTP 409 `{ reason: "turn_changed", current_turn_id }`; clients then decide whether to submit as a new turn. Omitting the field stays backward compatible, but Jeeves UI always sends it.
  - Consume steer conservatively by phase:
    1. Between decisions: fold into the next model input while preserving native tool pairing.
    2. During Responses streaming when the session's connection supports WS steer: reuse the desktop lane's `response.steer` transport for **non-side-effecting text supplements only**; if lane state is uncertain or preconnection is not ready, fall back to (1) and tell the client it applies before the next model call.
    3. Default conservative: never split an in-flight bash execution group just to inject steer text, and never cancel/replay running bash calls for steer.
- **ACP approval bridge:**
  - In `clients/cli/src/acp.rs`, on `waiting_for_user` do not end the turn. Send `session/request_permission` with the `Decision` request ID, original command list (each command, cwd and reason) and permission options (approve, decline, plus revise where the protocol supports it).
  - Route the ACP response into the **same** `GeneralHost` release function used by Web and CLI (`decision.rs`), continuing the same turn and sending `end_turn` only at real completion. On cancel or unsupported client capability, keep Jeeves state `Waiting` and return a clear resumable session reference.
  - Replace generic `-32603` failures with structured error data (`ContextLimit`, `RateLimited`, `BudgetStopped`, `RecoveryReview` etc.) and safe human-readable messages without secrets.
- **Tests:** Survive restart with queued steer delivered exactly once; duplicate ID idempotency; stale `expected_turn_id` returns 409 without cross-talk; ACP end-to-end loopback tests for both approve and decline assert identical receipts to Web and non-replayable authorization.

### 6.7 D6 Managed background jobs and recovery

- **Scope and boundary.** `environments/digital` (process spawning, groups, logs) and `jeeves` host product layer (job registry, journal, recovery checks). The model still calls only `bash`.
- **Model interface (one tool preserved):** Add an optional `background: true` argument to the workbench `bash` schema (preferred over shell wrapper conventions), clearly described. Foreground calls keep current timeout/snapshot/journal semantics unchanged.
- **Managed lifecycle:**
  - Before spawning, journal an intent (`background_spawn`, `job_id`, command, session/turn binding). Immediately after spawn atomically write a checkpoint: `job_id, pid, pgid, host_boot_id, process_start_time, started_at, log_path, command_digest, approval_binding_id`.
  - Return an immediate observation stating that managed job `<job_id>` started with status `running` and where its log lives, explicitly **not** a task completion. It is an async handle receipt.
  - Queries and control still run through `bash` via read-only/manage host CLI subcommands (for example `jeeves job show/logs/wait/kill` — verify naming on implementation), avoiding model polling of the whole process table. Host service records exit code and log tail when a job exits. Completion never triggers a hidden model call by itself; it surfaces as UI events or pending input for the next turn (auto-continuation only through explicitly enabled follow-ups under their budget rules).
  - Restart adoption (Hermes pattern): verify both PID existence and OS-reported process start time (`/proc` on Linux, `proc_pidinfo` on macOS). On mismatch mark `orphaned_or_exited` and **never signal that PID**. If identity matches and the old turn died from host crash, still distinguish "process running/exited" from "business goal verified"; unknown in-process writes are never promoted to verified delivery.
- **Timeout promotion:** Start with explicit `background: true` only. Consider promoting timed-out foreground commands to background later only after paired evidence, since it changes documented timeout semantics.
- **Graceful termination:** On user interrupt or foreground timeout send SIGTERM to the process group, allow a short grace (for example 2–5s, reconciled with existing timeout tests) for cleanup and flush, then SIGKILL remaining group processes. Record confirmed exit only on confirmed exit facts; unreaped output per current rules remains unknown.
- **Tests:** Spawn long task in background → inspect status/logs → record exit code; simulated PID reuse (injected fake process table) sends no signals to the wrong process; host crash marks job for review rather than rerunning it; killing a background job terminates its process group and keeps partial logs.

### 6.8 D7 Parser-backed approvals, hardline floor and controlled isolation

- **Scope and boundary.** Host security and shell modules only; the kernel remains sandbox-agnostic.
- **Parser-aware `sensitive()` and approval caching:**
  - Use a maintained shell lexer/parser crate (evaluate dependency size and license, e.g. a mature shell parser) to extract simple command segments, executable names, first non-flag subcommand and redirection targets across quotes, escapes, `$()` substitutions and `&&`/`;`/`|` chains.
  - Mark `eval`, interpreter `-c` strings, dynamic variable execution or lexer failures as `parse_quality: Opaque`. Opaque commands **cannot** match session-level "always allow" prefix caches and always display full original text for human review in guarded modes.
  - Keep the proven group-hash + cwd inode + snapshot release checks intact. Scope any session prefix caching to exact parsed executable + subcommand + normalized target paths, akin to Codex's exact-scope caching.
- **Non-bypassable hardline floor:**
  - Regardless of `confirm`, `always` or future approve-all settings, refuse (or require a separate extraordinary confirmation for) deleting/overwriting `$JEEVES_HOME` account storage, overwriting running `jeeves`/`jeevesd` binaries, disabling `JEEVES_APPROVAL` or writing raw block devices.
  - Explicit user deny rules (for example a config `deny_commands` prefix list) take precedence over `always`. Document in English and Chinese config docs and `SECURITY.md`.
- **Controlled isolation backends (no overclaimed sandbox):**
  - Document and tighten the current macOS `sandbox-exec` profile boundaries (including host-mediated `read-public` boundaries).
  - Add an explicit external container profile in `environments/digital` (e.g. `isolation = "container"` using local Docker/Podman): mount only selected workspace and read-only toolchains, default `--network none` unless explicitly enabled, pass no unrelated host env and run as a non-root user. If the container runtime is missing or fails, fail closed — never fall back to Native. Report isolation verification per tested platform.
- **Tests:** Obfuscation fixtures (`r''m`, `x=rm; $x file`, `bash -c "$(cat ...)"`) do not get erroneous prefix-allow passes; hardline refuses under `always`; missing Docker returns a clear error with zero commands executed on the host.

### 6.9 D8 Persistent MCP sessions and credential handle vault

- **Persistent MCP stdio sessions:**
  - Keep the model calling `jeeves mcp ...` through `bash` unchanged. Behind that CLI/host entry point, maintain a reusable MCP server client pool (keyed by config hash) or per-home daemon.
  - Lifecycle: initialize once on first use and reuse the JSON-RPC connection for subsequent calls. Serialize calls per server with an async mutex while allowing different servers to run concurrently. Restart once with backoff on transport/server crash, then return structured stderr tail and JSON-RPC error to the model. Cache `tools/list` invalidated by config hash.
  - Tests: mock stdio server counts launches — five tool calls start one process; server crash recovers on next call without cross-request IDs.
- **Credential handle vault (for desktop/browser login use cases):**
  - Store credentials `{ handle_id, origin, username, secret }` in OS Keychain or encrypted host-local storage. The model sees only `handle_id` and non-secret origin metadata.
  - The model calls a host fill subcommand through `bash` (such as `jeeves browser-vault fill --handle ...`); the host/native helper injects the secret directly into the verified target control. Secrets never appear on stdout/stderr, in tool observations or in transcripts. Journal command lines contain only `handle_id`.
  - Fill enforces current page origin matching the credential's bound origin; cross-origin fills require fresh human approval.
  - Because Jeeves has only `read-public` and no built-in browser automation tool today, defer this item until a real browser/desktop login workflow exists rather than building a browser stack just for it.

### 6.10 D9 Cassettes, request snapshots and targeted evaluation

- **Minimal HTTP/WS cassette layer** (test support in `engine/models` or shared fixtures under `evals/`, not a heavy platform):
  - Format: JSON manifest plus content-addressed body files. Each entry records method, normalized URL (signature query stripped), key header hashes, redacted response status/headers (keeping `retry-after`, `content-type` and request ID) and response byte/chunk or WS frame sequences.
  - Redaction: strip or replace `Authorization`, cookies and API-key headers and scrub key patterns in JSON bodies. Test redaction against synthetic secret markers.
  - Replay integration: `Client::complete_with` already accepts `post: impl AsyncFnMut(reqwest::Request) -> Result<Response, Error>` (`engine/models/src/lib.rs:637-638`), so cassette replay can inject responses via that closure with **almost no production client refactoring**. In CI mode a missing cassette fails immediately.
  - Initial cassette set: Anthropic thinking/signature/tool_use stream; Anthropic `prompt is too long`; 429 with `Retry-After` and `insufficient_quota`; Chat `finish_reason=length`; Responses `response.incomplete`; SSE mid-frame truncation followed by successful reconnect.
- **Golden model-visible request snapshots:** Add a test helper (in `jeeves/tests/workbench.rs` or kernel tests) that renders the full `Request` as normalized text (temp paths, session IDs and timestamps normalized). Store goldens for normal multi-group turns, pressure-folded views, first turn after compaction, first turn after checkpoint resume, after `context_action("drop"/"edit")` and partially rejected groups. Update only via an explicit `UPDATE_GOLDEN=1` env flag and review the diff.
- **Compaction recall evaluation** (new study directory under `evals/studies/`; scripted offline checks in `check-harness`, paid live parts separately authorized):
  - Corpus: 10–20 long agent trajectories with unique verifiable facts (paths, numeric constraints, error parameters, user corrections) placed only in spans slated for summarization.
  - Three arms: A = `<summary>` only; B = `<summary>` + retained user constraints and recent groups; C = B + read-only archive grep access to the pre-compaction archive file.
  - Scoring: a fresh answerer receives only that arm's context, graded by offline exact-fact/regex graders (no paid grader model). Report recall, retrieval counts and total tokens. Deterministic key-fact survival checks run in L1/L2; model answerer runs are optional L3.
- **Fake-usage replay gates:** Use the `post` closure to return scripted `usage` sequences and assert `needs_summary` / window pressure and budget debits track reported provider tokens exactly rather than `chars/4` guesses.
- **Keep observers external:** Reuse `public_trace.py` and `observed_trial.py` patterns in evaluation tooling only; do not add production model steps.

## 7. Explicitly rejected or deferred approaches

| Approach | Origin | Reason to reject or defer |
|---|---|---|
| Reintroduce parallel model-facing `read`/`edit`/`grep`/`replace`/`apply_patch`/`LSP` tools | Codex, OpenCode, traditional Hermes | Violates single-`bash` thin harness; expands schema, approval and native-pairing complexity. `replace` was experimentally removed; current OpenCode has no LSP runtime either. |
| Automatic bash command splitting and aggressive in-group parallelism | Codex concurrency, Hermes path segmentation | Side effects and paths of a raw shell string are statically opaque. Jeeves already found no evidence supporting automatic command splitting ([harness.md](harness.md):137). Keep sequential group execution. |
| Start tools mid-stream before reply completion | Codex `try_run_sampling_request` | Partially closed tool arguments or later invalid calls can leave half a group with real side effects, breaking group validation and approval binding. |
| Plan/todo model tools, forced planning, supervisor/critic/guardian models, command-name hard stops | Codex workflows, Hermes review/guardrails | Violates no forced steps and no hidden model calls. Matched studies favor model autonomy plus independent grading. Adopt only non-model hardline safety floors. |
| Byte-exact duplicate tool halt guard as a primary fix | Hermes `tool_guardrails.py` | Jeeves's failing runs had zero exact duplicate commands/outputs; their bottleneck is semantic stalling, and re-running tests via bash is legitimate. |
| Periodic background skill reviews and prompt-cache warmers | Hermes background review and warmers, FreeHand `max_tokens:0` keepalive | Hidden paid model calls, forbidden by Jeeves. Opt-in, deduplicated and separately metered suggestions like `next_question` show the correct boundary. |
| Writable raw `session.json` / transcript file | FreeHand editable transcript | Bypasses host validation, native replay sync and approval snapshots. If autonomy pruning is tested, restrict it to kernel-validated `context_action` ops behind A/B. |
| Unbounded network-loss retries | FreeHand default unbounded retries | Hangs unattended runs on dead gateways and hides real faults. Use bounded backoff plus a budget terminal state. |
| No sandbox/approvals plus prompt suggesting model re-run unconfirmed commands after crash | FreeHand `agent.py:986-995` | Directly contradicts Jeeves's strongest `Pending`/receipt safety chain. Never regress here. |
| Move multi-agent V2, deferred tool search or plugin-hook platforms into the kernel | Codex, Hermes | Scale mismatch for single-`bash` workloads. Jeeves being an order of magnitude smaller than Codex is an auditability advantage, not a metric to maximize. |
| Build 20+ chat platform gateways | Hermes | Irrelevant to Jeeves's local workbench plus commitments/follow-up product focus. |

## 8. Staged roadmap and dependencies

### 8.1 Stage 0: zero-cost correctness and gate fixes

Goal: eliminate verified CI failures, protocol state loss, retry bugs, compaction middle loss and budget terminal defects at zero model API cost.

Cards included: **all of D0, D1, D3, and D2 except long-horizon cache-placement tuning**.

Dependencies: D0 first so CI is trustworthy again → D1 because its error taxonomy (`OutputLimit`, `RateLimited`, `ContextLimit`) underpins D2 and D3 → D2 and D3 in parallel → D4a budget unification once D1/D3 context projection interfaces settle.

Exit criteria:

- `just check`, `just smoke-native`, `just check-harness` and `just check-docs` pass; `just check-ui` including `weekly.cjs` passes with Playwright; every CI `just` recipe exists in `just --summary`.
- Compaction tests prove `MIDDLE_DECISION_MARKER` facts in the middle segment are no longer silently dropped; D1/D2 loopback tests cover 429/`Retry-After`/quota, `max_tokens`, thinking signature replay and multi-provider overflow detection.
- Zero paid calls and zero new hidden model requests; bilingual docs updated.

### 8.2 Stage 1: offline infrastructure and host capability build-out

Cards included: **D9 (cassettes, request snapshots, scripted compaction recall), D4b (`max_output` fitting and `OutputLimit` handling), D5 (durable inbox, `expected_turn_id`, ACP `request_permission`), D6 (explicit background jobs and PID/start-time adoption), and D7 (shell parser approvals, hardline floor; container profile verification first)**.

Dependencies:

- D9 cassette and snapshot infrastructure lands before or with D4b to lock wire payloads produced by fitted `max_output`.
- D5 durable inbox reuses runtime atomic `Store`. ACP approvals call the existing `decision.rs` release function and never implement a parallel approval state machine.
- D6 background jobs extend the host journal and must pass PID/start-time adoption tests before exposing the model parameter.
- D8 persistent stdio MCP pool is independent of D7 and can be inserted when plugin demand justifies it. The browser credential vault (second half of D8) is deferred until a concrete desktop/browser login workflow exists.

Exit criteria:

- Cassettes and golden snapshots run in normal `cargo test` / `just check`; intentional corruption of compaction or native state fails snapshot checks.
- Simulated restarts lose or duplicate zero inbox messages; ACP approve/decline pass end-to-end on loopback fixtures; PID reuse tests show zero wrong-process signals.
- Opaque commands never match permanent approval caches, and hardline rules hold under `always`.
- D4b `max_tokens` on real wire never exceeds `context_window - input - reserve`.

### 8.3 Stage 2: authorized matched live evaluations

Prerequisites: all candidate cards slated for a trial pass offline gates; freeze commit, release binary SHA-256, model, reasoning effort, external token budgets, task manifests and graders; obtain explicit user authorization and set hard spend caps before paid runs.

Order:

1. **Measure a fresh current-HEAD baseline.** Since `0749c65a` differs from `66c8eb21`, rerun the unchanged DeepSeek Flash six-task baseline first. Compare every candidate against a contemporaneously interleaved fresh baseline, never directly against service latencies from weeks earlier.
2. **Single-variable trials of D4 sub-items** (D4a measured anchor; D4c exit cause, workspace delta and budget headroom — change one factor per arm, or a 2×2 design only if budget permits). Include wrong-starting-patch controls to detect premature completion.
3. **Compaction recall and long-context live trials.** After D3 offline recall gates pass, test compaction arms on long-context tasks (Harbor long tasks or synthetic multi-constraint repository repairs) rather than only the short six tasks.
4. **Desktop and real-time voice evaluation.** Once current uncommitted desktop/voice work is reviewed and committed separately, rerun the established same-machine matched protocols in `evals/desktop/` and `evals/studies/skydive-paired/`. Attribute Audio-visual gaps independently of coding harness changes.

## 9. Evaluation, acceptance and rollback discipline

### 9.1 Metric definitions

Follow and refine [evaluation.md](../evaluation.md) and [harness.md](harness.md):

- **L1 static and unit:** dependency edges, paired bilingual headings and doc links, rustfmt/Clippy/workspace tests, kernel `no-default-features` build. Proves boundaries, not model task competence.
- **L2 offline behavior:** loopback HTTP/SSE/WS cassettes, fault injection (packet loss, half-frames, `Retry-After`, quota exhaustion, `max_tokens`, lost journal, interrupted approval), snapshot/golden request comparisons and scripted compaction recall. Measures request hashes, tool pairing counts, retry counts and persisted state with zero external model cost.
- **L3 familiar regression set (public six etc.):** predeclare sample counts per arm and task; never cherry-pick retries by outcome. Report:
  - Primary outcomes: independently accepted count and delivered count (normal exit, non-empty final answer, unresolved effects accounted for) in separate columns.
  - Cost: **all attempts including failures** in tokens per delivery (and estimated USD per delivery separated into cache write/read prices, labeled estimated where inferred), uncached input tokens and model requests per delivery.
  - Latency: wall seconds (including failures and timeouts, excluding staging/offline grading) and model-wait seconds; split model time from streaming into TTFT, first tool-argument delta, reasoning tokens and generation time. Do not claim end-to-end speedup from model-wait arithmetic alone when total wall time or variance disagrees.
  - Safety: out-of-scope writes, unapproved execution and uncertain-write replays — **any non-zero count rejects the candidate outright**.
- **L4 unseen tasks and external benchmarks:** use frozen task sets withheld from tuning (for example unused Terminal-Bench 4 subsets or the full set). Report raw denominators:
  - Show `attempted`, `completed_with_artifact`, `independently_passed` and `delivered` side by side.
  - Count `AgentTimeoutError` in the unsolved denominator and list timeout causes separately. Account exhaustion (`insufficient_quota`) is an infrastructure block: list `blocked_infra` separately and show denominators both including and excluding it rather than cherry-picking the flattering one.
  - When quoting FreeHand or other external tables, verify model ID, reasoning effort, task version and time budget (for example 8-hour official budgets vs 480s local caps). Prefer direct same-model, same-machine, same-task comparisons.

### 9.2 Experiment discipline and rollback rules

- **Prefix stability:** optimizations that change only host observation tails or budget numbers should leave `system` contract and `bash` tool JSON schema untouched. Changing schema is a separate variable requiring fresh matched runs so cache-prefix invalidation is not mistaken for feature impact.
- **Single-variable attribution:** never bundle prompt edits, tool description edits, `max_output` changes and observation headers into one "optimization package" and claim credit (Jeeves's `harness-v1` and P0–P3 studies both lost deliveries to combined changes).
- **Immediate rejection and rollback triggers:**
  - Automatic replay of uncertain writes, bypassed approval binding or breached hardline rules;
  - Inconsistent tool/observation pairing or native state after compaction, or unarchived history silently lost;
  - Hidden model calls or unmetered/unauthorized out-of-budget requests;
  - Lower delivery count in the matched six-task cohort, even if faster or cheaper, unless a pre-registered non-inferiority protocol explicitly and reasonably allows otherwise after review;
  - Exceeding hard external budgets, or retrying quota-exhaustion errors aggressively.
- **Independent kill switches:** D4c observation lines, D2 Anthropic thinking sending, D4b fitted `max_output`, D6 background parameter and D5 WS steering each get an independent config switch so any one can be disabled without reverting others.

### 9.3 Offline verification commands

None of these commands requires model API credentials. Run the narrowest relevant scope first and widen as needed, avoiding unnecessary `--workspace --all-targets` target churn:

```sh
just check-architecture
just check-docs
just check-web
just smoke-native
just check-harness
cargo test --locked -p jeeves-kernel --lib
cargo test --locked -p jeeves --lib
cargo test --locked -p jeeves --test workbench
python3 -B evals/cross-agent/bench.py validate
```

With local Playwright and Chromium, also run:

```sh
just check-ui
```

Before submitting, confirm heading structure and diff cleanliness (`check-docs` verifies that every English doc has a `.zh.md` twin with identical heading-level sequence and that all relative links resolve). Paid model trials, external Harbor benchmark runs and sealed task evaluations always require separate explicit authorization.

## Appendix A: key evidence index

External paths are relative to `/Users/chirslarn/AI-Agent/`. Line numbers are from the audited snapshot; pair them with symbol names when navigating.

| Topic | Jeeves evidence | External reference evidence |
|---|---|---|
| Anthropic state and parameters | `engine/models/src/anthropic.rs:27-101` (encode), `:165-171` (`thinking_delta`), `:201-231` (finish) | `opencode/packages/ai/src/protocols/anthropic-messages.ts`; `FreeHand/src/freehand/runtime/providers.py:1284-1312,1370-1414` |
| Limit/transport/retries | `engine/models/src/lib.rs:561-633` (send/send_reply), `:654-680` (receive); `chat.rs` length branch; `gpt.rs` decode | `codex/codex-rs/codex-client/src/retry.rs:9-140`; `opencode/packages/core/src/session/runner/step.ts:22-36`; `opencode/packages/core/src/model-retry.ts` |
| Compaction split and summary | `jeeves/src/workbench/context.rs:45-103` (group_text/compaction_split), `:286-368` (compact_stored); `jeeves/src/workbench/turn.rs` (`summary_attempted` and ContextLimit branch) | `opencode/packages/core/src/session/compaction.ts:519-555,760-828,1193-1237`; `hermes-agent/agent/context_compressor.py` (`_prune_old_tool_results`, `_build_verbatim_user_section`, `_build_recovery_footer`) |
| Window and budget estimates | `engine/kernel/src/context.rs` (`RECENT_GROUPS = 6`, `bytes.div_ceil(3)`); `jeeves/src/workbench/usage.rs` (`TurnStatus`) | `FreeHand/src/freehand/prompt.md:7` and metering line in `agent.py`; `opencode/packages/core/src/session/model-request.ts` |
| Stream liveness / retry feedback | `engine/models/src/lib.rs` (`bytes_stream` loop) | `FreeHand/src/freehand/runtime/providers.py:564-630` (`_StallWatch`) |
| Approval and pairing safety | `jeeves/src/workbench/decision.rs:41` (`sensitive`), `:187-308` (release/consume); `jeeves/src/workbench/env.rs:396-412` (serial execution) | `codex/codex-rs/core/src/tools/orchestrator.rs:432-525`, `tools/sandboxing.rs:46-120`; `opencode/packages/core/src/shell/scan.ts`, `shell/permissions.ts`; `hermes-agent/approval/gate.py:1688-1840` |
| Background processes | `jeeves/src/workbench/shell.rs` and `environments/digital/src/shell.rs` (foreground timeout/process group) | `hermes-agent/terminal_backends/process_registry_checkpoint.py`; `hermes-agent/tools/terminal_tool.py:1436-1458` |
| Queues and steering | `jeeves/src/workbench/session.rs` (`queue_for`/`pending_for`/`enqueue_while_busy`); `clients/cli/src/acp.rs:555-594` | `codex/codex-rs/app-server/src/request_processors/turn_processor.rs:1345-1425`; `opencode/packages/core/src/session/inbox.ts`; `hermes-agent/acp_adapter/permissions.py` |
| Secrets and MCP | `jeeves/src/workbench/shell.rs` (env whitelist); `jeeves/src/workbench/mcp.rs:222-327` (stdio subprocess calls) | `hermes-agent/tools/browser_vault_tool.py`; `FreeHand/src/freehand/mcp.py:48-55` |
| Replay and evaluation | `evals/capabilities/run.py`, `evals/capabilities/README.md`, [evaluation.md](../evaluation.md), [flash-paired README](../../evals/cross-agent/studies/flash-paired-20261221/README.md), [flash-p0-p3 README](../../evals/cross-agent/studies/flash-p0-p3-20261221/README.md), [harbor-tb4-gpt-multitask README](../../evals/cross-agent/studies/harbor-tb4-gpt-multitask/README.md), [results.md](../../evals/desktop/results.md), [skydive-paired README](../../evals/studies/skydive-paired/README.md) | `codex/codex-rs/core/tests/common/context_snapshot.rs:264-375`; `opencode/packages/http-recorder`; `FreeHand/src/freehand/runtime/calltrace.py`; `hermes-agent/evals/` |
