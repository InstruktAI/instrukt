---
source_sha256: 20fce2aa762f837e9afb20aa01d261524e95bcb9f37af3f7c142a4228e483f08
model: antigravity
---
- scope = every platform project; bounded-context ownership, single state owner, contract-only crossings and layer direction invariant.
- MAY override composition, surface or scaffold defaults only for evidenced semantics justifying another established shape; MUST redraw and review changed ownership boundaries, NEVER bypass locally.
### 1. Event-driven service composition
- PREFER new behavior producing | consuming platform bus events; service crossings should be expressible as events. MUST explicitly justify direct synchronous calls by required latency | transaction semantics; choose synchronous when required, document why.
- NEVER glue scripts by cross-service file handoffs or create an HTTP endpoint per behavior in place of event consumers.
### 2. Domain-driven boundaries
- MUST organize by bounded contexts owning concepts, vocabulary, decisions and state; align services/modules where practical. NEVER infer ownership from topology.
- MUST cross domains by explicit events, commands, queries | well-defined APIs; NEVER reach into internals or reimplement another context's rules.
### 3. State has a single owner
- MUST assign exactly one service per durable datum; others read via documented APIs | owner events. NEVER access another service's database.
- MUST store state only where domain needs it; transient calculations stateless. NEVER store state in environment variables.
- MAY cache | replicate for read performance with explicit cache status, documented source of truth and replication mechanism; events signal replication.
### 4. Event taxonomy discipline
- MUST check platform registry before proposing events, reuse applicable types, coordinate new names/shapes under established conventions -- ad-hoc types hide contracts.
### 5. Layered ownership
- layer direction = Edge (UI/API adapters translate raw input to typed core requests, never decide) -> Core (business logic/domain services decide, never translate) -> Infrastructure (storage/transport execute mechanically, never decide).
### 6. CLI-first agency
- MUST give every project a CLI as primary caller-invoked surface; every command has a named caller able to reach and run it (person, role procedure, hook, integrator | pipeline). MUST hide pipeline-only plumbing from agents' help.
- MUST follow platform CLI: progressive help, structured subcommands, idempotent operations, typed arguments.
### 7. Standard scaffolds for surfaces
- MUST use platform flavors for API endpoints, frontend pages and CLI commands; missing flavor -> flavor-set TODO, never one-off scaffold.
### 8. Observability as default
- MUST log structured decisions through project framework per language logging policy (fields, interpolation, direct-output prohibitions); NEVER direct production stdout where structured logging required.
- MUST measure handlers, service boundaries and decision points; trace non-trivial request paths across services. NEVER log tokens, credentials or PII; full UUIDs in logs and API responses.
### 9. Configuration via typed schemas
- MUST follow platform typed configuration pattern, detect drift at startup, document new keys in platform config spec; NEVER env-var soup or untyped string-keyed maps.
### 10. Callers receive their outcome within their wait
- MUST fit caller's interaction model and budget: synchronous when caller intentionally waits for bounded completion; asynchronous when interactive/shared request boundary cannot block on unbounded background work. Synchronous transaction MAY run inside asynchronous work.
- MUST asynchronous work return runtime/broker native handle to caller, run outside request, and deliver or expose eventual outcome back to requesting caller; durable receipt or persistent request queue ONLY when approved product intent explicitly requires surviving process restart across independent caller sessions (`sdlc/policy/state-storage`).
- MUST name cost for paying callers (remote trips, shared locks, history-dependent reads) and keep shared locks off slow I/O. NEVER use storage-as-IPC (DB/files for transient commands, requests or live status instead of direct calls/live RPC/event bus), persist ephemeral state (transient requests, in-flight handles, live diagnostics where crash loss only means retry/next pass), or let frequent path cost grow with history.
- project-specific structural choices = `docs/project/design/architecture/...`.
