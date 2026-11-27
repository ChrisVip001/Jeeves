# Architecture 2.0 Phase 0 · Target architecture

[简体中文](target.zh.md) · [Current](current.md) · [Contracts](contracts.md) · [Migration and validation](migration.md)

## 1. Decision and scope

**Recommend an independent Engine and a removable Assistant application inside the same modular Rust deployment.** Recoveries, operations and human authority must share contracts. Keep proven implementations, replace superseded execution paths. The [local implementation record](migration.md#7-local-implementation-and-evidence) tracks which boundaries have landed and how they were verified.

An engine-only host must create, approve, run, pause, recover and verify a task using a temporary SQLite store and a scripted model or deterministic strategy, with no Assistant, Web, device or channel package. The product must still give immediate results in chat and optionally hand off to the same durable task and return destination. One execution trace does not imply a task card for every message.

No separate repositories, services, full event sourcing, generic third-party SDK, dynamic plugin host, enterprise IAM or live-user cutover in early phases. Breaking internal APIs, schema and wire is acceptable. Losing evidence, renewing authority on behalf of users or replaying writes is not.

## 2. Options and tradeoffs

| Option | Benefit and decision |
| --- | --- |
| Keep app-server central and split modules or introduce plugin hooks | Small diff, but retains C01/C03/C04 and forces the second strategy into the same product object or a parallel ledger. An extraction technique only. |
| **One runtime with a strategy contract, plus Assistant composition** | One tenant owner and transactional store can support ReAct and deterministic execution. Costs state and wire migration. Prove boundaries in a thin slice before fixing crate count. **Recommended.** |
| External durable workflow or service split | Distributed execution primitives, but extra credential and consistency boundaries do not solve verification or unsafe effects. Revisit only when measured load or deployment requires it. |
| Rewrite or long-lived dual execution | Easier clean-sheet naming or comparison, higher risk of losing verified behavior or duplicating effects. Offline shadow data is useful, dual writers/senders are not. |

The shared contract covers recovery, policy, budget and side effects. It need not express every capability in a DSL. Use data/skills to compose unforeseen user requests, and code only for genuinely new adapters or domain rules.

## 3. Layers and dependency rules

```mermaid
flowchart TD
    H["Composition and wire host"] --> A["Assistant application"]
    H --> R["Execution Runtime"]
    H --> S["Harness strategies"]
    H --> P["Capability packs"]
    H --> W["Store, provider, tool and executor adapters"]
    A --> R
    R --> K["Domain Kernel and inward ports"]
    S --> K
    P --> K
    W --> K
```

| Layer | Allowed and forbidden dependencies |
| --- | --- |
| Kernel | IDs, transitions, values, narrow contracts. No SQL, wire DTO, prompt, filesystem, HTTP or provider SDK. |
| Runtime | Kernel plus transaction, clock, dispatch, policy, model, tool and strategy ports. No concrete SQLite, Harness, product or executor. No tool-name rules for particular domains. |
| Harness | Stable input/observation/decision contracts and bounded model semantics. No DB, devices, authorization writes, external execution or truth claims about completion. |
| Adapters and packs | Implement ports. Packs can contribute schema, strategy, verifier and view through narrow host interfaces. No `Server`, raw systemic mutation, authority from a descriptor or cross-tenant memory. |
| Assistant, wire and host | Orchestrate product intake and composition. DTOs at edge. Go/TS/Swift cannot decide completion or treat UI as dispatch proof. No shell-to-shell implementation dependency. |

Use locked Cargo metadata to enforce normal, dev/build and feature-specific edges, and build/test the engine-only closure. Cover actual TS imports, generated types, private HTTP and executor contracts. Neither Swift nor Tauri can own work state. Keep the same deployable engine for source and hosted installations.

## 4. One Runtime, two strategies

Prove ReAct and a deterministic workflow first. Both propose model requests, operations, waits, verification and delivery to one owner. They share identity, approval, recovery and terminal settlement. A conversation Turn can point to a Run without requiring a Task. A scheduled occurrence can parent a Run without a Conversation. Persist child runs only when independent lifecycle, recovery or accounting requires them.

Retain SQLite, local execution ownership and lease fencing. Responsibility owns an approved trigger definition, revision and occurrence admission, not a second executor. Import old cron into trigger commands. Give the control plane a revisioned IdleSnapshot. Keep future triggers or subscriptions resident until a safe wake-and-drain contract passes deployment tests. Do not promise exactly-once external delivery.

## 5. Capability, context and extension proofs

Domain, execution strategy and governance are orthogonal. Compose versioned pack descriptors for tools, data schemas, optional strategies, permission requirements, verifiers, projections and evaluations. Compile or load declarative data first, not arbitrary code. A skill gives procedure, MCP exposes tools, and a pack composes evidence and behavior. Pin configuration at admission, intersect authority, and enforce revocation regardless of pin.

- **Public research.** Reuse body-bound receipts, evidence lineage, exact scope and conflict rules, question coverage and independent checks. Put price, flight and site parsing outside the loop. Reuse research evidence for light answers through an app choice.
- **Workspace document delivery.** Build a second pack with structured files and deterministic verification. Prove no change to Runtime or ReAct is required to register it. Coding isolation may be extracted later.
- **Unseen weekly report.** Combine an unfamiliar topic, three approved structured sources, approved window, file check and private delivery. Missing source becomes an explicit gap and not a fake completion. Revisions, pause, resume and repeat events reuse occurrence snapshots and approval boundaries.
- **Context.** Render source-labeled projection from immutable instructions, revisions, wait decisions, receipts and evidence. Scope optional memory, skills, summaries and provider continuation separately. Missing memory may degrade a response but not authority. Pin continuation by wire and retain human edit/forget behavior.
