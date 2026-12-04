# Configuration reference

English | [简体中文](configuration.zh.md)

## Two layers

The `[runtime]` table in `<home>/profiles/jeeves.toml` supplies behavior defaults. Use TOML booleans, integers, strings and arrays. A saved settings patch overrides supported values within the permission profile.

The cockpit menu provides account, device and service connection management. Operators configure models, runtime limits and tool permissions through the CLI or Runtime management interfaces.

Environment variables supply startup defaults. `jeeves-config`
reads them once at process start and never again. Jeeves **does not read any
`.env` file** (only the Lark gateway entry point does, see below) — source one yourself before launching
(`set -a; source .env; set +a`). Runtime changes go through `config/write`
(persisted to `<home>/settings.json`, surviving restarts).

## Model profiles and their keys (`<home>/models.json`)

Providers are **pre-adapted in code** (`PROVIDERS` in `jeeves-model`; the list is in the
`JEEVES_PROVIDER` row below); all a user does is pick one and supply a key:

```
/model                       list configured profiles (★ marks the active one)
/model add ds deepseek deepseek-flash --env DEEPSEEK_API_KEY
/model use ds                switch (no need to retype the key)
```

Use `/model` in the REPL to manage profiles in `<home>/models.json`. Management clients use the `model/*` protocol. Keys go to the OS keychain first, falling back to
`<home>/secrets.json` (0600); `--env VAR` reads the environment and stores
nothing. `model/save` reports **where the key actually landed** (`keychain` /
`file` / `env:VAR`). Switching takes effect immediately: it rewrites Settings and
re-resolves the provider. Removing the active profile restores the model configuration
from startup. A custom endpoint uses a provider from the model catalog so the runtime
knows its wire protocol. Repair unreadable profile, settings or vault files before
saving changes. Startup can still use its defaults.

**Can this model see images? Declare it when you add the profile**, instead of
being told by an error later:

```
/model add ds deepseek deepseek-v4.1-flash --env DEEPSEEK_API_KEY --vision
```

- no flag: follow the vendor's catalog row (the vendor's **default** model);
- `--vision`: this model sees images even though the vendor's default does not;
- `--no-vision`: this model is text-only even though the vendor's default sees.

When one vendor ships both kinds (`deepseek-v4.1-flash` beside
`deepseek-v4-pro`), the profile is the only layer that can be right. The file
form is `"vision": true` on that profile in `models.json`; to change the
**whole vendor**, edit `models-catalog.json` instead (see "The model catalog").

**Only a human can change any of this**: the model has no `model/*` tool and
never sees a key.

When you replace a stored model key, the previous key stays active until Jeeves saves the updated profile. If the runtime stops mid-change, it reads a local record on startup or on the next profile edit and removes the unused key. An interrupted deletion resumes the same way. If the credential service is still busy or refuses deletion, Jeeves reports the failure and keeps the record for retry. The record contains only profile and storage references. A keychain error reports the operation status without returning the helper’s output or the credential.

## Model routing (`<home>/model-routes.json`)

Instead of picking the model yourself, let the server pick it per turn —
a tier abstraction ("You don't pick the model, the task does"):

```json
{
  "mode": "auto",
  "routes": { "reasoning": "ds-r1" }
}
```

- `mode: "fixed"` (the default — a missing or broken file also means fixed)
  keeps the active profile for every turn; routing never intervenes.
- `mode: "auto"` picks a **tier** per turn, then maps tier → profile id:
  token estimate over half the chat profile's context window → `reasoning`;
  otherwise `chat`. Messages in the ambiguous band (≥2k tokens, under half
  the window) additionally ask the cheap small-model once ("is this deep
  reasoning?"); any failure or vague answer falls back to the L0 answer
  (fail-open).
- Missing tier entries fall through a default chain: `reasoning`/`fast` →
  `chat` → the active profile. A route pointing at a deleted profile falls
  back to the active profile and says so in `TurnMeta.routeReason`.
- Editing: REPL `/route`, `/route auto|fixed`, `/route set <tier> <id>`
  (the file is re-read every turn — changes take effect immediately).
- Routing is a **server-side policy**: the model has no tool to switch its
  own model, and the human's active profile always wins.

Routing is transparent about itself: `TurnMeta.routeReason` records
`auto:reasoning → ds-r1` or `fallback: …` whenever a choice or a fallback
actually happened; the dashboard footer prints it.

### Fallback models

`"fallback": ["profile-id", …]` in the same file lists backup profiles for the main
conversation model, tried in order. It works in both `fixed` and `auto` mode.

- A call moves to the next profile only after the current provider's own retries give up,
  and only on errors another provider can fix: HTTP 429, 5xx, 401, 402 or 403, a network
  failure, or a stream that broke before any text was shown. Context overflow and other
  request errors are reported as before.
- Once text has reached the person, the turn never switches, because a second answer would
  print after the first.
- Each switch sends a `turn/retry` notification whose reason starts with
  `switching to fallback <id>`. Later calls in the same turn start at the profile that
  answered; the next turn tries the main profile again, unless it failed 3 times in a row,
  in which case later turns skip it for 60 seconds and announce the skip.
- Encrypted reasoning, private thinking and signed tool calls stay with the provider endpoint, wire and model that issued them. After a restart the Runtime locates that route in the configured chain. If it is unavailable, or an older checkpoint lacks its origin, the turn reports the issue before contacting a model. A new turn can start from the visible conversation.
- A request with an image skips backups whose profile cannot see images.
- Usage is recorded under the provider and model that answered.
- Each HTTP attempt gets a durable dispatch record. A missing token count remains unknown. A task with a token cap pauses further model contact until the person reviews the unknown usage and resumes the task.
- Only the main conversation model falls back. Routing, summaries, memory and screen
  calls keep their own model.
- Unknown ids and profiles that repeat the model already in use are skipped with a line on
  stderr. Saving the tier table (`/route`, `model/routes/save`) keeps the list.

### A task can declare its tier

`task/create` and `turn/start` both accept `tier` (`fast` / `chat` / `reasoning`):

- **A declaration beats the mode**: even with `mode: "fixed"`, a task or a
  caller saying `reasoning` runs this turn on the reasoning profile — fixed is
  the default policy, not a veto;
- A task's declared tier is stored on the task row and every round of that task
  reuses it — no need to repeat it per turn;
- A mistyped tier is an error on the spot, never a silent `chat` (that would put
  the bill on the wrong model).

## Inbound webhooks (`<home>/webhooks.json`)

Another system knocks, Jeeves runs one turn (CI failure, form submitted, payment
landed…). Without this file there is **no door at all** (404), and the model
never learns the hook exists:

```json
{"hooks": [{
  "name": "deploy",
  "secret": "env:JEEVES_HOOK_SECRET",
  "prompt": "Production is unhappy — handle this event:\n{{payload}}",
  "tier": "reasoning",
  "signature": true,
  "limit": 6,
  "callback": "https://ci.example.com/jeeves/hook-result"
}]}
```

- `POST /api/webhook/<name>`; the `X-Jeeves-Secret` header must match `secret`
  (`env:VAR` is read per request; unreadable = refuse, never degrade to an
  empty string). Wrong or missing is always 401;
- This route sits **outside** the dashboard token layer on purpose: the calling
  machine has never heard of `JEEVES_OPS_TOKEN`; what it proves is that it knows
  this hook's secret. In return a hook can only **hand over one message** — it
  cannot read state or start a second turn;
- Unknown name, `enabled: false`, no config file — all three are 404 (the door
  does not exist, and its existence is not revealed);
- `{{payload}}` is replaced by the raw request body; without the placeholder the
  body is appended to the prompt (silently dropping a body would be worse);
- The turn is still an ordinary turn: tools keep their approval cards, and
  nobody is at the keyboard — destructive tools time out and are denied.
  A webhook adds no capability;
- The answer is a `RunResponse` (`turnId` / `reply` / `model` / `provider` /
  `routeReason`) — the same shape as the task API (pushed to the callback in async
  mode).

Set `RUNTIME_ORIGIN` in the following examples to the private Runtime origin. On a source
installation started with `just local-up`, use the assigned loopback port from
`<home>/runtime-endpoint.json`. On Kubernetes, use the tenant's private Runtime Service.

For a signed connector feeding recurring work, declare `event_type` instead of the prompt,
enable `signature` and use `event_fields` to declare the names and types made available for
review and filtering. Supported types are `string`, `integer`, `boolean` and `stringArray`.
For example, a connector can publish a message reference and a list of attachment media types.
The signature uses the same headers. The JSON body contains `eventId`, `occurredAt` (ISO time
with offset), `previousCursor` (null for the first event), `cursor` and `fields`.
A 202 acknowledgement is sent after the inbox and cursor transaction. A 409 means the
producer must check its previous cursor or event identity. Downstream callbacks and prompt
execution are unavailable in event mode.

### Three optional fences

- **`signature: true` — no replays.** The request must carry `X-Jeeves-Timestamp`
  (epoch seconds) and `X-Jeeves-Signature` =
  `hex(HMAC-SHA256(secret, "<timestamp>.<body>"))`. A timestamp more than ±300s
  away from our clock → 401; the same signature seen twice inside the window →
  409. The other side verifies with tools it already has:

  ```bash
  BODY='{"status":"failed"}'; TS=$(date +%s)
  SIG=$(printf '%s' "$TS.$BODY" | openssl dgst -sha256 -hmac "$JEEVES_HOOK_SECRET" -r | cut -d' ' -f1)
  curl -X POST "${RUNTIME_ORIGIN}/api/webhook/deploy" \
    -H "x-jeeves-timestamp: $TS" -H "x-jeeves-signature: $SIG" -d "$BODY"
  ```

  **Retries must be re-signed** (a new timestamp): each signature is accepted once.
  Without `signature`, plain `X-Jeeves-Secret` still works — it proves "knows the
  secret" and **cannot refuse a replay** (the same request runs a second turn).
  That difference is why the signature exists.
- **`limit: N` — rate.** At most N accepted requests per rolling minute per hook;
  only requests that pass auth are counted (guessing secrets does not burn the
  budget), and going over answers 429 + `Retry-After` seconds. The counter is
  per-process: a restart clears it, multiple processes do not share it.
  `limit: 0` is refused at load ("configured but can never pass" is a typo, not
  a policy).
- **`callback: "https://…"` — async.** The caller gets `202` +
  `{"accepted":true,"hook":…}` at once; the turn runs in the
  background and its result is POSTed to that URL:
  `{"hook","ok":true,"result":RunResponse}` or
  `{"hook","ok":false,"error":{code,message}}`. Three attempts (1s and
  2s apart), **no queue**: if all three fail (or the process dies first) that
  delivery is lost — the answer itself is in the session history and is not gone.
  A callback must be an http(s) URL, or loading fails loudly.

## Task API (`POST /api/run`)

"One turn in, one JSON answer out" for programs: the body is `TurnStartParams`
(`TurnStartParams`), no streaming, and it returns when the turn ends:

```bash
curl -sS -X POST "${RUNTIME_ORIGIN}/api/run" \
  -H "Authorization: Bearer $JEEVES_OPS_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"message":"Summarise yesterday in three points","tier":"reasoning"}'
```

- The dashboard keeps SSE (a person wants to watch the words arrive); this
  endpoint is for CI / cron / another agent;
- It takes the same Bearer: it is part of the private Runtime API;
- `model` and `routeReason` are the visible proof that the tier pin took effect.

## Invalid values fail at startup

`Settings::validate` runs once, **after** the environment and
`<home>/settings.json` are merged, and a bad value aborts the process with the
variable named in the message — a misconfiguration should not quietly become a
default that only surfaces later as strange behaviour. The same bounds table
(`BOUNDS` in `jeeves-config`) validates `config/write` patches, so the two entry
points cannot disagree.

| Variable | Range |
|---|---|
| `runtime.max_tokens` | 0 or 128 – 200000 |
| `runtime.history_turns` | 0 – 1000 |
| `runtime.context_window` | 1024 – 10000000 |
| `runtime.compact_threshold` | 0.05 – 0.95 |
| `runtime.tool_result_total_chars` | 0 – 4000000 |
| `runtime.tool_result_max_chars` | 0 – 1000000 |
| `runtime.ledger_inline_max` | 1024 – 1048576 |
| `JEEVES_MAX_TURNS` | 0 – 64 |
| `JEEVES_TASK_WORKERS` | 1 – 8 |
| `JEEVES_HOME_MAX_MB` | 0 – 10000000 |
| `runtime.tool_result_keep_recent` | 0 – 50 |
| `runtime.turn_token_budget` | 0 – 2000000 |
| `runtime.resume_max_age_minutes` | 0 – 10080 |
| `runtime.consolidate_every` | 1 – 1000 |
| `runtime.retrieval_top_k` | 1 – 100 |
| `runtime.llm_timeout_secs` | 1 – 3600 |
| `runtime.llm_retries` | 0 – 5 |
| `runtime.thinking_budget` | 0 – 200000 |
| `runtime.goal_max_rounds` | 1 – 20 |
| `runtime.exec_timeout_secs` | 1 – 3600 |
| `runtime.exec_foreground_timeout_secs` | 1 – 3600 |
| `runtime.approval_timeout_secs` | 5 – 3600 |
| `runtime.skill_index_tokens` | 32 – 2000 |
| `runtime.skill_body_tokens` | 64 – 8000 |
| `runtime.context_warn_ratio` | 50 – 99 |

`runtime.approval` must be `never` or `on-request`, `runtime.soul_mode` one of `auto` / `thin` / `full`, `runtime.tool_policy` one of `deferred` / `eager`. `runtime.exec_allow` is checked too: at most 64 rules, each non-empty, no newlines,
at most 200 characters. An **empty** allowlist is valid — it means "allow
nothing", which is the default.

## Core variables

| Variable | Default | Purpose |
|---|---|---|
| `JEEVES_HOME` | `./.jeeves` | state directory: state.db, SOUL.md, skills/, traces/, outbox/, mcp.json, settings.json |
| `JEEVES_PROVIDER` | `anthropic` | provider: anthropic / openai / deepseek / gemini / kimi / glm / minimax / xai / openrouter / opencode_zen / opencode_go / ollama. **Only** the fallback when no profile is configured (that is how local models start zero-config); models and keys live in `<home>/models.json` |
| `runtime.llm_timeout_secs` | `120` | seconds a model call may go silent (connecting, or between streamed chunks); a reply that keeps streaming is never cut off. Connecting is capped at 30 |
| `runtime.llm_retries` | `2` | retries on 429/5xx/network hiccups — exponential backoff (500ms, capped at 8s per wait, 30s total), **announced every time**, never a different provider; `0` disables |
| `runtime.thinking_budget` | `0` | Anthropic Messages thinking for the main model. `0` uses the model default. A value from 1024 to below the request output allowance sets a manual budget on supported models or enables adaptive thinking on Claude 5.5 and MiniMax M3 models. Thinking counts as output. |
| `runtime.goal_max_rounds` | `5` | how many rounds a goal may continue for; on overrun the status is `round-limit` and the miss is reported honestly |

## Behavior knobs

| Variable | Default | Purpose |
|---|---|---|
| `runtime.max_tokens` | `0` | optional ceiling on the automatic output allowance. `0` uses the [model catalog](#the-model-catalog-models-catalogjson) and available context |
| `runtime.history_turns` | `12` | working-memory window **ceiling**: only the last N turns enter the prompt (older turns are folded into a rolling summary, not dropped) |
| `runtime.context_window` | provider default | override the context-window estimate (local models differ wildly; the table holds common defaults) |
| `runtime.compact_threshold` | `0.8` | start compacting at this fraction of the window — tokens are the real gate, turns are the ceiling |
| `runtime.tool_result_total_chars` | `200000` | per-turn cap on the total size of tool results; over it the **oldest** results are replaced with stubs, newest kept whole (`0` disables) |
| `runtime.tool_result_max_chars` | `30000` | a single result must exceed this to be stubbed (`0` disables) |
| `runtime.ledger_inline_max` | `32768` | ledger payloads above this (bytes) are written under `<home>/ledger/` and the row keeps a pointer plus digest — one turn should stay one readable row |
| `JEEVES_MAX_TURNS` | `0` | per-tenant cap on turns running at once across all sessions; a turn over the cap is refused with an error, never queued (`0` = no cap) |
| `JEEVES_TASK_WORKERS` | `1` | how many human-started tasks run side by side; each holds a lease, see [task workers](operations.md#task-workers-and-leases) |
| `JEEVES_HOME_MAX_MB` | `0` | MB; once the home directory is this large new turns are refused, while reads, export and cleanup keep working (`0` = no cap) |
| `runtime.tool_result_keep_recent` | `3` | how many of the newest results are never stubbed (trimming is oldest-first) |
| `runtime.turn_token_budget` | `0` | Token budget for one turn. As measured usage plus the next estimated input approaches the budget, the model can report progress without tools. `0` disables the budget |
| `runtime.resume_max_age_minutes` | `60` | minutes; an `open` turn checkpoint older than this is marked `abandoned` at startup instead of resumed (`0` = always resume) |
| `runtime.consolidate_every` | `6` | run consolidation every N new turns |
| `runtime.retrieval_top_k` | `4` | maximum matching facts per turn |
| `JEEVES_SKILL_DIRS` | — | colon-separated extra skill directories (besides `<home>/skills`); their skills are built-in in the dashboard's Settings (greyed out, read-only) |
| `JEEVES_MCP_CONFIG` | — | colon-separated extra mcp.json files (besides `<home>/mcp.json`); their servers are built-in in Settings (greyed out, read-only) — the user's file wins on a same-named server |

## Prompt shape and the context meter

| Variable | Default | Purpose |
|---|---|---|
| `runtime.soul_mode` | `auto` | `thin` / `full` / `auto`: how much built-in scaffolding wraps `SOUL.md` |
| `runtime.skill_index_tokens` | `200` | cap on the always-present skill catalog (name plus one line each) |
| `runtime.skill_body_tokens` | `1200` | cap on one selected skill's body; beyond it, `read_page` returns the rest |
| `runtime.tool_policy` | `deferred` | Start with permitted workspace tools, `find_tools`, and explicitly enabled, permitted subagent delegation. The reader accompanies readable catalog entries. Discover other schemas by name or keyword. Set `eager` to include them all from the start. |
| `runtime.context_warn_ratio` | `85` | percentage of the window at which the meter shows a notice |

The system prompt is two halves: a **stable prefix** (soul plus model identity) and a
per-turn tail (day-granular clock, todo list, memory hits, skill catalog, rolling summary).
Anthropic gets an explicit `cache_control` boundary between them; the wires with automatic
prefix caching only need the prefix not to move. Token accounting records
`cache_read_input_tokens` and `cache_creation_input_tokens`, so the hit rate is a number
rather than a belief.

`thin` and `full` only decide which built-in text **seeds** `SOUL.md` and which an
**untouched** default becomes — a soul the user edited is returned as written, in either
mode. Tool activations last for the session in memory and take effect on the next model request.

## Per-turn tool-result budget

History has a sliding window and a token budget; the turn itself did not. `run_command`
caps itself at 8000 characters and `search_web` caps each snippet at 400, but **MCP tools answer to
nobody** — ten calls returning 50k characters each put half a million characters into a
single request.

When the total size of a turn's tool results exceeds `runtime.tool_result_total_chars`, the
oldest results are replaced with a stub (newest kept whole): the full text goes to `<home>/spill/<date>/`,
and the context keeps the head and tail — **complete lines only** — plus
`…（结果共 N 字符，已截断，省略了 M 行；完整输出在 spill/…）`.

* Only results above `runtime.tool_result_max_chars` are touched. A hundred medium results
  overflowing the cap cost more in files than the context they save, so that case is
  logged on stderr and left alone.
* Never half a line — half a JSON object reads worse than one line fewer.
* A failed spill still stubs (without promising a path it does not have) and never turns
  a successful call into an error.
* Tools that budget themselves (`run_command`) are skipped; the pass is idempotent.

## Running commands

| Variable | Default | Purpose |
|---|---|---|
| `runtime.exec_enabled` | `0` | enable the `run_command` tool (off = the model never sees it). A switch saved with `config/write` overrides the variable and applies from the next request |
| `runtime.write_enabled` | `0` (`1` in the dashboard) | enable the `write_file` / `edit` / `apply_patch` tools (off = the model never sees them). Writable boundary: the chosen workspace, system temporary directories and configured extra roots in ordinary sessions, or the managed task worktree; with no folder chosen nothing can be written |
| `runtime.delegate_enabled` | `0` | enable the `delegate_task` tool (a subagent gets its own context; it cannot delegate again). Also a Settings switch, same override rule |
| `runtime.exec_allow` | — | allowlist, comma separated, trailing `*` wildcards (`cargo test,git status,ls *`); a `*` rule covers plain arguments only, never `;`, `&&`, pipes, redirects or `$(...)`. Empty = deny everything |
| `runtime.exec_timeout_secs` | `30` | per-command timeout in seconds |
| `runtime.exec_foreground_timeout_secs` | `120` | foreground `run_command` ceiling in seconds. The smaller of the two timeouts applies. |
| `runtime.approval` | `never` (`on-request` in the dashboard) | what to do when the allowlist does not match: `never` = refuse, `on-request` = ask (no answer = refusal). Never applies to the deny list or the sandbox |
| `JEEVES_WEB_PUSH_CONTACT` | unset | VAPID contact URI (operator mailto or HTTPS URL). Enables enrollment for [task approval notifications](protocol.md#task-approval-notifications). |
| `runtime.approval_timeout_secs` | `120` | seconds to wait for an answer before treating it as a refusal |
| `runtime.exec_network` | `0` | let sandboxed commands reach the network. **Off by default** — an allowed command should not be able to send your data out |
| `runtime.exec_writable_roots` | — | extra writable directories (colon separated, must be existing absolute paths), e.g. a build cache |
| `runtime.write_allow_dirs` | — | directories whose writes need no confirmation (colon separated, absolute). A **"don't ask again" list, not a writable root**: outside the boundary nothing lands |

A task created with `repo` or `parentTaskId` restricts file changes, delegated writes, sandbox commands and command checks to its managed Git worktree. Put writable build caches inside the worktree. Sandboxed task commands use it for temporary files. Ordinary sessions retain the shared roots configured above.

Commands always run sandboxed (macOS `sandbox-exec` / Linux `bubblewrap`)
with writes confined to the working directory, the Jeeves home and temp, and
**no network** unless `runtime.exec_network=true`; a
machine without a sandbox refuses to run anything. The hard deny list
(`sudo`, `mkfs`, download-piped-into-shell, …) is not configurable. See
[SECURITY.md](../SECURITY.md).

## Approving a command interactively

By default an unmatched command is simply refused. With `runtime.approval=on-request`
it becomes a question: the turn emits `approvalRequested` (tool, the command
itself, why it was not allowed, the deadline) and **waits**. The REPL prints
`y`/`a`/anything-else, the dashboard renders a small confirm bar; both send
`approval/respond`. Silence is a refusal — timeouts, a late answer and a
missing UI all end the same way.

`remember` says how long the yes lasts: `once` (default, this time only),
`session` (kept in memory, gone on restart), `always` (written into
`settings.json`). In the terminal `y`/`s`/`a` pick the three; the dashboard card
offers Deny / Allow once / Always allow this session / Remember this. What is recorded is exactly
what was approved — the command line, no wildcard; for a write, the **directory**
(never the file name). It takes effect immediately, and it never outranks
hard-deny, the sandbox, or the writable boundary.

## Writing files (`runtime.write_enabled`)

`runtime.write_enabled=true` registers three tools: `write_file` (whole-file write, overwrites),
`edit` (one exact-match replacement — `old_string` must appear exactly
once, 0 or several matches are refused, and the reply carries a change hunk) and
`apply_patch` (several files and hunks, all or nothing).
The terminal and a bare `jeeves app-server` keep the conservative off-by-default; the **dashboard
defaults to on**, because a human is watching and can approve (explicit
`runtime.write_enabled` / `runtime.approval` environment variables set the default; a switch saved in Settings overrides `runtime.write_enabled`).

In the dashboard the working directory is a folder-picker button, not a text
field. File tools require a selected workspace. Ordinary sessions can also write under configured extra roots. A managed coding task stays inside its worktree. Neither the process directory nor Jeeves home is implicitly selected.
Outside the boundary the write is refused before approval is ever consulted.
Content must be UTF-8 text (no NUL bytes) and at most 1,000,000 bytes. The dashboard also
defaults `runtime.approval=on-request`: writes outside previously approved directories request a decision (allow / allow and remember / deny; no answer times out as denial).

## Task execution plans (`execution.planner`)

With `execution.planner=1`, a long task spends **one extra model call before its first round** asking
for a plan: 3–6 short, actionable steps whose completion can be seen. The plan is stored as
`task_steps` rows (`kind = "plan"`, empty `run_id` — a plan outlives the execution that drew
it) and appended to that round's message as plain text. A failed round may revise the plan
**once** (two versions max: rewriting after every failure is thrash, not progress).

**Off by default**: it is one more model call and it changes the prompt — a switch pressed by
hand. A plan never carries acceptance conditions: those are the human's facts, and a model must
not be able to soften them by re-planning.

## The model catalog (`models-catalog.json`)

The built-in providers ship in the binary (`jeeves-model`). To add one — or to
retune a built-in's defaults — without touching code, write
`<home>/models-catalog.json`: a JSON array, each row either **patches an
existing id** (any subset of fields) or **adds a new provider** (`wire`,
`model` required; `key_env` empty or absent = keyless local endpoint;
`context_window` defaults to 32768). Example:

```json
[
  { "id": "deepseek", "context_window": 999999 },
  { "id": "mybox", "wire": "openai", "model": "qwen3.5:9b",
    "base_url": "http://127.0.0.1:11434/v1",
    "model_output_limits": { "qwen3.5:9b": 8192 } }
]
```

`model_output_limits` maps exact model IDs to output token ceilings for that provider. The bundled output table comes from the models.dev snapshot in OpenCode. The Runtime uses 32,000 tokens when an exact entry is absent and caps the catalog ceiling at 256,000. Conversation, task and subagent requests count the projected input, including the system prompt and tool schemas, before fitting output to the available window. The estimate has a 15% input margin and leaves 1% window headroom. When the estimate leaves little space, the OpenCode policy uses a 1,024-token floor, still subject to catalog and explicit budget caps.

The file is read **once at boot** and merged into the catalog; `/model` and
`model/list` see the merged result, and
`model/save` validates against it. Unknown fields are rejected (a typo that
silently does nothing is worse than an error); a broken file or row costs one
stderr line and keeps the built-in table — it never blocks boot. Restart the
process after editing. Note the embedding endpoint (hybrid retrieval) still
selects from the built-in table only.

To skip hand-writing the JSON row, use the generator script (stdlib only):

```bash
python3 scripts/gen_catalog.py --list        # what the upstream offers
python3 scripts/gen_catalog.py glm --model glm-5.3              # built-in id → patch
python3 scripts/gen_catalog.py zhipuai --model glm-5.3 \
  --base-url https://open.bigmodel.cn/api/anthropic \
  --out ~/.jeeves/models-catalog.json                              # new id → new provider, merged in place
```

The data source is [models.dev](https://models.dev) (MIT, maintained by the
OpenCode team): context limits, vision and tool-call flags come from it; the
wire and key_env come from jeeves's mapping table inside the script. The script
picks "the largest-context tool-call model" as the default — that is a starting
point only; the main and small models deserve a human look (candidates are
printed to stderr).

### Built-in default models

These defaults apply when the profile leaves the model ID unset. Pick a model explicitly in your profile to use another version.

| Provider | Main model | Helper model |
| --- | --- | --- |
| [Anthropic](https://platform.claude.com/docs/en/models/overview) | `claude-sonnet-5-5` | `claude-haiku-5-5` |
| [OpenAI](https://developers.openai.com/api/docs/guides/model-selection) | `gpt-6.2-sol` | `gpt-6-luna` |
| [OpenRouter](https://openrouter.ai/collections/free-models) | `nvidia/nemotron-3.5-super-vl:free` | `nvidia/nemotron-3.5-lightning:free` |
| [Gemini](https://aistudio.google.com/docs/models) | `gemini-4-neon` | `gemini-4-hydrogen` |
| [DeepSeek](https://api-docs.deepseek.com/quick_start/pricing/) | `deepseek-v4-pro` | `deepseek-flash` |
| [MiniMax](https://platform.minimax.cn/docs/api-reference/text-anthropic-api) | `MiniMax-M3.1-Flash` | `MiniMax-M3` |
| [Kimi](https://platform.kimi.ai/docs/pricing/chat.md) | `kimi-k3.1-pro` | `kimi-k2.7-code` |
| [GLM](https://docs.z.ai/guides/llm/glm-5.3) | `glm-5.3` | `glm-5.3-flash` |
| [xAI](https://docs.x.ai/developers/models) | `grok-4.7` | `grok-4.3` |
| [OpenCode Zen](https://opencode.ai/docs/console/models/) | `deepseek-v4.1-flash-free` | `deepseek-v4.1-flash-free` |
| [OpenCode Go](https://opencode.ai/docs/console/go/) | `deepseek-v4.1-flash` | `deepseek-v4.1-flash` |
| [Ollama](https://ollama.com/library/qwen3.5/tags) | `qwen3.5:9b` | `qwen3.5:4b` |

OpenRouter and OpenCode Zen use free model IDs. OpenCode Go uses the subscription endpoint. Ollama retains compact models and a 32,768-token Runtime context default.

## Delegating work to a subagent

`runtime.delegate_enabled=true` adds `delegate_task`, which hands one self-contained job to a
subagent and brings back only the conclusion — useful when the work would
otherwise fill the conversation with searching and reading, or when you want it
done in a fresh context. What the subagent gets:

* an empty history and a short system prompt (soul + "do this one thing"),
  with no retrieval, no skills and no summary;
* the parent's tool table **minus `delegate_task`** — delegating again is not
  refused, it simply is not an option;
* the same model catalog and context-based output policy, plus a separate token budget;
* no interactive approval path and no way to ask you a question.

The conclusion comes back with the tools it used, and failed calls are marked,
so a parent can tell whether the answer rests on something that worked. The
subagent's conversation is not stored. It runs in the same process against the
same state, so nothing is isolated beyond its context.

## Local inference (Ollama)

`JEEVES_PROVIDER=ollama` runs entirely on this machine: no key, no network,
nothing leaves the computer. Install [Ollama](https://ollama.com), then:

```bash
ollama pull qwen3.5:9b     # the main model
ollama pull qwen3.5:4b     # the cheap model for consolidation
JEEVES_PROVIDER=ollama jeeves  # no API key anywhere
```

Ollama exposes an OpenAI-compatible endpoint (`http://127.0.0.1:11434/v1`),
so it reuses the same wire as the cloud providers. LM Studio and vLLM are
the same shape — add a profile pointing at them (`--url` for the endpoint). A profile
also picks a model other than the default:

```
/model add local ollama qwen3.5:27b
```

This is the privacy path and the zero-cost path, and the one that keeps
working when the network (or a key) does not. If Ollama is not running the
error surfaces as a network error — start it with `ollama serve`.

## Per-provider key variables

Jeeves does **not** read these implicitly — a key only comes from the profile you
configured (`--env VAR` declares "read this one"). The names are each vendor's
conventional one, matching `JEEVES_PROVIDER`: `ANTHROPIC_API_KEY`,
`OPENAI_API_KEY`, `DEEPSEEK_API_KEY`,
`GEMINI_API_KEY`, `MOONSHOT_API_KEY` (kimi), `ZHIPU_API_KEY` (glm),
`MINIMAX_API_KEY`, `XAI_API_KEY`, `OPENROUTER_API_KEY`,
`OPENCODE_ZEN_API_KEY`, `OPENCODE_GO_API_KEY`.

A missing key answers `PROVIDER_ERROR (-32000)` with where to get one and
which variable to set.

## Search and evaluation

| Variable | Purpose |
|---|---|
| `runtime.search_mcp` | `1` by default: Parallel MCP is the primary search/read service; `0` uses built-in web tools only |
| `TAVILY_API_KEY` / `JEEVES_SEARCH_API_KEY` | Tavily in the built-in fallback (without keys: DuckDuckGo Lite, then Bing HTML) |
| `BRAVE_API_KEY` | second keyed backend in the chain (tried after Tavily) |
| `runtime.search_max_per_turn` | per-turn `search_web` cap (default 20; values above 200 are clamped, zero or unparsable falls back to 20) |
| `runtime.search_bing` | `0` disables the keyless Bing fallback (default on) |
| `runtime.search_ddg` | `0` disables the keyless DuckDuckGo Lite backend (default on; tried first without keys) |
| `runtime.public_dns` | `1` enables public DNS lookup for HTTPS hostnames that system DNS resolves exclusively to synthetic `198.18.0.0/15` addresses. Off by default. |
| `JEEVES_JUDGE_MODEL` | referee model for `jeeves judge` (default: the small model; the referee is not a contestant) |

HTTPS connections use Rustls with bundled and operating-system trust roots. In managed environments, install your organization's trusted proxy CA through the operating system, or configure the platform-supported certificate bundle (for example `SSL_CERT_FILE` pointing to a trusted PEM bundle on Linux). Certificate and hostname verification remain enabled. This does not override network policy or public-URL checks.

The production runtime keeps `search_web` and `fetch_url` as its two web entry points.
Search and ordinary page reads prefer the official Parallel MCP at
`https://mcp.parallel.ai/mcp`, exposing only its search and fetch operations internally.
This managed service is separate from
user-configured `mcp.json` servers. It connects on the first web call, not at boot,
and uses anonymous access; it never picks up paid search credentials automatically.
The service has free-tier limits and receives the submitted queries or URLs.

The opt-in public DNS lookup sends the hostname to Cloudflare when all system DNS
answers are synthetic. The resulting public IPv4 answers clear the same admission
check for ordinary reads, so those reads still try Parallel first.

A service attempt is capped at 20 seconds, including connection and discovery;
waiting for a busy connection is also capped at 20 seconds. Connection, tool and
malformed-response failures cool the service down for 60 seconds. Failures visibly
fall back to the built-in tools. The search turn cap is checked before either path
and charged once per logical call; fallback network attempts remain separately bounded.
MCP sources retain URLs, available publication/acquisition dates and the retrieval time.
Search excerpts are capped at 2,000 characters per source; fetch content at 45,000,
with explicit truncation. The final external-data envelope is capped at 50,000.
Fetch targets pass public-address validation before their URLs are sent to Parallel.
Jeeves accepts full content only for a matching returned URL. Parallel controls its own
redirects. Research reads that require a verified origin use the built-in HTTP transport.
That transport connects directly to the validated addresses, does not inherit HTTP proxy
environment variables, and resolves and validates each redirect before connecting to it.
Exact source grants reject redirects. See the
[Parallel MCP documentation](https://docs.parallel.ai/integrations/mcp/quickstart).

In a proxy-only deployment, successful search or proxied HTTP does not prove that
Jeeves can resolve the page through the runtime's system DNS. Check with
`getent ahosts <public-host>` on Linux or `dscacheutil -q host -a name <public-host>`
on macOS, in the runtime environment itself. A DNS failure means the page was not
read. Restore DNS using the deployment's supported resolver; do not substitute
a raw IP, rewrite the URL, or disable public-address checks.

Built-in search backends form an ordered chain: Tavily, then Brave; without any key the
keyless **DuckDuckGo Lite → Bing HTML** pair enters the plan. Errors, verification
pages and empty or unusable result lists advance to the next configured backend.
After a keyed backend fails, the free endpoints stay out of the plan.
When MCP is off and no built-in backend is usable, `search_web` is not registered and startup says
so; search results are wrapped as untrusted external data, same as a fetched
page body. Result entries stay within their own HTML block, tracking links are decoded
to source URLs, and duplicate URLs do not consume result slots. Titles are bounded to
240 characters and snippets to 400 (plus a truncation marker). The model is instructed
to refine irrelevant queries and read sources with `fetch_url` before relying on claims.
Public HTML endpoints can still be blocked or return poor results; these checks do not
establish general search relevance. All-backend failure is reported as a tool error.
For a single positive `site:domain[/path]` term, results must match that host or a
subdomain and path prefix; unrelated or deceptive suffix domains are discarded before
trying the next backend. Complex multi-site expressions retain the engine's semantics.

DDG Lite uses its normal POST search form. Jeeves prefers system `curl` for this public
HTML endpoint when available, with the Rust HTTP client as a fallback before Bing.
This compatibility path runs no shell and accepts no executable or destination from
the model; it disables curl configuration files, bounds response reads to 2 MiB and
the request to 20 seconds, and kills the child on cancellation. If the page still
requires verification, the configured backend chain continues.

## Dashboard and binaries

| Variable | Default | Purpose |
|---|---|---|
| `JEEVES_PORT` | `7777` | Private Runtime port. Both `just local-up` and a Runtime started by the Mac development app set it to `0` for automatic loopback discovery. The Kubernetes example uses `7777` on the private network |
| `JEEVES_ACCEPTANCE_SOCKET` | unset | Absolute Unix socket of a trusted local acceptance service. Set only for a Runtime whose ordinary workspace turns the service can fully verify. |
| `runtime.notify_enabled` | off | `1` / `true` / `yes` turns it on; then reads `<home>/notify.json` (`{"slack": "webhook URL"}`) and pushes notifications: **approval requests / background-job finish / goal outcomes**. Completion notices persist before delivery and retry after failures/restarts (see [delivery limits](limitations.md#notifications-and-audit)); approval prompts remain best-effort. Network delivery does not block the turn. The URL is admin-configured, so pointing it at a self-hosted intranet endpoint (ntfy/Gotify — anything accepting `{"text": …}`) is legitimate; no SSRF guard applies
| `JEEVES_OPS_HOST` | `127.0.0.1` | Private Runtime bind address. The container uses `0.0.0.0` |
| `JEEVES_OPS_TOKEN` | — | Private bearer credential required on every bind address. Alternatively use an owner-only `<home>/runtime-token` file. The gateway attaches it server-side and browsers use the account session |
| `runtime.dispatchers` | — | Comma-separated chat sender ids (Feishu `open_id`) allowed to hand out tasks from a group. A message from anyone else still gets an answer, but without the `task` tool; empty admits nobody. Local views are never affected. Not in `config/read` |
| `JEEVES_PERSONAL_HOME` | `~/.local/share/jeeves-personal` | Account and Runtime data directory for `just local-up` |
| `JEEVES_PERSONAL_PORT` | `8743` | Loopback Go gateway port for `just local-up` |
| `JEEVES_PERSONAL_BROWSER` | `1` | Open the browser from `just local-up`. Use `0` for an unattended launch after setup |
| `JEEVES_WEB_GATEWAY_URL` | — | Go gateway URL opened by the Mac development app |
| `JEEVES_DESKTOP_BINARY` | — | read by debug builds of the desktop shell only: absolute path of the `jeeves` binary to start (default `target/debug/jeeves`) |

The acceptance connection opens at startup. Each request is a JSON string containing the
workspace path followed by a newline. A peer replies with `1` plus a newline only when its
checks prove the whole requested outcome for that workspace. A `0` reply continues the turn.
The Runtime closes a failed or cancelled connection and proceeds without early acceptance.

## Connectors (`<home>/connectors.json`)

"Draft, never send" is the default; a connector is the one exception, fenced three ways:

1. **Off until configured.** No `connectors.json` → no connector tools exist; the model
   cannot even see their names.
2. **Dry run by default.** A configured connector with `"live": false` (the default)
   only writes drafts to `<home>/outbox/`; nothing leaves the machine.
3. **Every live send asks once.** The approval card names the recipient and previews
   the subject and body; refusal/timeout = no send. The allowlist is a hard boundary,
   and **empty means nobody**. Email authorizations are scoped to one account,
   recipient and exact content; a `once` authorization is revoked immediately after use.

```json
{
  "feishu": {
    "app_id": "cli_a1b2c3",
    "app_secret": "env:FEISHU_APP_SECRET",
    "receive_id_type": "open_id",
    "allow_recipients": ["ou_xxx", "oc_yyy"],
    "live": false
  }
}
```

| Field | Meaning |
|---|---|
| `app_secret` | `env:VAR` or a `SecretStore` account (keychain first, 0600 plaintext fallback — reported honestly) |
| `allow_recipients` | exact `open_id` / `chat_id` |
| `live` | only `true` actually sends; flipping it is a human act |
| `receive_id_type` | `open_id` (a person) or `chat_id` (a group) |
| `base_url` | for self-hosted Lark; defaults to `https://open.feishu.cn` |
| `as` | Feishu sending identity: `app` (default) or `user` (needs `jeeves connector feishu login` first) |

Use `jeeves connector list` to inspect the configuration. Request a message in a Jeeves conversation to review its exact destination and text. The Runtime verifies the remote message after sending.

The model-side tool is `feishu_send`, registered only when the connector is
configured and its allowlist is non-empty. Unknown keys in `connectors.json` are rejected
(a typo such as `allow_recipents` must not silently mean "nobody").

### Calendar and email

Calendar access is read-only. A CalDAV collection uses REPORT; a URL ending in `.ics`
is fetched directly. Recurrences are expanded with IANA timezones, so weekly events
keep their wall time across daylight-saving changes; all-day dates remain dates.

```json
{
  "calendar": {
    "url": "https://caldav.example.com/calendars/alice/",
    "oauth": {"provider": "google", "client_id": "…apps.googleusercontent.com", "client_secret": "env:GOOGLE_CLIENT_SECRET"},
    "timezone": "Asia/Shanghai"
  },
  "email": {
    "username": "alice@example.com",
    "oauth": {"provider": "google", "client_id": "…apps.googleusercontent.com", "client_secret": "env:GOOGLE_CLIENT_SECRET"},
    "from": "Alice <alice@example.com>",
    "imap": {"host": "imap.example.com", "port": 993, "security": "tls"},
    "smtp": {"host": "smtp.example.com", "port": 587, "security": "starttls"},
    "allow_recipients": ["bob@example.com"],
    "live": false
  }
}
```

| Field | Meaning |
|---|---|
| `calendar.url` | CalDAV collection or direct `.ics` URL |
| `calendar.timezone` | IANA display timezone; also interprets floating and all-day starts |
| `email.imap` / `email.smtp` | host, port and `tls` / `starttls` / `plain`; plain is for local fake servers and is never chosen implicitly |
| `email.allow_recipients` | exact recipient addresses; empty keeps `email_read` but does not register `email_send` |
| `email.live` | `false` writes a JSON draft under `<home>/outbox/` and never connects to SMTP |
| `oauth` | The provider app a person authorizes in the browser: `provider` (`google` / `microsoft`, or custom `auth_url`, `token_url`, `scopes`), `client_id`, optional `client_secret` (`env:VAR` or a `SecretStore` account). Required for email; for calendar only a private calendar needs it, a public `.ics` feed omits it |
| sign-in | Press Authorize in Connections, or run `jeeves connector email login` / `jeeves connector calendar login`, and sign in in the browser. The token lives in `<home>/connector-auth/<id>.json` (0600) and refreshes itself; the local callback port is 41767. IMAP and SMTP use XOAUTH2, CalDAV uses a bearer token. Passwords are no longer supported, and a config with the old `username` / `password` fields is refused |

For task mail, the runtime keeps the immutable envelope in the local database. Live sends require per-send human approval; denying the approval prevents sending, while `dry_run: true` or `email.live: false` writes a durable draft under `<home>/outbox/`. Identical envelopes for the same task and account share one dispatch right across restarts. Chat-only sends also persist their outcome. Replaying the same invocation or an unresolved identical envelope in that session cannot issue another send.

IMAP and SMTP TLS connections verify the server certificate and hostname. TLS initialization
and handshake failures are reported as tool errors; they do not trigger a plaintext retry.

`calendar_list` and `email_read` declare the `read` effect and stay usable in read-only
sessions and batches. `email_read` uses `BODY.PEEK[]`, so reading mail does not mark it
seen. `email_send` declares `send`: Standard sessions defer to its per-recipient card,
and Full Access does not remove that card. A scoped action grant is consumed when it
matches; an approval persists the grant, and a `once` grant is revoked in the same
operation. After SMTP accepts the message, the Hybrid workflow reads the sent copy through IMAP. Confirmation requires the original Message-ID, sender, recipients, subject and body. If the provider does not expose a matching sent copy, the same operation remains open for readback. An explicit 4xx or 5xx reply records failure and its code. A missing or incomplete final reply leaves the task receipt unconfirmed and requires reconciliation before another send.

The Connections settings form saves one validated calendar or email section atomically, without replacing other sections. Use an HTTPS calendar URL without embedded credentials, query or fragment. An authenticated service root (such as `https://caldav.icloud.com/`) discovers principal, calendar home and up to eight calendar collections using read-only PROPFIND, followed by REPORT. Malformed discovery items or failed REPORT items are read errors, not successful empty or partial results. An authenticated CalDAV service now uses only the OAuth bearer token. iCloud offers app-specific passwords and no OAuth, so it can no longer be attached as a private calendar (a public `.ics` feed still works). `jeeves connector calendar test` uses the real read path, displaying only an event count for seven days. For mail, only TLS or STARTTLS can be saved in Settings. A client secret accepts only an `env:VAR` or `vault:NAME` reference. An empty mail recipient list permits reading only; an explicit live switch still requires per-send approval. Connector tools are rebuilt for each new turn and newly started subagent, while in-flight tables stay unchanged. Changes to Feishu's identity/renewer setup still need a restart. A tool without a declared effect is treated as `write`, never `read`.

### Feishu user identity (`"as": "user"`)

By default messages come from the app identity (`tenant_access_token`). To send as a
person, run one browser authorization first:

```bash
jeeves connector feishu login     # authorization-code grant, token at <home>/connector-auth/feishu.json (0600)
jeeves connector feishu status    # valid / expired (refreshed before the next send)
jeeves connector feishu logout    # delete the token
```

Then set `"as": "user"` in the feishu block of `connectors.json`. The callback is fixed
at `127.0.0.1:41766/callback` and must be registered **exactly** in the app console;
there is no PKCE.

The token is **rotating**: each refresh token dies when it is used, so renewals are
serialized (in-process through `connector-auth/feishu.lock`). The long-lived process
(app-server) renews it **ten minutes before each expiry** — a send never pays a network
round trip for it, and a laptop that slept past the expiry wakes up still valid. When
Feishu refuses the grant (authorization revoked, refresh token dead) it says so once and
asks for a human login instead of writing the same line into the log every five minutes.
The CLI keeps its lazy path ("expired, will refresh on the next send" in
`jeeves connector feishu status`).

## Channel adapters

| Platform | Variables |
|---|---|
| Lark | `LARK_APP_ID`, `LARK_APP_SECRET`, `LARK_ALLOW` (open_id), `LARK_DISPATCHERS`, `LARK_DOMAIN=lark`, `LARK_CLAIM=1` (set by the Runtime when it hosts the gateway) |
| Telegram | `TELEGRAM_BOT_TOKEN`, `TELEGRAM_ALLOW` |

The Runtime hosts the Lark gateway in-process (Settings → Connections), and `jeeves gateway lark` / `jeeves gateway telegram` run standalone channel gateways (with `--runtime-url` to attach to an existing Web runtime instead of starting an in-process app-server). Authenticated Web runtimes also require `JEEVES_OPS_TOKEN`.
Setup walkthroughs: [guide](guide.md#channels-lark-and-telegram).

## MCP servers (`<home>/mcp.json`)

```json
{"servers": [
  {"name": "fs", "command": "npx", "args": ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]},
  {"name": "notes", "url": "https://host/mcp", "auth_env": "NOTES_API_KEY"},
  {"name": "cloud", "url": "https://host/mcp", "oauth": true}
]}
```

`command` uses stdio and `url` uses Streamable HTTP. `auth_env` holds the
environment variable **name** (its value is sent as Bearer); `oauth: true`
uses browser authorization (`jeeves mcp login <name>`) with the token in
`mcp-auth/<name>.json` (0600) under the directory of the configuration file that supplied that server. Unreachable servers are skipped with a warning;
Jeeves still starts.

The resident Runtime checks configured MCP OAuth credentials every 15 seconds and starts renewal within 60 seconds of expiry. Browser sign-in binds the resource URL and token endpoint. A changed resource address requires sign-in. Legacy unbound credentials retain on-connect refresh until the next browser sign-in enables background renewal. Temporary service failures preserve the credential until its actual expiry. An `invalid_grant` response clears the tokens and the card requests sign-in. Open connections read the rotated token on their next request. Renewal contacts only the authorization service and logs status changes.

MCP HTTP replies are read with a 2 MiB cap, including streamed replies. A tool
that returns only `structuredContent` retains that JSON instead of becoming an
empty result. Larger responses fail explicitly rather than growing memory without bound.

When a connection drops with an unknown tool outcome, Jeeves reconnects for the next call. Reconcile the remote record before trying again. Settings saves MCP configuration in `<home>/mcp.json`. The next turn loads changes and each running turn keeps its starting tool table.

### Connector manifests

Add `"manifest": "team/connector.json"` to an MCP server entry to load a manifest relative to the configuration directory. You can also put the following object directly in `manifest`. The connection owner maintains this file using the original tool names published by the server.

```json
{
  "category": "tasks",
  "tools": {
    "list": {"effect": "read", "resource": "tasks"},
    "close": {"effect": "write", "disabled": true}
  },
  "verbs": {"tasks.list": "list"}
}
```

The categories are `calendar`, `mail`, `tasks`, `notes`, `files`, `contacts`, `maps` and `other`. Tools can declare `read`, `draft`, `write`, `send` or `delete`. A missing manifest, tool entry or effect receives write authorization semantics. Standard sessions require approval for each effectful call. Disabling a tool removes it from the next turn's tool table. The resource label identifies the approval target. The provider controls remote access scope.

Optional standard verbs are `calendar.list_events`, `calendar.create_draft`, `mail.search`, `mail.draft_reply`, `mail.send` and `tasks.list`. A mapping must reference a tool with the matching category and effect. An invalid manifest is rejected as a whole. The curated catalog lists setup methods and official documentation. Capability cards report actual connection status.

### Built-in MCP servers (`JEEVES_MCP_CONFIG`)

A colon-separated list of extra config files, the same split as
`JEEVES_SKILL_DIRS`: `<home>/mcp.json` is the user's, the extras are the
operator's (machine-wide or bundled packs). The user's file is read first and
**wins on a same-named server**; a broken extra file is a warning, never a
blank tool list. In Settings these rows carry a 「内置」 tag and
are greyed out — every write refuses them, because deleting one from a single
machine's UI would silently unconfigure every machine that shares it.

To give Jeeves access to a real, already-signed-in browser, install OpenCode
Browse and add it as a stdio connector in `<home>/mcp.json`:

```json
{"servers":[{"name":"browse","command":"/absolute/path/to/browse","args":["mcp"],
"manifest":{"category":"other","tools":{
  "status":{"effect":"read"},
  "tabs":{"effect":"read"},
  "execute":{"effect":"write"}
}}}]}
```

`execute` runs JavaScript against the person's own browser tabs and is the only
write tool; keep its effect `write` so Standard sessions ask before every call.
Browse hands login, 2FA and payment steps back to the person through `handoff()`;
Jeeves does not solve challenges or store site credentials. The connector is a
transport: it does not add generation fencing or frame-based takeover to the
task browser, so continue using the built-in browser tools for tasks that need
those guarantees.

Setup is a human step: add the Browse extension from the Chrome Web Store to a
Chromium browser you control, open it, and run `browse pair` to print a one-time
code, then enter that code in the extension. `browse status --json` reports
`connected`, the paired browsers and the next step when nothing is connected.
Never run `browse install -y` or `-a '*'`: it rewrites many other agents' configs.
Use a dedicated browser profile with only the sites the task needs, and keep the
relay bound to `127.0.0.1` (the default); `--remote` exposes it to the network.

### Discovery order

Both Engine hosts look in the workspace first, then in the directories in `JEEVES_SKILL_DIRS` or the files in `JEEVES_MCP_CONFIG`, in their declared order. The first definition of a name wins. Within one skill directory, folder names break ties in sorted order. The configuration inventory reports ambiguous duplicates in a directory. Management commands write to workspace-owned files. An existing workspace MCP override can be edited even when an external pack also declares that name.

The resident Runtime reports connection errors and continues with available servers. A standalone general task requires a readable MCP configuration and its configured connections when establishing its tool set.

## Lifecycle hooks (`<home>/hooks.json`)

Your own commands or HTTP endpoints, run when the engine reaches a lifecycle point. They are separate from [inbound webhooks](#inbound-webhooks-homewebhooksjson): a webhook is an outside system starting a turn, while a hook is your code running inside one. The JSON contract matches Claude Code's hooks, so a script written for those works here on the events both share. → `core/harness/hooks/src/lib.rs`

```json
{
  "hooks": {
    "PreToolUse": [
      {"matcher": "write_file|edit", "hooks": [
        {"type": "command", "command": "/usr/local/bin/guard", "args": ["--strict"], "timeout": 10, "onFailure": "block"}
      ]}
    ],
    "Stop": [{"hooks": [{"type": "http", "url": "http://127.0.0.1:9000/stop", "headers": {"Authorization": "Bearer x"}}]}]
  }
}
```

### Events

| Event | Fires | Can |
|---|---|---|
| `PreToolUse` | before a tool runs, after its arguments pass the schema | block; rewrite the input; add context to the result |
| `PostToolUse` | after a tool succeeds | add context; a `block` reason is shown to the model next to the result |
| `PostToolUseFailure` | after a tool fails | the same |
| `UserPromptSubmit` | before a new turn routes (not on crash recovery) | block the turn; add context (plain stdout counts) |
| `Stop` | the model's final answer | send the model back with a reason, at most 3 times per turn |
| `SubagentStart` | before a `delegate_task` child runs | add context to the child's task (plain stdout counts) |
| `SubagentStop` | the child's final answer | like `Stop`, for the child |

`matcher` exists only on the tool events. Empty, missing or `*` matches every tool. A value made only of letters, digits, `_`, `-`, spaces, `,` and `|` is an exact list of tool names. Anything else is an unanchored regex (`^mcp__github__`).

### Handlers and replies

* `"type": "command"` runs `command` with `args` directly, without a shell; use `"/bin/sh", "args": ["-c", "…"]` if you need one. The event payload arrives as JSON on stdin. The working directory is the turn's (a task's worktree when it has one), falling back to the home, and `JEEVES_HOME` is set.
* `"type": "http"` POSTs the same payload, with your `headers`. A 2xx body counts as stdout; any other status is a failure.
* `timeout` is in seconds, 1 to 600, default 60.
* The payload carries `hook_event_name`, `session_id` and `cwd`. Tool events add `tool_name`, `tool_input` and `tool_use_id`. `PostToolUse` adds `tool_response`, and `PostToolUseFailure` adds `error`. `UserPromptSubmit` adds `prompt`. The stop events add `last_assistant_message` and `stop_hook_active` (true once a Stop hook already sent the model back this turn). Subagent events add `agent_id`, and `SubagentStart` also adds `task`.
* Exit 0 means stdout is read as one JSON object: `decision: "block"` with `reason`, `hookSpecificOutput.permissionDecision: "deny"` with `permissionDecisionReason`, `hookSpecificOutput.updatedInput`, `hookSpecificOutput.additionalContext`, and `systemMessage` (logged).
* Exit 2 blocks, with stderr as the reason.
* Any other exit code, a spawn error, a timeout or a non-2xx reply is a failure. The action proceeds and stderr says why. `"onFailure": "block"` on a `PreToolUse` or `UserPromptSubmit` handler turns a failure into a block.
* Matching handlers run in parallel and merge in file order. Any block wins. The first `updatedInput` wins. Contexts are joined and capped at 10,000 characters.
* Set `"disableAllHooks": true` to switch them all off without deleting the file.

### Hooks can only tighten

A hook can stop or narrow an action, never widen one. `permissionDecision: "allow"` and `"ask"` are logged and ignored, so the session's permission mode and the approval card still decide. A rewritten input goes through schema validation, read-before-write, the policy and the approval card like any other input. If it no longer matches the schema, the call does not run.

### Where it comes from

Only `<home>/hooks.json` is read, and nothing under a project. Opening a repository never runs its commands. The file sits in `HOME_CONTROL`, so the model, the file tools and the sandboxed shell cannot write it. Handlers run as the Runtime user outside the exec sandbox, like MCP servers. An invalid file at startup stops the Runtime. While it runs, the file is re-read when its content changes. A valid edit applies to the next event, an invalid edit keeps the previous set, and a removed file turns hooks off. Each of these prints a stderr line.

## `settings.json` (config/write persistence)

A new workspace starts with the process defaults. Both hosts identify unreadable or malformed settings at startup. Configuration inventory shows the live switch value and whether the Runtime registered the tool.


`config/write` accumulates patches into `<home>/settings.json`, layered over
environment variables at boot. To clear a model override, submit an empty
string for the field. A patch failing validation is rejected wholesale —
invalid values never reach the file.

### Automatic BYOK rescue

`modelAutoSwitchToByok` (default `false`) is a human-only switch in this patch:

```json
{"modelAutoSwitchToByok": true}
```

When a **platform-assigned** model is active and its call fails on quota exhaustion (HTTP 429)
or a network error, that turn may fall through to one of your own keyed model profiles. Other
errors (5xx, 401/402/403, a broken stream, context overflow, or a failure after text was shown)
never trigger the switch. With the switch off, quota exhaustion surfaces plainly and you choose
a different model yourself. The model cannot change this setting.

### Native OpenAI Responses

The built-in OpenAI entry uses `wire: "responses"` and `/responses`. Other OpenAI-compatible providers retain `wire: "openai"` and `/chat/completions`. The native adapter supports text, images, function tools, SSE text streaming and encrypted reasoning continuation. Requests set `store: false`; continuation items remain in local working memory and checkpoints. An interrupted stream is an error, and incomplete function calls are never executed. Hosted tools, WebSocket steering and asynchronous API tool calls are not enabled by this adapter.

For a custom endpoint that only implements Chat Completions, patch the catalog and restart:

```json
[{ "id": "openai", "wire": "openai" }]
```

A checkpoint containing native Responses continuation cannot be resumed through a different wire; choose a Responses profile or begin a fresh turn. This follows the current [function-calling](https://developers.openai.com/api/docs/guides/function-calling) and [Responses migration](https://developers.openai.com/api/docs/guides/migrate-to-responses) contracts.

## Per-model capability declarations

`model/save` accepts an optional `capabilities` object, also persisted on the profile
in `models.json` and returned by `model/profiles`. For an existing profile:

```json
{"id":"oa","capabilities":{"tools":true,"contextWindow":128000,"reasoningEffort":"high"}}
```

`tools:false` refuses main-model requests containing function declarations before the
provider is called. `contextWindow` must be positive and replaces the provider's default
estimate; the existing `runtime.context_window` runtime override still applies. Image support
continues to use the profile's `vision` declaration. These are human declarations, not
capabilities inferred from a model name or proved by a network probe.

`reasoningEffort` requires the Responses or DeepSeek adapter. Accepted spellings are `none`,
`minimal`, `low`, `medium`, `high`, `xhigh`, `max`; each model may support fewer. Known invalid
GPT-6 Astra / GPT-6.1 Sol combinations and their Chat Completions function-tool mismatch
are rejected locally. Unknown model-specific restrictions remain the provider's decision.
Explicit effort applies only when the request uses this profile's main model, not a different
`smallModel`. No effort field is sent when omitted. A request-local `Reasoning::Direct`
(evidence-clarification calls) overrides the configured value with `none`. See the
[OpenAI reasoning contract](https://developers.openai.com/api/docs/guides/reasoning#reasoning-effort)
and the [DeepSeek reasoning parameters](https://api-docs.deepseek.com/api/create-chat-completion).

Omitting `capabilities` preserves an existing declaration; `{}` replaces it with inherited
defaults. Unknown capability fields are rejected rather than accepted as inactive switches.
Invalid declarations submitted by `model/save` are rejected before storing credentials.
Hosted tools, native compaction and asynchronous API tools are still unsupported.

## Optional task browser

| Variable | Default | Meaning |
|---|---|---|
| `JEEVES_BROWSER_RUNTIME` | unset | Self-contained components prepared by `just browser-runtime`; without installation browser tools are absent. Browser-enabled desktop bundles locate their own resources |
| `JEEVES_DESKTOP_HELPER` | unset | Absolute path to the trusted macOS window helper. The packaged Mac shell locates its bundled helper for its local Runtime. See [single-window operation](protocol.md#macos-single-window-operation) for development. |
| `JEEVES_BROWSER_HEADLESS` | `0` | Tests only; no visible window exists and human takeover is explicitly refused |
| `JEEVES_BROWSER_CDP_ATTACH` | `0` | Allow attaching to an already open browser through a literal loopback CDP endpoint (`http://127.0.0.1` / `ws://127.0.0.1` / `[::1]`) |
| `JEEVES_BROWSER_CHROME_DATA_DIR` | unset | Local Chrome data directory for **Use my Chrome**. The source Mac app supplies the standard Chrome directory |
| `runtime.browser_view_only` | `0` | Observation, navigation and scrolling stay available, but clicks, fills and other browser writes are refused before the approval gate. Subagents inherit the restriction |

The task browser runs on the Runtime machine.

In the source Mac app, choose **Use my Chrome** for a site you are already signed into. Open `chrome://inspect/#remote-debugging` in Chrome 144 or newer, enable remote debugging, and approve the connection in Chrome. Jeeves opens a task tab in the connected browser's default context and uses its existing sign-in without copying the profile. Take over, sign in, and attach files in Chrome itself. Then return control in the task card. Downloads stay under Chrome's own settings. Closing the task browser closes its tab and disconnects from Chrome.

A browser can be opened with a login profile name (letters, digits, `-` and `_`, at most 64 characters). The name adopts that profile's saved cookies and local storage into the new task context. Only the human operator may save or forget a profile while in control; the Runtime stores the state through the credential vault, never exposes it to the model, and keeps it scoped to that owner. Emergency stop and profile forgetting revoke the saved state for future browsers; an open browser still needs a fresh observation after control returns.

With `JEEVES_BROWSER_CDP_ATTACH=1`, the cockpit can also use a manually entered literal loopback CDP endpoint. Both attachment modes use the existing browser's network. **Use my Chrome** scopes agent actions and top-level navigation to approved origins, while Chrome handles page resources and downloads. Use the independent task browser for request-level isolation and DNS pinning. Turn off remote debugging in Chrome when you no longer need the connection.
