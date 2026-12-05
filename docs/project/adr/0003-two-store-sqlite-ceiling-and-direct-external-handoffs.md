---
description: Cap local SQLite storage at state/instrukt.db plus optional state/history.db and execute third-party handoffs directly through vendor SDKs, CLIs, or brokers without local pre-effect outboxes.
number: 3
date: 2026-12-05
---

# Two-Store SQLite Ceiling and Direct External Handoffs — ADR

## Context

Under an earlier storage rule that equated single-writer ownership with separate database files and mandated pre-effect local persistence before network calls, instrukt accumulated twelve SQLite databases and matching advisory lock files on disk: `state/instrukt.db`, `state/history.db`, `state/company-replies.db`, `state/connector-read-back.sqlite`, `state/review.db`, `state/review-publication.db`, `state/review-observation.db`, `state/requested-review.db`, `state/thread-retention.db`, `state/history-requests.db`, per-company `knowledge-proposals.db`, and a short-lived `state/effect-intents.db`.

Several of those databases held a single table or a single row (for example, a one-row last-pass outcome or a foreground extraction request queue), while others functioned as local pre-effect outboxes and shadow mirrors in front of GitHub or Slack APIs. That proliferation compounded lock-file management, backup and pre-migration upgrade registration, cross-database reconciliation, and code size without achieving true exactly-once external delivery across crash windows.

## Decision

Cap local SQLite storage at **two databases**:

1. `state/instrukt.db` — the sole store for all authoritative local operational state (work records, conversation bindings, review verdicts, minimal sync cursors and watermarks, and other operational tables). Single-writer ownership is enforced logically at the module and table boundary inside `state/instrukt.db` using SQLite WAL mode and short transactions, never by creating a new database file per concern or role.
2. `state/history.db` — an optional per-computer database solely for searchable conversation history indexing, separated because its bulk write volume, optional module lifecycle, and independent rebuild/purge characteristics differ fundamentally from operational state.

Execute outbound third-party writes (GitHub comments and reviews, chat connector replies, external API calls) directly through the third-party service's SDK, CLI, or broker (`sdlc/policy/state-storage`), passing native idempotency keys where the remote service provides them and tolerating rare crash-window duplicates otherwise. Do not introduce local pre-effect intent stores, outbound reply outbox databases, or local shadow mirrors of remote state.

## Alternatives Considered

- **One SQLite database per owning context or writer role:** Rejected because it produced twelve separate databases and lock files, expanded backup and upgrade migration surfaces, required cross-database reconciliation code, and encouraged single-table or single-row databases to avoid brief WAL lock contention.
- **Mandatory local pre-effect outbox or intent store before every external network write:** Rejected because persisting local intent before an HTTP call does not prevent duplicate external effects when a process crashes after the remote call succeeds and before local confirmation writes; it adds thousands of lines of custom outbox, retry, and reconciliation machinery for a guarantee it cannot deliver.
- **Single SQLite database including searchable history:** Rejected because full-text history indexing carries high-volume append/purge churn and an optional module lifecycle that should remain independently toggleable and rebuildable without bloating or contending with operational state in `state/instrukt.db`.

## Consequences

- **Positive:** Eliminates database and lock-file sprawl, shrinks backup and upgrade migration surfaces, removes bespoke outbox and mirror machinery, and establishes a clear ceiling enforceable in architecture, plan, build, and commit reviews.
- **Negative:** A process crash between a completed third-party API call and local completion recording can produce a rare duplicate external write when the remote service offers no idempotency key; this trade-off is accepted explicitly over maintaining local outbox stores.
- **Negative:** All operational writers sharing `state/instrukt.db` must keep database transactions short and never hold a SQLite write transaction or lock across network I/O.
- **Migration cost:** Existing satellite SQLite stores fenced as known divergences in `project/instrukt/design/architecture/homes` require explicit consolidation into `state/instrukt.db` (or `state/history.db` for history-owned state) with clean forward migration on upgrade before every runtime reaches the two-store steady state.
