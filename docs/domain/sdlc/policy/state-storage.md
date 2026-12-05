---
eval: true
description: Where durable state lives and how it is kept — persistence earned over ephemeral defaults, classified by nature, owner and loss cost, consolidated into the primary store with short local transactions, delegating external handoffs to third-party SDKs or brokers without local outboxes or pre-effect intent stores, with declared scope and lifecycle.
---

# State Storage — Policy

## Rules

### Persistence is earned, not default

- Ephemeral state is the default: keep state in process memory, compute it on
  demand, emit it to structured logs, or exchange it over live calls, RPC, or
  the message broker.
- State earns durable storage only when losing it on process restart destroys
  authoritative user or system intent that no external source can reconstruct,
  or when a compact correlation bookmark (such as a conditional-read validator
  or high-water cursor) is needed to keep external reads bounded.
- **Never persist** live runtime diagnostics or status summaries, transient
  in-flight work or job handles, or inter-component command and status handoffs
  (storage-as-IPC). When losing a piece of state on crash costs only retrying
  the operation or waiting for the next scheduled pass, it stays ephemeral and
  never enters a database or state file.

### Durable state is classified before it is stored

Before a design gives a piece of state a home, it states:

- **Nature.** Authoritative: the source of truth for a fact. Derived: a cache,
  projection or working copy rebuilt from a named source. External bookkeeping:
  compact local correlation state for another system, such as conditional-read
  validators or cursors. Transient: in flight within one operation.
- **Owner.** The one component that writes it
  (`sdlc/principle/architectural-defaults`, State has a single owner). Single-writer
  ownership of a concern is logical; it does not require a dedicated database.
- **Loss cost.** What losing it forces: nothing, recomputation, a conditional
  cold re-read, or lost authoritative intent.

### Durability follows authoritative value, not external handoffs

- Authoritative local state whose loss destroys facts no other system holds is
  persisted by its owner when learned, surviving restarts, upgrades and crashes.
  Compact conditional-read validators and cursors may be persisted when needed
  to keep remote reads bounded, while the remote system remains the source of
  truth.
- External handoffs (calls to external APIs, issue trackers, chat, mail,
  brokers, or external runtimes) run through the external service's SDK, CLI,
  or message broker (`sdlc/policy/substrate-anchoring`). Pass the remote's
  native idempotency key where it offers one; where it does not, accept a rare
  crash-window duplicate rather than persisting pre-effect intent, a local
  outbox, or a custom retry queue. Pre-effect persistence applies only when
  approved intent explicitly requires preventing duplicate irreversible
  financial, legal, or destructive side effects.
- External systems remain the source of truth for their own state; read them
  through their SDK with conditional requests rather than maintaining local
  shadow mirrors.
- A derived store states how it is rebuilt and what the rebuild costs. State of
  any other nature never lives inside a derived store, because rebuilding the
  store destroys it.

### The medium follows the state's shape

- **In-memory / ephemeral** holds transient in-flight work, live runtime status
  and diagnostics, derived results that are cheap to recompute, and
  inter-component request or status handoffs. It lives in process memory,
  structured logs, or live transport/RPC — never in a state file or database.
- **A state file** holds durable state that stays small and bounded, has one
  owner, is read whole or by key, and is never queried across. It is one
  document per owner and scope, written whole and atomically: written beside the
  previous version, then renamed over it.
- **A database** holds durable state that grows without a fixed bound, takes
  frequent partial updates, is queried or indexed, or must change several
  records in one atomic transaction. Concurrent ephemeral callers are a
  coordination concern, not a justification to introduce a database.

### Consolidate into the primary store

- Local authoritative state and compact external bookkeeping live in the
  application's existing primary store, using short local transactions that
  never span external network I/O. Contention is controlled by keeping
  transactions short and off external I/O, not by multiplying databases.
- Introducing an additional durable store is warranted only when a distinct
  workload has an incompatible storage or retention lifecycle (such as an
  independently pruned large full-text archive) that the primary store cannot
  serve cleanly.
- This consolidation rule governs new placement and deliberate consolidation
  work; touching an unrelated existing store does not force wholesale store
  migration on an unrelated delivery.

### Scope and lifecycle are declared

- Each piece of state names its scope: one machine, one project, one home, or
  the cluster. State that belongs to a responsibility moving between computers,
  such as serving a project, moves with that responsibility through a defined
  transfer.
- A store that grows names its bound and how its entries retire. Current state
  is kept apart from history and logs, so retention prunes history and never
  removes durable state that is still current.

## Rationale

- Persisting transient requests, live status readouts, or inter-component IPC
  into databases or disk files ("storage-as-IPC" and "database-as-RAM") drags
  ephemeral state into schemas, migrations, locking, backups, and stale-cache
  bugs without adding real reliability — when a process dies mid-request, the
  caller retries or queries live state once it returns.
- Authoritative local state kept only in memory or inside a rebuildable cache is
  lost on restart or rebuild, destroying user or system intent no outside source
  can restore.
- Chasing crash-window exactly-once delivery across third-party APIs with local
  pre-effect intent stores or outboxes invents distributed-transaction machinery
  around services whose SDKs or brokers already own transport, retry, and
  deduplication — while still failing to prove whether an uncertain remote call
  succeeded. Accepting rare benign crash duplicates eliminates whole classes of
  bespoke persistence and recovery complexity.
- Mirroring remote sources of truth into local shadow stores creates stale
  copies and reconciliation bugs; conditional SDK reads keep remote systems
  authoritative without local mirrors.
- A database brings a schema, migrations, locking, and backup/upgrade surface; a
  state file brings none of these but is rewritten whole. Matching the medium to
  the state's shape pays each cost only where needed.
- Multiplying databases per background writer or concern fragments schemas,
  migrations, locks, and operational recovery without solving latency caused by
  holding transactions across external I/O. Short local transactions in the
  primary store avoid both contention and store proliferation.
- A store that mixes current state with history is either pruned by age, losing
  current state, or never pruned, growing without bound.

## Scope

All durable state a delivery introduces, relocates or changes, in every
project.

## Enforcement

- The architecture records each piece of durable state against these rules
  (`sdlc/procedure/lifecycle/prepare/architecture`), and architecture review
  verifies the record (`sdlc/procedure/lifecycle/prepare/review-architecture`).
- Work without a reviewed architecture carries the same record in its plan,
  because where durable state is stored is a structural decision
  (`sdlc/policy/preparation-artifact-quality`, Structural decisions carry
  architecture review).
- Build and commit review reject undeclared durable state, unwarranted
  persistence of transient, diagnostic, or IPC state (including durable request
  receipts not required by approved intent), unwarranted local outboxes or
  pre-effect intent stores for third-party handoffs, shadow mirrors, and
  unjustified separate databases (`sdlc/policy/definition-of-done-lanes`,
  Paradigm-fit assessment).

## Exceptions

None.
