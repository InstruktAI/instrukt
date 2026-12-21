---
visibility: internal
number: 7
date: 2026-12-08
description: Keep evaluation evidence (governed activity and runtime activity) in one separate per-home SQLite store, state/activity.db, beside state/instrukt.db and optional state/history.db.
---

# Separate Activity Store for Evaluation Evidence — ADR

## Context

Evaluation needs evidence beyond the work record: one entry for each governed
action agents and people take through instrukt, on every deployment and
whatever the log level, and compact facts about what agents do directly in
their runtime, kept after the runtime deletes the thread. ADR-0003 capped
local SQLite storage at `state/instrukt.db` for authoritative operational
state plus optional `state/history.db` for searchable history, so the
question was whether this evidence belongs inside `state/instrukt.db` or in a
store of its own. The human who owns ADR-0003 decided on one separate store
for both kinds of evidence, on these grounds:

- **No shared write moment.** An evidence entry shares no transaction with a
  work-record change, and a lost entry must never fail the command it
  describes, so placing it in `state/instrukt.db` buys no atomicity.
- **Hot reads stay lock-free.** Documentation and workspace reads run many
  times per session and take no writer lock today. Recording them inside
  `state/instrukt.db` would put every one of them behind `state/writer.lock`
  and the runner's stamp, review and reflection writes.
- **Growth stays away from the work record.** The evidence only grows, and is
  to be kept as long as possible; its growth and any later expiry churn stay
  out of the file holding the work record's only copy.
- **Damage stays contained.** A faulty migration of, or damage to, evidence
  cannot reach authoritative work records.

Volume is not the reason: measured runtime acts are about eight thousand a day
on a busy computer, with governed actions assumed to be of the same order.

## Decision

Evaluation evidence — governed actions, session attribution, runtime acts and
the bookkeeping of their capture — lives in one SQLite database per home,
`state/activity.db`, separate from `state/instrukt.db` and from
`state/history.db`. The local SQLite ceiling is three stores: `state/instrukt.db`
for authoritative operational state, optional `state/history.db` for
searchable history, and `state/activity.db` for evaluation evidence. It is not
a precedent for a store per feature: a further store still needs a decision of
its own.

## Alternatives Considered

- **Tables inside `state/instrukt.db`.** Rejected for the four grounds above:
  every governed read would take the writer lock or need a second write
  discipline inside the same file, evidence growth would sit in the work
  record's file, and a migration of evidence would put work records at risk,
  all for an atomicity no evidence write needs.
- **Two stores, one for governed activity and one for runtime activity.**
  Rejected: both kinds share one owner, one lifecycle, one retention and one
  reader, are joined by session for every question asked of them, and differ
  only in their writer. A second file would add a second migration, backup and
  upgrade registration for no separation either kind needs.
- **The event log.** Rejected: the event log records facts for others to react
  to and publishes each one over the messaging spine. Nobody reacts to an
  evaluation entry; appending one per command would add publication work and
  writer-lock transactions to every hot read.
- **Inside `state/history.db`.** Rejected: history is a switchable module with
  its own owner and a dialogue-only content contract, and its bulk purge and
  reclamation cycle differs from append-only evidence that must exist where
  history is off.
- **Structured log files.** Rejected: logs follow the log level and serve
  defect-finding, and a file spool read back into a store later would be
  storage used as a handoff between components.

## Consequences

- **Positive:** governed reads record without touching `state/instrukt.db` or
  its writer lock; the work record's file is not grown or put at risk by
  evidence; evidence growth and any future expiry are decided for one file
  without affecting operational state.
- **Negative:** a third store joins the upgrade boundary's migrations and
  pre-migration backup, and is one more file the home backup carries. Its
  writers — every invoking process and the runner's capture — serialize
  through `state/activity.lock`, so each write must stay a short local
  transaction. A question joining evidence with the work record reads two
  files and has no cross-file transaction, which every such reader must
  accept.
- **Precluded:** placing evaluation evidence in `state/instrukt.db`,
  `state/history.db` or a per-feature store.

## Status

Superseded in part by ADR-0013: the numeric three-store ceiling is replaced by the registered-stores rule; the `state/activity.db` decision and the four separation criteria remain in force.
