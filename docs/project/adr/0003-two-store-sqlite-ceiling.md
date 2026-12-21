---
description: Cap local SQLite storage at state/instrukt.db for all authoritative operational state plus optional state/history.db for searchable history indexing.
number: 3
date: 2026-12-05
---

# Two-Store SQLite Ceiling — ADR

## Context

Under an earlier storage rule that equated single-writer ownership with separate database files, instrukt accumulated twelve SQLite databases on disk: eleven paired with application advisory lock files (`state/instrukt.db`, `state/history.db`, `state/company-replies.db`, `state/review.db`, `state/review-publication.db`, `state/review-observation.db`, `state/requested-review.db`, `state/thread-retention.db`, `state/history-requests.db`, per-company `knowledge-proposals.db`, and a short-lived `state/effect-intents.db`), plus `state/connector-read-back.sqlite` (which uses SQLite's own WAL locking and busy timeout with no application advisory lock file).

Several of those databases held a single table or a single row (for example, a one-row last-pass outcome or a foreground extraction request queue), while others duplicated operational state across separate files to avoid brief write contention on `state/instrukt.db`. Separating tables into per-concern database files multiplied lock-file management, backup and pre-migration upgrade registration, and cross-database reconciliation complexity. Under the inherited handoff contract in `sdlc/policy/state-storage`, third-party writes execute directly through vendor SDKs, CLIs, or brokers rather than local pre-effect outboxes, removing the remaining pressure for dedicated outbox database files.

## Decision

Cap local SQLite storage at **two databases**:

1. `state/instrukt.db` — the sole SQLite database for all authoritative local operational state (work records, conversation bindings, review verdicts, minimal sync cursors and watermarks, and other operational tables). Single-writer ownership is enforced logically at the module and table boundary inside `state/instrukt.db` using SQLite WAL mode and short transactions, never by introducing a new SQLite database file per concern or role.
2. `state/history.db` — an optional per-computer SQLite database solely for searchable conversation history indexing, separated because its bulk append/purge volume, optional module lifecycle, and independent rebuild characteristics differ fundamentally from operational state.

## Alternatives Considered

- **One SQLite database per owning context or writer role:** Rejected because it produced twelve separate SQLite files and eleven application lock files, expanded backup and upgrade migration surfaces, required cross-database reconciliation code, and encouraged single-table or single-row databases merely to isolate brief WAL writes.
- **Single SQLite database including searchable history:** Rejected because full-text history indexing carries high-volume write and purge churn and an optional module lifecycle that should remain independently toggleable and rebuildable without bloating or contending with operational state in `state/instrukt.db`.

## Consequences

- **Positive:** Eliminates database and lock-file sprawl, shrinks backup and pre-migration upgrade surfaces, removes cross-database synchronization boilerplate, and establishes a clear structural ceiling enforceable in architecture, plan, build, and commit reviews.
- **Negative:** All operational writers sharing `state/instrukt.db` must keep SQLite write transactions short and never hold a database lock or transaction across network I/O.
- **Migration cost:** Existing satellite SQLite stores fenced as known divergences in `project/instrukt/design/architecture/homes` require explicit consolidation into `state/instrukt.db` (or `state/history.db` for history-owned state) with clean forward migration on upgrade before the runtime reaches the two-store steady state.

## Status

Superseded in part by ADR-0007 and ADR-0013: the numeric store ceiling is replaced by the registered-stores rule (which also admits `state/activity.db` and `state/helpdesk.db`); default consolidation in `state/instrukt.db` and the ban on ad-hoc per-feature, per-writer, and outbox databases remain in force.
