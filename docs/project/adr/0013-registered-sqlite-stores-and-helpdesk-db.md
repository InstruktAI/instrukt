---
visibility: internal
number: 13
date: 2026-12-21
description: Replace the numeric local SQLite store ceiling with a registered-stores rule grounded in sdlc/policy/state-storage and register state/helpdesk.db for stranger-facing help-desk state.
---
# Registered SQLite Stores and Dedicated Help-Desk Store — ADR

## Context

ADR-0003 stopped ad-hoc SQLite sprawl (twelve databases, several holding a
single row or a local pre-effect outbox) by capping local storage at two
databases (`state/instrukt.db` and optional `state/history.db`). ADR-0007
subsequently registered a third store, `state/activity.db`, on four concrete
engineering grounds — no shared transaction with `state/instrukt.db`, keeping
hot writes off `state/writer.lock`, keeping independent growth and expiry churn
out of the operational database, and containing migration or corruption blast
radius — while explicitly noting that any further store still requires a
decision of its own.

When compressed into `project/instrukt/principle/one-home-per-concern` and
`project/instrukt/design/architecture/homes`, those principles became a rigid
numeric cap ("capped at three databases"). As a result, stranger-facing jailed
help-desk conversations, turns, and up-to-64 KiB audited tool-call payloads
were initially placed inside `state/instrukt.db`, even though
`sdlc/policy/state-storage` distinguishes operational state from high-churn
history and logs with incompatible retention lifecycles.

Stranger-facing help-desk data (across WhatsApp, Telegram, website chat, and
future public channels) satisfies all four ADR-0007 separation grounds:

- **No shared write moment.** Visitor conversations, turns, audited tool steps,
  email-verification tokens and links, daily per-person caps, and hand-over
  state share no transaction with instrukt's work records, runner event log, or
  company-member state. Only `jailed_failure_episodes` shares a transaction
  with `OperatorAttentionRequested` in `events` and therefore stays in
  `state/instrukt.db`.
- **Independent write and lock isolation.** External stranger traffic stays
  completely off `state/writer.lock`, preventing public traffic bursts from
  contending with internal operational writes.
- **Incompatible retention and GDPR erasure lifecycle.** Help-desk records
  carry direct personal data of external visitors (verified emails, channel
  identifiers, message transcripts, and tool-call payloads) requiring tiered
  automatic pruning, secure deletion, `VACUUM` / WAL truncation, and atomic
  right-to-erasure / right-of-access operations by company and email without
  locking or rewriting `state/instrukt.db`.
- **Blast-radius containment.** High-volume stranger traffic, help-desk schema
  evolution, and destructive erasure/reclamation runs cannot corrupt or bloat
  authoritative operational records in `state/instrukt.db`.

## Decision

1. **Replace the hardcoded numeric store ceiling with a registered-stores
   rule** grounded in `sdlc/policy/state-storage` and ADR-0007's four criteria,
   preserving ADR-0003's anti-sprawl discipline:
   - Operational state consolidates in `state/instrukt.db` by default.
     Single-table or single-row satellite databases, per-writer lock-splitting
     databases, and local pre-effect outbox databases remain prohibited.
   - A distinct workload with no shared transaction with `state/instrukt.db`
     earns its own registered SQLite store (and paired advisory lock file) only
     through an ADR and an explicit registration entry in
     `project/instrukt/design/architecture/homes` demonstrating an incompatible
     retention or erasure lifecycle, independent write/lock isolation, or
     blast-radius boundary.
2. **Register `state/helpdesk.db`** (serialized under `state/helpdesk.lock`) as
   the single dedicated per-home SQLite store for all stranger-facing help-desk
   state across channels (WhatsApp, Telegram, website chat widget, and other
   public channels):
   - Holds `helpdesk_conversations`, `helpdesk_turns`, and `helpdesk_steps`
     (moved out of `state/instrukt.db` via a verified copy-then-drop forward
     migration at the `instrukt install` boundary), plus downstream
     `help-desk-flow` tables (email-verification tokens and links, cross-channel
     daily caps, and human hand-over state).
   - `jailed_failure_episodes` remains in `state/instrukt.db` because opening
     an episode atomically appends `OperatorAttentionRequested` to `events`.
   - Joins the backup-first upgrade boundary (`instrukt install` and live
     `instrukt backup restore`), dynamic `instrukt backup` SQLite snapshotting,
     and the fixed live-home restore lock set (`state/helpdesk.lock`).

## Alternatives Considered

- **Keep help-desk conversations, turns, and tool steps inside
  `state/instrukt.db`:** Rejected because external stranger traffic contends
  with `state/writer.lock`, up-to-64 KiB tool audit payloads bloat the
  operational work-record database, and GDPR erasure + `VACUUM` / WAL
  truncation would lock and rewrite `state/instrukt.db`.
- **Raise the hardcoded numeric cap from three to four:** Rejected because
  replacing one arbitrary integer with another repeats the doctrine defect —
  future storage decisions should be judged against `sdlc/policy/state-storage`
  and ADR-0007's four criteria via an ADR rather than an integer budget.
- **Per-channel or per-visitor SQLite files / flat JSONL files:** Rejected
  because GDPR right-to-erasure and right-of-access by `(company, email)`,
  cross-channel daily caps, and atomic cascade deletion across conversations,
  turns, steps, and verification links require one indexed transactional store
  per home across all help-desk channels.

## Consequences

- **Positive:** Stranger traffic, tiered retention pruning, and GDPR erasure +
  `VACUUM` run entirely inside `state/helpdesk.db` under `state/helpdesk.lock`
  without touching `state/instrukt.db` or `state/writer.lock`; doctrine now
  teaches sound storage-boundary judgment while keeping anti-sprawl rules
  intact.
- **Negative:** One additional registered SQLite store (`state/helpdesk.db`)
  and lock file (`state/helpdesk.lock`) join the upgrade boundary, pre-migration
  backup, and live-home restore lock set. Readers joining help-desk state with
  operational state accept no cross-file transaction.
- **Precluded:** Unregistered per-feature or per-writer SQLite databases, local
  pre-effect outbox databases, and placing stranger-facing help-desk records
  back into `state/instrukt.db`.
