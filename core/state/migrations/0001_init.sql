-- Current schema for a new Jeeves scope.
-- owner runtime: action_grants, agent_definitions, agent_instances, agent_tasks, approval_push_attempts, connector_wait_cursor
-- owner runtime: context_rollups, conversation_handoffs, device_grants, document_checkpoints, executor_control, job_completions
-- owner runtime: jobs, pending_approvals, run_model_routes, run_round_accounts, session_context, session_permissions
-- owner runtime: session_queue, sessions, strategy_control, task_amendments, task_artifacts, task_completions
-- owner runtime: task_dependencies, task_dispatch, task_input_conditions, task_input_events, task_input_waits, task_job_wait_members
-- owner runtime: task_job_waits, task_leases, task_pause_fences, task_plan_snapshots, task_review_bases, task_reviews
-- owner runtime: task_runs, task_sources, trigger_executions, turn_checkpoints, wake_inbox, workbench_documents
-- owner ledger: approval_log, authorization_decisions, channel_notices, chat_log, deliveries, external_actions
-- owner ledger: interaction_receipts, ledger, ledger_turns, model_attempts, model_requests, receipts
-- owner ledger: task_events, task_steps, task_verifications, tool_operations
-- owner memory: episodes, episodes_fts, facts, facts_fts, memory_episode_contexts, memory_observations
-- owner memory: memory_suppressions, memory_transient_assessments, memory_validity

CREATE TABLE action_grants (
    id TEXT PRIMARY KEY,
    account TEXT NOT NULL,
    resource TEXT NOT NULL,
    action TEXT NOT NULL,
    destination TEXT NOT NULL,
    content_hash TEXT,
    scope TEXT NOT NULL CHECK (scope IN ('once', 'session', 'day', 'always')),
    expires_at INTEGER,
    revoked_version INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE agent_definitions (
    id                    TEXT PRIMARY KEY,
    name                  TEXT NOT NULL,
    strategy              TEXT NOT NULL DEFAULT 'react'
                          CHECK(strategy IN ('direct_response','react','plan_and_execute','adaptive_planning','workflow','hybrid','multi_agent','event_driven')),
    capability_packs_json TEXT NOT NULL DEFAULT '[]' CHECK(json_valid(capability_packs_json)),
    policy_profile        TEXT NOT NULL DEFAULT 'standard',
    system_prompt         TEXT NOT NULL DEFAULT '',
    created_at            TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE agent_instances (
    id             TEXT PRIMARY KEY,
    definition_id  TEXT NOT NULL REFERENCES agent_definitions(id),
    tenant_id      TEXT NOT NULL DEFAULT 'local',
    workspace_root TEXT,
    status         TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','paused','retired')),
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE agent_tasks (
    id               TEXT PRIMARY KEY,
    -- NULL = 这个任务不挂在任何会话上（任务独立存在）。
    session_id       TEXT,
    title            TEXT NOT NULL,
    -- 目标条件：有它才有多轮循环；NULL = 单轮任务。
    goal_condition   TEXT,
    -- 验收条件：`[{"kind":"fileExists","path":"report.md"}, …]`，空数组 = 没有客观条件。
    acceptance_json  TEXT NOT NULL DEFAULT '[]',
    -- 最近一次验收的逐条结果：`[{"label":…,"passed":false,"detail":"report.md 不存在"}]`。
    -- 存在行上而不是只写事件流水：任务卡要一次读全，不必再查事件表。
    checks_json      TEXT NOT NULL DEFAULT '[]',
    -- 预算：`{"wallMs":…,"tokens":…,"tools":…}`，缺的键 = 这一维不设上限。
    budget_json      TEXT NOT NULL DEFAULT '{}',
    -- 已花费：每轮结束累加；人看得到「用了多少」，判定也读它。
    spent_wall_ms    INTEGER NOT NULL DEFAULT 0,
    spent_tokens     INTEGER NOT NULL DEFAULT 0,
    spent_tools      INTEGER NOT NULL DEFAULT 0,
    -- 任务自己的工作目录：验收检查与写入都以它为边界；NULL = 没选目录，路径检查一律拒绝。
    cwd              TEXT,
    status           TEXT NOT NULL DEFAULT 'pending'
                     CHECK (status IN ('pending', 'running', 'suspended', 'needs_attention',
                                       'done', 'failed', 'cancelled')),
    rounds_used      INTEGER NOT NULL DEFAULT 0,
    max_rounds       INTEGER NOT NULL DEFAULT 5,
    tier             TEXT,
    current_turn_id  TEXT,
    suspend_reason   TEXT,
    -- 上一次停下的原因（验收未通过 / 超预算 / 判断器故障…），任务卡脚注直接读它。
    last_stop_reason TEXT,
    created_at       TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at       TEXT NOT NULL DEFAULT (datetime('now')),
    finished_at      TEXT
, completion_notify_requested INTEGER NOT NULL DEFAULT 0, completion_notify_target TEXT, parent_task_id TEXT REFERENCES agent_tasks(id), integrated_commit TEXT, goal_draft TEXT, evidence_reads TEXT, evidence_bindings TEXT, agent_definition_id TEXT REFERENCES agent_definitions(id), agent_instance_id TEXT REFERENCES agent_instances(id));

CREATE TABLE approval_log (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    turn_id      TEXT NOT NULL,
    request_id   TEXT NOT NULL,
    tool         TEXT NOT NULL,
    args_preview TEXT NOT NULL,
    reason       TEXT NOT NULL,
    outcome      TEXT NOT NULL,
    decided_at   TEXT NOT NULL DEFAULT (datetime('now'))
, actor TEXT NOT NULL DEFAULT '');

CREATE TABLE approval_push_attempts (
  grant_id TEXT NOT NULL, task_id TEXT NOT NULL, turn_id TEXT NOT NULL, request_id TEXT NOT NULL, version INTEGER NOT NULL,
  expires_at INTEGER NOT NULL, PRIMARY KEY (grant_id,turn_id,request_id,version)
);

CREATE TABLE authorization_decisions (
    id INTEGER PRIMARY KEY,
    subject TEXT NOT NULL,
    run_id TEXT,
    action TEXT NOT NULL,
    resource_digest TEXT NOT NULL,
    decision TEXT NOT NULL CHECK (decision IN ('allow', 'deny', 'approval')),
    recorded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE channel_notices (
    id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
    task_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    chat_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    status TEXT NOT NULL,
    title TEXT NOT NULL,
    reason TEXT,
    claimed_at TEXT,
    remote_id TEXT
);

CREATE TABLE chat_log (
    id           INTEGER PRIMARY KEY,
    role         TEXT NOT NULL,        -- 'user' | 'assistant'
    content      TEXT NOT NULL,
    consolidated INTEGER NOT NULL DEFAULT 0,
    session_id   TEXT NOT NULL DEFAULT 'default',
    source       TEXT NOT NULL DEFAULT 'cli',  -- cli / voice / telegram / dashboard
    meta         TEXT,                 -- 一轮的遥测 JSON（gate/graph/iterations/…）
    created_at   TEXT NOT NULL DEFAULT (datetime('now'))
, consolidation_tries INTEGER NOT NULL DEFAULT 0, consolidation_next_at TEXT, task_id TEXT, consolidation_batch TEXT, consolidation_claimed_at TEXT, notice_key TEXT);

CREATE TABLE "coding_edit_checks" (
    task_id TEXT PRIMARY KEY,
    checks_json TEXT NOT NULL
);

CREATE TABLE "coding_git_checkpoint_boundaries" (
    task_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    boundary_digest TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    PRIMARY KEY (task_id, turn_id, boundary_digest)
);

CREATE TABLE "coding_git_checkpoint_policies" (
    task_id TEXT PRIMARY KEY,
    paths_json TEXT NOT NULL
);

CREATE TABLE "computer_use_browser_downloads" (
    session_id TEXT NOT NULL,
    download_id TEXT NOT NULL,
    task_id TEXT NOT NULL REFERENCES agent_tasks(id),
    name TEXT NOT NULL,
    body BLOB,
    PRIMARY KEY (session_id, download_id)
);

CREATE TABLE "computer_use_browser_holds" (
    task_id TEXT PRIMARY KEY,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    origins_json TEXT NOT NULL DEFAULT '[]',
    since TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE "computer_use_browser_sessions" (
 id TEXT PRIMARY KEY NOT NULL,
 task_id TEXT NOT NULL UNIQUE REFERENCES agent_tasks(id),
 owner_session_id TEXT NOT NULL,
 generation INTEGER NOT NULL DEFAULT 1,
 status TEXT NOT NULL,
 origins_json TEXT NOT NULL,
 url TEXT NOT NULL,
 title TEXT NOT NULL DEFAULT '',
 observed_at TEXT,
 error TEXT,
 created_at TEXT NOT NULL DEFAULT (datetime('now')),
 updated_at TEXT NOT NULL DEFAULT (datetime('now'))
, profile_id TEXT, provider TEXT NOT NULL DEFAULT 'local');

CREATE TABLE "computer_use_control_leases" (
    lease_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    owner_session_id TEXT,
    device TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    status TEXT NOT NULL,
    reason TEXT,
    expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE "computer_use_desktop_model" (id INTEGER PRIMARY KEY CHECK(id=1), profile_id TEXT);

CREATE TABLE "computer_use_desktop_receipts" (
    id TEXT PRIMARY KEY NOT NULL,
    task_id TEXT NOT NULL REFERENCES agent_tasks(id),
    action TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('unknown','confirmed','rejected'))
);

CREATE TABLE connector_wait_cursor (
    condition_id TEXT PRIMARY KEY,
    account_digest TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    first_uid INTEGER NOT NULL
);

CREATE TABLE context_rollups (
    session_id    TEXT PRIMARY KEY,
    covered_turns INTEGER NOT NULL,
    summary       TEXT NOT NULL,
    updated_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE conversation_handoffs (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id),
    session_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    instruction TEXT NOT NULL,
    context TEXT NOT NULL,
    evidence_json TEXT NOT NULL,
    operation_id TEXT REFERENCES tool_operations(id),
    UNIQUE(session_id,message_id,instruction)
);

CREATE TABLE "deep_research_run_evidence" (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    task_id TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
    state_json TEXT NOT NULL
);

CREATE TABLE deliveries (
    id              TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
    target_kind     TEXT NOT NULL,
    target_address  TEXT NOT NULL,
    idempotency_key TEXT NOT NULL UNIQUE,
    task_id         TEXT REFERENCES agent_tasks(id),
    run_id          TEXT REFERENCES task_runs(id),
    payload_json    TEXT NOT NULL CHECK(json_valid(payload_json)),
    state           TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','sending','delivered','failed')),
    remote_id       TEXT,
    error           TEXT,
    created_at      TEXT NOT NULL DEFAULT (datetime('now')),
    delivered_at    TEXT
);

CREATE TABLE device_grants (
    device_id TEXT PRIMARY KEY NOT NULL,
    grant_id TEXT NOT NULL,
    generation INTEGER NOT NULL CHECK (generation BETWEEN 1 AND 2147483647),
    capabilities TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    last_sequence INTEGER NOT NULL DEFAULT 0
, push_sequence INTEGER);

CREATE TABLE document_checkpoints (
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    version INTEGER NOT NULL,
    checkpoint TEXT NOT NULL
);

CREATE TABLE episodes (
    id          INTEGER PRIMARY KEY,
    happened_at TEXT NOT NULL,         -- ISO 8601 日期
    summary     TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
, layer TEXT NOT NULL DEFAULT 'personal' CHECK(layer IN ('personal','tenant')));

CREATE VIRTUAL TABLE episodes_fts USING fts5(
    summary, content='episodes', content_rowid='id', tokenize='trigram'
);

CREATE TABLE executor_control (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    stopped BOOLEAN NOT NULL,
    generation INTEGER NOT NULL CHECK (generation BETWEEN 0 AND 2147483647)
);

CREATE TABLE "external_actions" (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES agent_tasks(id) ON DELETE CASCADE,
    session_id TEXT,
    account TEXT NOT NULL,
    envelope TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','started','confirmed','rejected','unknown','draft','unapproved')), workflow_revision TEXT, workflow_cursor TEXT, provider_evidence TEXT, receiver_reference TEXT,
    CHECK ((task_id IS NULL) <> (session_id IS NULL))
);

CREATE TABLE facts (
    id         INTEGER PRIMARY KEY,
    subject    TEXT NOT NULL,          -- 这条事实关于谁/什么，如 'alex'
    content    TEXT NOT NULL,          -- 事实本身
    source     TEXT NOT NULL DEFAULT 'user',  -- 'user' 直接告诉它 / 'consolidation' 提炼
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
, embedding TEXT, kind TEXT NOT NULL DEFAULT 'fact', page_path TEXT, digest TEXT, last_confirmed_at TEXT, confirm_count INTEGER NOT NULL DEFAULT 0, layer TEXT NOT NULL DEFAULT 'personal' CHECK(layer IN ('personal','tenant')));

CREATE VIRTUAL TABLE facts_fts USING fts5(
    subject, content, content='facts', content_rowid='id', tokenize='trigram'
);

CREATE TABLE interaction_receipts (
    session_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    input_json TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('claimed','completed','failed')),
    result_json TEXT,
    events_json TEXT,
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')), turn_id TEXT,
    PRIMARY KEY(session_id, message_id)
);

CREATE TABLE job_completions (
    job_id TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
    notification_enqueued INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE jobs (
    id          TEXT PRIMARY KEY,
    owner       TEXT NOT NULL,
    command     TEXT NOT NULL,
    status      TEXT NOT NULL,
    exit_code   INTEGER,
    log_path    TEXT,
    started_at  TEXT NOT NULL DEFAULT (datetime('now')),
    finished_at TEXT
, run_id TEXT, task_id TEXT, notify_requested INTEGER NOT NULL DEFAULT 0, notify_target TEXT);

CREATE TABLE ledger (
    seq        INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    turn_id    TEXT NOT NULL,
    kind       TEXT NOT NULL,                 -- user | assistant | tool_use | tool_result | image | notice
    payload    TEXT NOT NULL,                 -- 结构化 JSON；转存时是 {ptr,digest,bytes,preview}
    digest     TEXT NOT NULL,                 -- sha256(canonical payload)
    fidelity   TEXT NOT NULL DEFAULT 'exact', -- exact | folded
    at         TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE ledger_turns (
    session_id            TEXT NOT NULL,
    turn_id               TEXT NOT NULL,
    turn_digest           TEXT NOT NULL,        -- 有序行摘要的摘要：轮级篡改证据
    events                INTEGER NOT NULL,
    fidelity              TEXT NOT NULL DEFAULT 'exact',
    preview               TEXT NOT NULL DEFAULT '',
    at                    TEXT NOT NULL DEFAULT (datetime('now')),
    consolidated          INTEGER NOT NULL DEFAULT 0,
    consolidation_tries   INTEGER NOT NULL DEFAULT 0,
    consolidation_next_at TEXT,
    PRIMARY KEY (session_id, turn_id)
);

CREATE TABLE memory_episode_contexts (
    context_digest TEXT PRIMARY KEY,
    source_refs_json TEXT NOT NULL,
    episode_id INTEGER REFERENCES episodes(id) ON DELETE SET NULL
);

CREATE TABLE memory_observations (
    fact_id INTEGER NOT NULL REFERENCES facts(id) ON DELETE CASCADE,
    context_digest TEXT NOT NULL,
    source_refs_json TEXT NOT NULL,
    observed_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY(fact_id, context_digest)
);

CREATE TABLE memory_suppressions (
    key TEXT PRIMARY KEY,
    scope TEXT NOT NULL CHECK(scope IN ('fact','subject')),
    reason TEXT NOT NULL CHECK(reason IN ('deleted','corrected','forgotten_subject')),
    replacement_id INTEGER,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE memory_transient_assessments (
    fact_id INTEGER NOT NULL,
    context_digest TEXT NOT NULL,
    assessment_json TEXT NOT NULL,
    PRIMARY KEY(fact_id,context_digest),
    FOREIGN KEY(fact_id,context_digest) REFERENCES memory_observations(fact_id,context_digest) ON DELETE CASCADE
);

CREATE TABLE memory_validity (
    fact_id INTEGER PRIMARY KEY REFERENCES facts(id) ON DELETE CASCADE,
    valid_from TEXT,
    valid_until TEXT,
    updated_at TEXT NOT NULL DEFAULT (datetime('now')), origin TEXT NOT NULL DEFAULT 'human'
    CHECK(origin IN ('human','consolidation')),
    CHECK(valid_from IS NULL OR julianday(valid_from) IS NOT NULL),
    CHECK(valid_until IS NULL OR julianday(valid_until) IS NOT NULL),
    CHECK(valid_from IS NULL OR valid_until IS NULL OR julianday(valid_from)<julianday(valid_until))
);

CREATE TABLE model_attempts (
    id INTEGER PRIMARY KEY,
    request_id INTEGER NOT NULL REFERENCES model_requests(id),
    transport_state TEXT NOT NULL DEFAULT 'dispatched' CHECK(transport_state IN ('dispatched','response','network_error')),
    http_status INTEGER,
    input_tokens INTEGER,
    output_tokens INTEGER,
    reviewed_at TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE model_requests (
    id INTEGER PRIMARY KEY,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    task_id TEXT REFERENCES agent_tasks(id),
    run_id TEXT REFERENCES task_runs(id),
    round_id TEXT,
    purpose TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    termination TEXT NOT NULL DEFAULT 'in_flight',
    input_tokens INTEGER,
    output_tokens INTEGER,
    cache_read INTEGER,
    cache_creation INTEGER,
    charged INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
, retry_authorized_at TEXT, logical_request_id INTEGER REFERENCES model_requests(id));

CREATE TABLE pending_approvals (
    turn_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    tool TEXT NOT NULL,
    args_preview TEXT NOT NULL,
    reason TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 1,
    expires_at INTEGER NOT NULL,
    PRIMARY KEY (turn_id, request_id)
);

CREATE TABLE "personal_ops_channel_fragments" (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq >= 0),
    body BLOB NOT NULL,
    PRIMARY KEY(account,id,seq),
    FOREIGN KEY(account,id) REFERENCES personal_ops_channel_incoming(account,id)
);

CREATE TABLE "personal_ops_channel_incoming" (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    parts INTEGER NOT NULL CHECK (parts > 0),
    done INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,id)
);

CREATE TABLE "personal_ops_periodic_runs" (
    wake_key TEXT PRIMARY KEY REFERENCES personal_ops_responsibility_runs(wake_key),
    input TEXT NOT NULL,
    deadline_ms INTEGER NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0,
    checkpoint TEXT
, recipient TEXT, send_started INTEGER NOT NULL DEFAULT 0, message_id TEXT, delivery_kind TEXT NOT NULL DEFAULT 'draft'
    CHECK (delivery_kind IN ('draft','chat','feishu')), chat_message_id INTEGER, generate_report INTEGER NOT NULL DEFAULT 0
    CHECK(generate_report IN (0,1)));

CREATE TABLE "personal_ops_responsibilities" (
    id TEXT PRIMARY KEY NOT NULL,
    purpose TEXT NOT NULL,
    sources_json TEXT NOT NULL,
    cron TEXT NOT NULL,
    expires_ms INTEGER NOT NULL,
    budget_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused', 'expired')),
    enabled_ms INTEGER NOT NULL,
    last_slot INTEGER
, revision INTEGER NOT NULL DEFAULT 1 CHECK(revision BETWEEN 1 AND 2147483647), digest_json TEXT, research_task_id TEXT, feishu_recipient TEXT CHECK ((research_task_id IS NULL) = (feishu_recipient IS NULL)), clock_owner TEXT NOT NULL DEFAULT 'cron', plan_json TEXT CHECK(plan_json IS NULL OR json_valid(plan_json)), next_due_ms INTEGER, migration_note TEXT, declaration_zone TEXT);

CREATE TABLE "personal_ops_responsibility_event_cursors" (
    source TEXT NOT NULL,
    event_type TEXT NOT NULL,
    cursor TEXT NOT NULL,
    PRIMARY KEY(source,event_type)
);

CREATE TABLE "personal_ops_responsibility_event_positions" (
    source TEXT NOT NULL,
    event_type TEXT NOT NULL,
    event_id TEXT NOT NULL,
    cursor TEXT NOT NULL,
    fingerprint TEXT NOT NULL, disposition TEXT, duplicates INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(source,event_type,event_id)
);

CREATE TABLE "personal_ops_responsibility_event_samples" (
    source TEXT NOT NULL,
    event_type TEXT NOT NULL,
    fields TEXT NOT NULL CHECK(json_valid(fields)),
    sampled_ms INTEGER NOT NULL, event_id TEXT,
    PRIMARY KEY(source,event_type)
);

CREATE TABLE "personal_ops_responsibility_predecessors" (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id),
    responsibility_id TEXT NOT NULL REFERENCES personal_ops_responsibilities(id)
);

CREATE TABLE "personal_ops_responsibility_reviews" (
    id TEXT PRIMARY KEY,
    duty_id TEXT NOT NULL,
    expected_revision INTEGER NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('create','amend','pause','resume')),
    request TEXT NOT NULL,
    contract_json TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','accepted','superseded','dismissed'))
);

CREATE TABLE "personal_ops_responsibility_revisions" (
    responsibility_id TEXT NOT NULL REFERENCES personal_ops_responsibilities(id),
    revision INTEGER NOT NULL,
    definition TEXT NOT NULL,
    PRIMARY KEY(responsibility_id,revision)
);

CREATE TABLE "personal_ops_responsibility_runs" (
    wake_key TEXT PRIMARY KEY REFERENCES wake_inbox(source_key),
    responsibility_id TEXT NOT NULL REFERENCES personal_ops_responsibilities(id),
    status TEXT NOT NULL CHECK(status IN ('preparing','draft','awaiting','sending','confirmed','review','denied')),
    body TEXT,
    detail TEXT NOT NULL DEFAULT '',
    tools_used INTEGER NOT NULL DEFAULT 0,
    wall_ms INTEGER NOT NULL DEFAULT 0
, lease_until_ms INTEGER, progress_ms INTEGER, outcome TEXT);

CREATE TABLE "personal_ops_schedule_completions" (
    name TEXT NOT NULL,
    minute TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('produced','empty','needs_attention','reviewed')),
    detail TEXT NOT NULL,
    output TEXT NOT NULL,
    preview TEXT NOT NULL,
    output_path TEXT,
    output_written_at TEXT,
    notify_requested INTEGER NOT NULL,
    notify_target TEXT,
    created_at TEXT NOT NULL DEFAULT(datetime('now')),
    enqueued_at TEXT,
    reviewed_at TEXT, output_revision INTEGER NOT NULL DEFAULT 0, output_checkpoint TEXT, notice_started_at TEXT, notice_confirmed_at TEXT, notice_error TEXT,
    PRIMARY KEY(name,minute)
);

CREATE TABLE "personal_ops_schedule_jobs" (
    name TEXT PRIMARY KEY,
    cron TEXT NOT NULL,
    prompt TEXT NOT NULL,
    delivery TEXT NOT NULL DEFAULT 'outbox',
    catch_up INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
, run_at TEXT);

CREATE TABLE "personal_ops_schedule_skips" (
    name TEXT NOT NULL,
    minute TEXT NOT NULL,
    reason TEXT NOT NULL,
    PRIMARY KEY(name,minute,reason)
);

CREATE TABLE "personal_ops_schedule_state" (
    name TEXT PRIMARY KEY,
    last_fired_minute TEXT,
    claimed_minute TEXT,
    -- 1 = 至少一次（错过的补跑一次）；0 = 至多一次（直接放弃，如实告知 stderr）。
    catch_up INTEGER NOT NULL DEFAULT 1,
    -- outbox（默认，写文件）| notify（文件 + 通知器）| quiet（只落盘日志）。
    delivery TEXT NOT NULL DEFAULT 'outbox',
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);

CREATE TABLE receipts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    run_id TEXT,
    kind TEXT NOT NULL,
    ref TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('claimed', 'confirmed', 'failed')),
    evidence_path TEXT,
    observed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE run_model_routes (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id),
    binding TEXT CHECK(binding IS NULL OR json_valid(binding))
);

CREATE TABLE run_round_accounts (
    run_id TEXT NOT NULL REFERENCES task_runs(id) ON DELETE CASCADE,
    round_id TEXT NOT NULL,
    tokens_in INTEGER NOT NULL DEFAULT 0,
    tokens_out INTEGER NOT NULL DEFAULT 0,
    tools_ok INTEGER NOT NULL DEFAULT 0,
    tools_failed INTEGER NOT NULL DEFAULT 0,
    wall_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, round_id)
);

CREATE TABLE session_context (
    session_id TEXT PRIMARY KEY,
    observed_input_tokens INTEGER NOT NULL,
    estimated_input_tokens INTEGER NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE session_permissions (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK(mode IN ('readOnly', 'standard', 'fullAccess')),
    revision INTEGER NOT NULL CHECK(revision > 0 AND revision <= 2147483647)
);

CREATE TABLE session_queue (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL,
    message    TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
, status TEXT NOT NULL DEFAULT 'pending');

CREATE TABLE sessions (
    id         TEXT PRIMARY KEY,
    -- 人起的名字；NULL 时读取侧回退「第一条用户消息」，与 0018 之前的行为一致。
    title      TEXT,
    -- 本会话的工作目录：它同时也是这个会话唯一的可写范围根。NULL = 还没选。
    cwd        TEXT,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    last_at    TEXT
);

CREATE TABLE strategy_control (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    binding TEXT NOT NULL,
    gate TEXT NOT NULL DEFAULT 'null'
, admitted_ms INTEGER NOT NULL DEFAULT 0);

CREATE TABLE task_amendments (
    task_id TEXT NOT NULL REFERENCES agent_tasks(id),
    message_id TEXT NOT NULL,
    instruction TEXT NOT NULL,
    revision INTEGER,
    threshold_minor INTEGER,
    operation_id TEXT REFERENCES tool_operations(id), run_id TEXT REFERENCES task_runs(id),
    UNIQUE(task_id,revision),
    PRIMARY KEY(task_id,message_id)
);

CREATE TABLE task_artifacts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id      TEXT NOT NULL,
    run_id       TEXT NOT NULL DEFAULT '',
    path         TEXT NOT NULL,
    bytes        INTEGER NOT NULL DEFAULT 0,
    written_text TEXT,
    at           TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE(run_id, path)
);

CREATE TABLE task_completions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    run_id TEXT,
    session_id TEXT,
    title TEXT NOT NULL,
    is_goal INTEGER NOT NULL,
    status TEXT NOT NULL,
    reason TEXT NOT NULL,
    notify_requested INTEGER NOT NULL,
    notify_target TEXT,
    created_at TEXT NOT NULL DEFAULT(datetime('now')),
    enqueued_at TEXT
, verification_id TEXT REFERENCES task_verifications(id), summary TEXT);

CREATE TABLE task_dependencies (
    task_id TEXT NOT NULL REFERENCES agent_tasks(id),
    prerequisite_id TEXT NOT NULL REFERENCES agent_tasks(id),
    first_completion_id INTEGER NOT NULL,
    PRIMARY KEY (task_id, prerequisite_id),
    CHECK (task_id <> prerequisite_id)
);

CREATE TABLE task_dispatch (
    task_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL UNIQUE,
    turn_id TEXT NOT NULL UNIQUE,
    message TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','claimed','finished','interrupted')),
    created_at TEXT NOT NULL DEFAULT(datetime('now')),
    finished_at TEXT
, attachments_json TEXT NOT NULL DEFAULT '[]', origin_message_id TEXT, research_parent_run TEXT REFERENCES task_runs(id));

CREATE TABLE task_events (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id  TEXT NOT NULL,
    run_id   TEXT,
    seq      INTEGER NOT NULL DEFAULT 0,
    kind     TEXT NOT NULL,
    detail   TEXT,
    at       TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE task_input_conditions (
    condition_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL UNIQUE,
    source TEXT NOT NULL,
    event_key TEXT NOT NULL,
    description TEXT NOT NULL,
    expires_at TEXT,
    event_id TEXT,
    payload_json TEXT,
    received_at TEXT,
    consumed_run_id TEXT,
    created_at TEXT NOT NULL DEFAULT(datetime('now'))
);

CREATE TABLE task_input_events (
    source TEXT NOT NULL,
    event_id TEXT NOT NULL,
    condition_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    received_at TEXT NOT NULL DEFAULT(datetime('now')),
    PRIMARY KEY(source,event_id)
);

CREATE TABLE task_input_waits (
    task_id TEXT PRIMARY KEY,
    condition_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK(state IN ('waiting','claimed','cancelled')),
    created_at TEXT NOT NULL DEFAULT(datetime('now'))
);

CREATE TABLE task_job_wait_members (
    task_id TEXT NOT NULL REFERENCES task_job_waits(task_id) ON DELETE CASCADE,
    job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, job_id)
);

CREATE TABLE task_job_waits (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id) ON DELETE CASCADE,
    run_id TEXT NOT NULL REFERENCES task_runs(id) ON DELETE CASCADE,
    turn_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE task_leases (
    task_id TEXT PRIMARY KEY,
    owner TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE TABLE task_pause_fences (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id) ON DELETE CASCADE,
    paused_at TEXT NOT NULL DEFAULT(datetime('now'))
);

CREATE TABLE task_plan_snapshots (
    task_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    steps_json TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (task_id, version)
);

CREATE TABLE task_review_bases (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id) ON DELETE CASCADE,
    base_commit TEXT NOT NULL
);

CREATE TABLE task_reviews (
    task_id TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
    run_id TEXT NOT NULL,
    review_json TEXT NOT NULL,
    PRIMARY KEY (task_id, run_id)
);

CREATE TABLE task_runs (
    id           TEXT PRIMARY KEY,
    task_id      TEXT NOT NULL,
    session_id   TEXT,
    turn_id      TEXT,
    status       TEXT NOT NULL DEFAULT 'running',
    rounds       INTEGER NOT NULL DEFAULT 0,
    tokens_in    INTEGER NOT NULL DEFAULT 0,
    tokens_out   INTEGER NOT NULL DEFAULT 0,
    tools_ok     INTEGER NOT NULL DEFAULT 0,
    tools_failed INTEGER NOT NULL DEFAULT 0,
    stop_reason  TEXT,
    started_at   TEXT NOT NULL DEFAULT (datetime('now')),
    ended_at     TEXT
, executor TEXT NOT NULL DEFAULT 'react'
    CHECK(executor IN ('react','reviewed_document','workflow','hybrid')),
    strategy TEXT NOT NULL DEFAULT 'react'
    CHECK(strategy IN ('direct_response','react','plan_and_execute','adaptive_planning','workflow','hybrid','multi_agent','event_driven')));

CREATE TABLE task_sources (
    task_id     TEXT PRIMARY KEY,
    channel     TEXT NOT NULL,
    chat_id     TEXT NOT NULL,
    message_id  TEXT NOT NULL,
    sender_id   TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
, account_id TEXT);

CREATE TABLE task_steps (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id         TEXT NOT NULL,
    run_id          TEXT,
    seq             INTEGER NOT NULL,
    kind            TEXT NOT NULL DEFAULT 'tool',
    tool            TEXT,
    input_json      TEXT,
    status          TEXT NOT NULL DEFAULT 'running',
    note            TEXT,
    idempotency_key TEXT,
    output_digest   TEXT,
    started_at      TEXT NOT NULL DEFAULT (datetime('now')),
    ended_at        TEXT
);

CREATE TABLE task_verifications (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES agent_tasks(id),
    run_id TEXT NOT NULL REFERENCES task_runs(id),
    round_id TEXT NOT NULL,
    acceptance_json TEXT NOT NULL,
    checks_json TEXT NOT NULL,
    files_json TEXT NOT NULL,
    previous_id TEXT REFERENCES task_verifications(id),
    measured_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE tool_operations (
    id TEXT PRIMARY KEY,
    task_id TEXT REFERENCES agent_tasks(id),
    run_id TEXT REFERENCES task_runs(id),
    turn_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    round_id TEXT NOT NULL,
    execution_key TEXT NOT NULL,
    tool TEXT NOT NULL,
    input_json TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    origin TEXT NOT NULL DEFAULT 'checkpoint' CHECK(origin IN ('checkpoint','recovered_checkpoint')),
    status TEXT NOT NULL DEFAULT 'intent' CHECK(status IN ('intent','succeeded','failed','reconciled_success','reconciled_failure','not_executed')),
    output_digest TEXT,
    evidence TEXT,
    started_at TEXT NOT NULL DEFAULT (datetime('now')),
    settled_at TEXT, output_preview TEXT, tool_use_id TEXT NOT NULL DEFAULT '', strategy_observation TEXT,
    UNIQUE(turn_id,round_id,execution_key)
);

CREATE TABLE trigger_executions (
    wake_key TEXT PRIMARY KEY REFERENCES wake_inbox(source_key),
    kind TEXT NOT NULL CHECK(kind IN ('cron','action')),
    input TEXT NOT NULL,
    phase TEXT NOT NULL DEFAULT 'ready' CHECK(phase IN ('ready','leased','executing','prepared','settled')),
    generation INTEGER NOT NULL DEFAULT 0,
    lease_until INTEGER NOT NULL DEFAULT 0,
    started_ms INTEGER,
    result TEXT,
    completed_reply TEXT
);

CREATE TABLE turn_checkpoints (
    turn_id      TEXT PRIMARY KEY,
    session_id   TEXT NOT NULL,
    user_message TEXT NOT NULL,
    messages_json TEXT NOT NULL,
    iterations   INTEGER NOT NULL DEFAULT 0,
    usage_json   TEXT NOT NULL DEFAULT '{}',
    status       TEXT NOT NULL DEFAULT 'open',
    updated_at   TEXT NOT NULL DEFAULT (datetime('now'))
, run_id TEXT, step_seq INTEGER NOT NULL DEFAULT 0, plan_version INTEGER, round_id TEXT, round_no INTEGER CHECK(round_no > 0), start_input_json TEXT, operation_step INTEGER NOT NULL DEFAULT 0);

CREATE TABLE wake_inbox (
    source_key TEXT PRIMARY KEY,
    target_task TEXT NOT NULL,
    payload TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'delivered', 'reconcile')),
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    settled_at TEXT
, responsibility_revision INTEGER, due_ms INTEGER, event_json TEXT);

CREATE TABLE workbench_documents (
    task_id TEXT PRIMARY KEY REFERENCES agent_tasks(id),
    version INTEGER NOT NULL CHECK(version=1),
    revision INTEGER NOT NULL,
    checkpoint TEXT NOT NULL,
    offered_at INTEGER NOT NULL DEFAULT 0,
    grant_policy INTEGER,
    closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0,1))
);

CREATE INDEX agent_tasks_current_turn ON agent_tasks(current_turn_id) WHERE current_turn_id IS NOT NULL;

CREATE INDEX approval_push_expiry ON approval_push_attempts(expires_at);

CREATE INDEX authorization_run ON authorization_decisions(run_id, id);

CREATE INDEX browser_owner ON "computer_use_browser_sessions"(owner_session_id);

CREATE INDEX chat_log_consolidated_idx ON chat_log (consolidated);

CREATE INDEX chat_log_consolidation_batches ON chat_log(consolidated,consolidation_batch,consolidation_next_at);

CREATE INDEX chat_log_session_idx ON chat_log (session_id);

CREATE INDEX chat_log_task_idx ON chat_log (task_id);

CREATE UNIQUE INDEX chat_task_notice ON chat_log(session_id,source,task_id,notice_key)
WHERE notice_key IS NOT NULL;

CREATE INDEX desktop_task_receipts ON "computer_use_desktop_receipts"(task_id);

CREATE UNIQUE INDEX facts_subject_content_unique ON facts(layer, subject, lower(trim(content)));

CREATE INDEX idx_action_grants_lookup ON action_grants(account, resource, action);

CREATE INDEX idx_agent_instances_def ON agent_instances(definition_id, status);

CREATE INDEX idx_agent_tasks_session_created ON agent_tasks(session_id, created_at DESC);

CREATE INDEX idx_agent_tasks_status ON agent_tasks(status, created_at ASC);

CREATE INDEX idx_approval_log_turn ON approval_log(turn_id, decided_at DESC);

CREATE INDEX idx_control_leases_owner ON "computer_use_control_leases"(owner_session_id);

CREATE INDEX idx_control_leases_task ON "computer_use_control_leases"(task_id);

CREATE INDEX idx_deliveries_pending ON deliveries(state, created_at) WHERE state IN ('pending','sending');

CREATE INDEX idx_deliveries_task ON deliveries(task_id, created_at DESC);

CREATE INDEX idx_jobs_owner_started ON jobs(owner, started_at DESC);

CREATE INDEX idx_receipts_task ON receipts(task_id, kind);

CREATE INDEX idx_task_artifacts_task ON task_artifacts(task_id, id DESC);

CREATE INDEX idx_task_events_task ON task_events(task_id, id);

CREATE INDEX idx_task_events_task_seq ON task_events(task_id, seq);

CREATE INDEX idx_task_runs_status ON task_runs(status, started_at ASC);

CREATE INDEX idx_task_runs_task ON task_runs(task_id, started_at DESC);

CREATE INDEX idx_task_runs_turn ON task_runs(turn_id);

CREATE UNIQUE INDEX idx_task_steps_key ON task_steps(idempotency_key)
    WHERE idempotency_key IS NOT NULL;

CREATE INDEX idx_task_steps_run ON task_steps(run_id, seq);

CREATE INDEX idx_task_steps_task ON task_steps(task_id, id);

CREATE INDEX idx_turn_checkpoints_status ON turn_checkpoints(status, updated_at DESC);

CREATE INDEX idx_wake_inbox_state ON wake_inbox(state);

CREATE UNIQUE INDEX interaction_receipt_turn ON interaction_receipts(session_id,turn_id);

CREATE INDEX jobs_run ON jobs(run_id);

CREATE INDEX jobs_task ON jobs(task_id);

CREATE INDEX ledger_session_idx ON ledger (session_id, seq);

CREATE INDEX ledger_turn_idx ON ledger (session_id, turn_id, seq);

CREATE INDEX ledger_turns_pending ON ledger_turns (consolidated, at);

CREATE INDEX mail_actions_open_session ON "external_actions"(session_id,account)
    WHERE state IN ('queued','started','unknown') AND session_id IS NOT NULL;

CREATE INDEX mail_actions_task ON "external_actions"(task_id);

CREATE INDEX model_attempts_request ON model_attempts(request_id,id);

CREATE INDEX model_requests_logical ON model_requests(logical_request_id);

CREATE INDEX model_requests_owner ON model_requests(run_id,round_id);

CREATE INDEX model_requests_pending ON model_requests(task_id) WHERE charged=0 AND input_tokens IS NOT NULL;

CREATE INDEX pending_channel_incoming ON "personal_ops_channel_incoming"(account,id) WHERE done=0;

CREATE INDEX pending_channel_notices ON channel_notices(account_id) WHERE claimed_at IS NULL;

CREATE INDEX research_evidence_by_task ON "deep_research_run_evidence"(task_id);

CREATE INDEX responsibilities_expiry ON "personal_ops_responsibilities"(expires_ms) WHERE status != 'expired';

CREATE INDEX responsibility_clock ON "personal_ops_responsibilities"(clock_owner,status);

CREATE INDEX responsibility_due ON "personal_ops_responsibilities"(next_due_ms) WHERE status='active';

CREATE UNIQUE INDEX responsibility_event_position_cursor ON "personal_ops_responsibility_event_positions"(source,event_type,cursor);

CREATE INDEX responsibility_event_subscribers ON "personal_ops_responsibilities"(
    json_extract(plan_json,'$.trigger.source'), json_extract(plan_json,'$.trigger.eventType')
) WHERE status='active' AND json_extract(plan_json,'$.trigger.kind')='event';

CREATE INDEX responsibility_model_requests ON model_requests(created_at) WHERE purpose='responsibility';

CREATE INDEX responsibility_reviews_pending ON "personal_ops_responsibility_reviews"(duty_id) WHERE state='pending';

CREATE INDEX responsibility_run_live ON "personal_ops_responsibility_runs"(responsibility_id, lease_until_ms)
    WHERE status IN ('preparing','awaiting','sending');

CREATE INDEX schedule_completions_pending ON "personal_ops_schedule_completions"(notify_requested,enqueued_at);

CREATE INDEX session_queue_fifo ON session_queue (session_id, id);

CREATE UNIQUE INDEX session_queue_one_claim ON session_queue(session_id) WHERE status = 'claimed';

CREATE INDEX sessions_recent ON sessions(last_at DESC);

CREATE INDEX task_amendments_run ON task_amendments(run_id) WHERE run_id IS NOT NULL;

CREATE INDEX task_children_by_parent ON agent_tasks(parent_task_id) WHERE parent_task_id IS NOT NULL;

CREATE INDEX task_completions_pending ON task_completions(notify_requested,enqueued_at);

CREATE INDEX task_delivery_latest ON task_completions(task_id, id DESC);

CREATE INDEX task_dependencies_by_prerequisite ON task_dependencies(prerequisite_id);

CREATE INDEX task_dispatch_pending ON task_dispatch(state, created_at);

CREATE INDEX task_input_waits_pending ON task_input_waits(state,created_at);

CREATE INDEX task_verifications_latest ON task_verifications(task_id,run_id,measured_at);

CREATE INDEX tool_operations_run ON tool_operations(run_id, status);

CREATE INDEX tool_operations_task ON tool_operations(task_id,started_at);

CREATE INDEX tool_operations_wire ON tool_operations(turn_id,round_id,tool_use_id,status);

CREATE INDEX trigger_execution_queue ON trigger_executions(kind,phase,lease_until);

CREATE INDEX weekly_reports_by_duty ON "personal_ops_responsibility_runs"(responsibility_id);

CREATE VIEW active_document_runs AS
SELECT r.id,r.task_id,r.turn_id FROM task_runs r
WHERE r.executor='reviewed_document' AND r.status IN ('running','waiting','suspended')
  AND r.id=(SELECT latest.id FROM task_runs latest WHERE latest.task_id=r.task_id
            ORDER BY latest.started_at DESC,latest.rowid DESC LIMIT 1);

CREATE VIEW active_facts AS SELECT f.* FROM facts f LEFT JOIN memory_validity v ON v.fact_id=f.id
WHERE (v.valid_from IS NULL OR julianday(v.valid_from)<=julianday('now'))
AND (v.valid_until IS NULL OR julianday(v.valid_until)>julianday('now'))
/* active_facts(id,subject,content,source,created_at,embedding,kind,page_path,digest,last_confirmed_at,confirm_count) */;

CREATE VIEW authorized_periodic_runs AS
SELECT p.wake_key FROM personal_ops_periodic_runs p
JOIN wake_inbox w ON w.source_key=p.wake_key
JOIN personal_ops_responsibility_runs a ON a.wake_key=w.source_key
JOIN personal_ops_responsibilities r ON r.id=a.responsibility_id
WHERE a.status='preparing' AND w.state='pending' AND r.status='active'
AND r.revision=w.responsibility_revision
AND min(p.deadline_ms,r.expires_ms)>unixepoch('subsec')*1000;

CREATE VIEW durable_facts AS SELECT f.* FROM active_facts f LEFT JOIN memory_validity v ON v.fact_id=f.id
WHERE v.valid_from IS NULL AND v.valid_until IS NULL
/* durable_facts(id,subject,content,source,created_at,embedding,kind,page_path,digest,last_confirmed_at,confirm_count) */;

CREATE VIEW pending_task_dependencies AS
SELECT d.task_id, d.prerequisite_id
FROM task_dependencies d
WHERE NOT EXISTS (
    SELECT 1 FROM task_completions c
    WHERE c.task_id=d.prerequisite_id AND c.id>=d.first_completion_id
      AND c.status='done' AND c.verification_id IS NOT NULL
);

CREATE VIEW ready_task_dispatches AS
SELECT d.task_id, d.rowid AS dispatch_order
FROM task_dispatch d JOIN agent_tasks t ON t.id=d.task_id
WHERE d.state='pending' AND t.status='pending'
  AND NOT EXISTS (SELECT 1 FROM task_pause_fences p WHERE p.task_id=t.id)
  AND NOT EXISTS (SELECT 1 FROM pending_task_dependencies w WHERE w.task_id=t.id);

CREATE VIEW received_periodic_runs AS
SELECT p.wake_key FROM personal_ops_periodic_runs p JOIN personal_ops_responsibility_runs r USING(wake_key)
WHERE r.status IN ('draft','confirmed') AND
    CASE WHEN json_valid(p.checkpoint)
        THEN json_type(p.checkpoint,'$.phase.Delivered.id')='text'
         AND length(json_extract(p.checkpoint,'$.phase.Delivered.id')) > 0
         AND json_extract(p.checkpoint,'$.phase.Delivered.operation')=json_extract(p.checkpoint,'$.operation.id')
         AND json_extract(p.checkpoint,'$.phase.Delivered.digest')=json_extract(p.checkpoint,'$.reviews[#-1].digest')
         AND json_extract(p.checkpoint,'$.reviews[#-1].allowed')=1
    END;

CREATE VIEW research_evidence AS
SELECT e.task_id, e.state_json FROM deep_research_run_evidence e
WHERE e.rowid = (SELECT MAX(r.rowid) FROM deep_research_run_evidence r WHERE r.task_id = e.task_id);

CREATE VIEW responsibility_snapshots AS
SELECT id,revision,json_object(
    'purpose',purpose,'sources',json(sources_json),'cron',cron,'expiresMs',expires_ms,
    'budget',json(budget_json),'researchTaskId',research_task_id,'feishuRecipient',feishu_recipient,
    'digest',json(digest_json),'status',status,'plan',json(plan_json),'migrationNote',migration_note
) AS definition FROM personal_ops_responsibilities;

CREATE VIEW unreviewed_task_usage AS
SELECT r.task_id, a.id AS attempt_id
FROM model_attempts a
JOIN model_requests r ON r.id=a.request_id
JOIN agent_tasks t ON t.id=r.task_id
WHERE a.input_tokens IS NULL AND a.reviewed_at IS NULL
  AND json_extract(t.budget_json,'$.tokens') IS NOT NULL;

CREATE TRIGGER attach_request_to_new_run AFTER INSERT ON task_runs
WHEN EXISTS (SELECT 1 FROM model_requests WHERE turn_id=NEW.turn_id AND task_id=NEW.task_id AND run_id IS NULL)
BEGIN
    UPDATE task_runs SET tokens_in=tokens_in+(
        SELECT COALESCE(SUM(input_tokens),0) FROM model_requests
        WHERE turn_id=NEW.turn_id AND task_id=NEW.task_id AND run_id IS NULL AND charged=1
    ), tokens_out=tokens_out+(
        SELECT COALESCE(SUM(output_tokens),0) FROM model_requests
        WHERE turn_id=NEW.turn_id AND task_id=NEW.task_id AND run_id IS NULL AND charged=1
    ) WHERE id=NEW.id;
    UPDATE model_requests SET run_id=NEW.id
        WHERE turn_id=NEW.turn_id AND task_id=NEW.task_id AND run_id IS NULL;
END;

CREATE TRIGGER charge_model_request AFTER UPDATE OF charged ON model_requests
WHEN OLD.charged=0 AND NEW.charged=1 AND NEW.task_id IS NOT NULL AND NEW.input_tokens IS NOT NULL
BEGIN
    UPDATE task_runs SET tokens_in=tokens_in+NEW.input_tokens,
        tokens_out=tokens_out+NEW.output_tokens WHERE id=NEW.run_id;
    UPDATE agent_tasks SET spent_tokens=spent_tokens+NEW.input_tokens+NEW.output_tokens
        WHERE id=NEW.task_id;
    INSERT INTO run_round_accounts(run_id,round_id,tokens_in,tokens_out)
        SELECT NEW.run_id,NEW.round_id,NEW.input_tokens,NEW.output_tokens WHERE NEW.round_id IS NOT NULL
        ON CONFLICT(run_id,round_id) DO UPDATE SET tokens_in=tokens_in+excluded.tokens_in,
            tokens_out=tokens_out+excluded.tokens_out;
END;

CREATE TRIGGER check_checkpoint_executor BEFORE INSERT ON turn_checkpoints
WHEN EXISTS (SELECT 1 FROM task_runs WHERE executor='reviewed_document'
             AND (id=NEW.run_id OR turn_id=NEW.turn_id))
BEGIN SELECT RAISE(ABORT,'Turn checkpoint belongs to a different executor'); END;

CREATE TRIGGER check_checkpoint_rebinding BEFORE UPDATE OF run_id,turn_id ON turn_checkpoints
WHEN EXISTS (SELECT 1 FROM task_runs WHERE executor='reviewed_document'
             AND (id=NEW.run_id OR turn_id=NEW.turn_id))
BEGIN SELECT RAISE(ABORT,'Turn checkpoint belongs to a different executor'); END;

CREATE TRIGGER enforce_request_token_budget BEFORE INSERT ON model_requests
WHEN EXISTS (
    SELECT 1 FROM agent_tasks t WHERE t.id=NEW.task_id AND t.spent_tokens >= json_extract(t.budget_json,'$.tokens')
)
BEGIN
    SELECT RAISE(ABORT,'Task token budget exhausted before model request');
END;

CREATE TRIGGER episodes_ad AFTER DELETE ON episodes BEGIN
    INSERT INTO episodes_fts(episodes_fts, rowid, summary) VALUES ('delete', old.id, old.summary);
END;

CREATE TRIGGER episodes_ai AFTER INSERT ON episodes BEGIN
    INSERT INTO episodes_fts(rowid, summary) VALUES (new.id, new.summary);
END;

CREATE TRIGGER facts_ad AFTER DELETE ON facts BEGIN
    INSERT INTO facts_fts(facts_fts, rowid, subject, content) VALUES ('delete', old.id, old.subject, old.content);
END;

CREATE TRIGGER facts_ai AFTER INSERT ON facts BEGIN
    INSERT INTO facts_fts(rowid, subject, content) VALUES (new.id, new.subject, new.content);
END;

CREATE TRIGGER facts_au AFTER UPDATE ON facts BEGIN
    INSERT INTO facts_fts(facts_fts, rowid, subject, content) VALUES ('delete', old.id, old.subject, old.content);
    INSERT INTO facts_fts(rowid, subject, content) VALUES (new.id, new.subject, new.content);
END;

CREATE TRIGGER immutable_task_executor BEFORE UPDATE OF executor ON task_runs
WHEN NEW.executor<>OLD.executor BEGIN SELECT RAISE(ABORT,'Task run executor is immutable'); END;

CREATE TRIGGER main_task_completion AFTER INSERT ON task_completions
WHEN NEW.session_id='jeeves-main' AND NEW.status IN ('done','produced_unverified','failed','cancelled')
BEGIN
    INSERT INTO chat_log(role,session_id,source,task_id,notice_key,content)
    VALUES('assistant',NEW.session_id,'task_completion',NEW.task_id,CAST(NEW.id AS TEXT),
        NEW.title || ' · ' || NEW.task_id || char(10) || NEW.status || ' · ' || NEW.reason);
END;

CREATE TRIGGER main_task_decision AFTER INSERT ON pending_approvals
BEGIN
    INSERT OR IGNORE INTO chat_log(role,session_id,source,task_id,notice_key,content)
    SELECT 'assistant',t.session_id,'task_decision',t.id,NEW.request_id||':'||NEW.version,
        t.title || ' · ' || t.id || char(10) || NEW.args_preview || char(10) ||
        '批准 / Approve: approve ' || NEW.request_id || ' v' || NEW.version || char(10) ||
        '拒绝 / Deny: deny ' || NEW.request_id || ' v' || NEW.version
    FROM task_runs r JOIN agent_tasks t ON t.id=r.task_id
    WHERE r.turn_id=NEW.turn_id AND t.session_id='jeeves-main';
END;

CREATE TRIGGER main_task_decision_restored AFTER UPDATE OF version ON pending_approvals
WHEN NEW.version <> OLD.version
BEGIN
    INSERT INTO chat_log(role,session_id,source,task_id,notice_key,content)
    SELECT 'assistant',session_id,'task_decision',task_id,NEW.request_id||':'||NEW.version,
        NEW.args_preview || char(10) || 'Approve: approve ' || NEW.request_id || ' v' || NEW.version ||
        char(10) || 'Deny: deny ' || NEW.request_id || ' v' || NEW.version
    FROM chat_log WHERE source='task_decision' AND session_id='jeeves-main'
        AND notice_key=OLD.request_id||':'||OLD.version;
END;

CREATE TRIGGER model_attempt_budget BEFORE INSERT ON model_attempts
WHEN EXISTS (
    SELECT 1 FROM model_requests r JOIN unreviewed_task_usage u ON u.task_id=r.task_id
    WHERE r.id=NEW.request_id
)
BEGIN
    SELECT RAISE(ABORT,'Previous model attempt has unknown usage against the task budget. Review before authorizing another request.');
END;

CREATE TRIGGER model_attempt_usage AFTER UPDATE OF termination ON model_requests
WHEN NEW.input_tokens IS NOT NULL AND NEW.output_tokens IS NOT NULL
BEGIN
    UPDATE model_attempts SET input_tokens=NEW.input_tokens,output_tokens=NEW.output_tokens
    WHERE id=(SELECT MAX(id) FROM model_attempts WHERE request_id=NEW.id)
      AND http_status BETWEEN 200 AND 299;
END;

CREATE TRIGGER model_request_first_target AFTER INSERT ON model_requests
WHEN NEW.logical_request_id IS NULL
BEGIN
    UPDATE model_requests SET logical_request_id=NEW.id WHERE id=NEW.id;
END;

CREATE TRIGGER queue_origin_notice AFTER UPDATE OF status ON agent_tasks
WHEN NEW.status <> OLD.status AND NEW.status IN ('done','failed','cancelled','needs_attention')
BEGIN
    INSERT INTO channel_notices(task_id,account_id,chat_id,message_id,status,title,reason)
    SELECT NEW.id,s.account_id,s.chat_id,s.message_id,NEW.status,NEW.title,NEW.last_stop_reason
    FROM task_sources s WHERE s.task_id=NEW.id AND s.channel='lark' AND length(s.account_id)>0;
END;

CREATE TRIGGER record_responsibility_creation AFTER INSERT ON "personal_ops_responsibilities" BEGIN
    INSERT INTO personal_ops_responsibility_revisions SELECT * FROM responsibility_snapshots WHERE id=NEW.id;
END;

CREATE TRIGGER record_responsibility_revision AFTER UPDATE OF revision ON "personal_ops_responsibilities" BEGIN
    INSERT INTO personal_ops_responsibility_revisions SELECT * FROM responsibility_snapshots WHERE id=NEW.id;
END;

CREATE TRIGGER task_completion_committed AFTER UPDATE OF status ON agent_tasks
WHEN NEW.status<>OLD.status AND NEW.status IN ('done','failed','cancelled','suspended','needs_attention')
BEGIN
    INSERT INTO task_completions(task_id,run_id,session_id,title,is_goal,status,reason,notify_requested,notify_target)
    VALUES(NEW.id,(SELECT CASE WHEN COUNT(*)=1 THEN MIN(id) END FROM task_runs
        WHERE task_id=NEW.id AND (turn_id=COALESCE(OLD.current_turn_id,NEW.current_turn_id)
        OR (turn_id IS NULL AND id=COALESCE(OLD.current_turn_id,NEW.current_turn_id)))),NEW.session_id,NEW.title,
        NEW.goal_condition IS NOT NULL,
        CASE WHEN NEW.status='done' AND NEW.acceptance_json='[]' AND NEW.goal_condition IS NULL THEN 'produced_unverified' ELSE NEW.status END,
        CASE
            WHEN NEW.status='done' THEN COALESCE(NEW.last_stop_reason,'Task output produced; inspect its acceptance evidence')
            WHEN NEW.status='failed' THEN COALESCE(NEW.last_stop_reason,'Task failed; inspect the execution record')
            WHEN NEW.status='cancelled' THEN 'Task cancelled by the user'
            ELSE COALESCE(NEW.suspend_reason,NEW.last_stop_reason,'Task stopped for review')
        END,
        NEW.completion_notify_requested,NEW.completion_notify_target);
END;

CREATE TRIGGER task_completion_unverified_goal AFTER INSERT ON task_completions
WHEN NEW.status='done' AND EXISTS(SELECT 1 FROM agent_tasks WHERE id=NEW.task_id AND acceptance_json='[]')
BEGIN
    UPDATE task_completions SET status='produced_unverified',verification_id=NULL WHERE id=NEW.id;
END;

CREATE TRIGGER task_completion_verification AFTER INSERT ON task_completions
WHEN NEW.status='done'
BEGIN
    UPDATE task_completions SET verification_id=(SELECT id FROM task_verifications
        WHERE task_id=NEW.task_id AND run_id=NEW.run_id
        AND acceptance_json=(SELECT acceptance_json FROM agent_tasks WHERE id=NEW.task_id)
        AND checks_json=(SELECT checks_json FROM agent_tasks WHERE id=NEW.task_id) ORDER BY rowid DESC LIMIT 1)
        WHERE id=NEW.id;
END;

INSERT INTO computer_use_desktop_model (id, profile_id) VALUES (1, NULL);
INSERT INTO executor_control (id, stopped, generation) VALUES (1, 0, 0);
