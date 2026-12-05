---
description: Durable pre-effect intent and settlement home for bounded external effects other than starting a session, isolating background external writers from the state database while keeping active deduplication and reconciliation state separate from retired history.
delivered_by: [external-effect-intent-home]
---

# External Effect Intent — Spec

## Required reads

- [project/instrukt/design/architecture/homes](../../../design/architecture/homes.md)
- [sdlc/policy/state-storage](../../../../domain/sdlc/policy/state-storage.md)

## What it is

The single shared architectural home for durable pre-effect intent before
bounded external effects whose outcome must be recognised afterwards, other than
starting a session (which remains with keyed session start under
`project/instrukt/spec/feature/runner/session-continuity`).

Before performing an external write whose duplication must be prevented or whose
outcome must be confirmed across crashes — such as GitHub reflection refusals,
escalation notices, bounded replies, or future external connector writes — a
caller records durable intent here first. A crash between recording intent and
recording the external response leaves an unsettled intent that recovery can
settle through targeted lookup on the recorded target surface without repeating
the effect. Once settled, the retained receipt lets normal rounds recognise what
instrukt already wrote without reading the outside system
(`project/instrukt/design/architecture/homes`).

The `runner` bounded context owns this store and its contract; features and
other contexts (such as `work` and `company`) consume it exclusively through its
published contract and never write its tables directly or build per-feature
intent tables (`project/instrukt/principle/one-home-per-concern`).

## Canonical fields

### Effect identity and reconciliation payload

Every recorded intent is uniquely addressed among active intents by a
deterministic four-part effect identity supplied by the caller:

| Field | Contract |
| --- | --- |
| `system` | Non-empty external system identifier (for example `github` or a connector kind). |
| `target` | Non-empty canonical identifier of the external resource being acted upon (for example a repository issue or pull request). |
| `kind` | Non-empty owner-qualified effect kind distinguishing distinct effects against the same target (for example a refusal, escalation notice, or fixed reply). |
| `idempotency_key` | Non-empty deterministic key derived from the triggering domain fact so repeated encounters of the same owed effect compute the exact same identity. |

Alongside the key, recording an intent stores:

- **Reconciliation marker (`reconciliation_marker`):** non-empty deterministic
  marker the caller embeds in or associates with the external write so targeted
  recovery can verify whether the effect already landed.
- **Target surface (`target_surface`):** non-empty canonical address of the
  external surface where the write lands, so targeted recovery queries the exact
  destination surface even when the trigger came from a different surface.
- **Optional scope (`scope_key`):** non-empty caller-owned lifecycle scope
  grouping related active receipts (for example one todo or pull request) so
  settled deduplication receipts retire together when that scope closes.
- **Optional metadata (`metadata`):** bounded caller-owned context for
  reconciliation or diagnostics; secrets and unbounded payloads are never
  stored here.

All required identifiers and payload fields are validated non-empty and bounded
at entry; invalid inputs are refused before touching storage.

### Lifecycle and crash recovery

The store keeps active state in one table and retired history in a separate
table (`sdlc/policy/state-storage`), enforcing every transition atomically:

1. **Record intent before acting (`pending`).** Recording a new effect identity
   persists an active `pending` intent with attempt count starting at one and
   its creation and last-attempt timestamps, then commits before the caller
   performs the external write.
   - If the identity is already active and `settled`, recording writes nothing
     and returns the existing settled receipt; the caller skips the external
     write and performs no external read.
   - If the identity is already active and `pending`, recording preserves the
     existing intent untouched (keeping its original reconciliation marker and
     target surface) and returns it so the caller runs targeted recovery
     instead of blindly repeating the write.
2. **Direct settlement (`pending` -> `settled`, source `direct`).** When the
   external call confirms success, the caller settles the `pending` intent with
   the optional external receipt identifier and optional receipt metadata.
   Settling a missing or already-settled intent is refused rather than silently
   overwriting an existing receipt.
3. **Targeted recovery and reconciliation (`pending` -> `settled`, source
   `reconciled`, or retry, or cancel).** When a later pass discovers a `pending`
   intent (either by re-encountering the key or by listing unsettled intents for
   its system, target, kind, or scope), the caller queries only the recorded
   `target_surface` for the recorded `reconciliation_marker`:
   - If the outside system already holds the verified effect, the caller settles
     the intent with source `reconciled` and the discovered external receipt
     identifier without repeating the external write.
   - If the outside system confirms the effect did not land and the effect is
     still owed, the caller records a retry attempt (incrementing the attempt
     count and updating the attempt timestamp), executes the external write, and
     settles directly on confirmation.
   - If a lookup or external call fails transiently, the caller may record the
     failure summary on the `pending` intent and leave it unsettled for a later
     pass.
   - If the outside system confirms the effect did not land and the effect is no
     longer owed (for example its target was removed), the caller cancels the
     `pending` intent with a non-empty reason. Cancellation moves the attempt
     atomically out of active state into retired history with outcome
     `cancelled`, so a later valid request for the same key can begin fresh
     while an audit trail remains in history until pruned. A `settled` intent
     cannot be cancelled.
4. **Scope and entry retirement (`settled` -> history).** Active `settled`
   receipts stay active as long as their deduplication scope remains live and
   are never pruned by age. When a caller retires a closed scope (or a single
   settled receipt), only `settled` intents move atomically from active state
   into retired history with outcome `settled` and a retirement timestamp. Any
   `pending` intent in that scope stays in active state untouched and is
   reported in the retirement result so unsettled writes are never dropped.
   Retiring a single intent that is still `pending` is refused.
5. **Bounded history pruning.** Age-based retention pruning deletes expired
   entries in bounded batches from retired history alone. Pruning never reads
   or deletes active `pending` intents or active `settled` receipts.

### Storage classification and write isolation

This store follows `sdlc/policy/state-storage`:

| Property | Value |
| --- | --- |
| Store and lock | `state/effect-intents.db` (SQLite, WAL journal mode, owner-only permissions, leaf symlink refusal) under `state/effect-intents.lock`. |
| Nature | External bookkeeping (active pre-effect intents and settled external receipts recording what instrukt intended to write or confirmed written on an outside system) and retired history (completed/cancelled audit entries kept in a separate history table). |
| Single owner | The `runner` bounded context (`crates/instrukt-runner`); no other context or feature opens its database file or writes its tables directly. |
| Loss cost | Repeated external effect (losing a `pending` intent or active `settled` receipt causes the next pass to repeat a bounded external write that already occurred; losing retired history loses only historical audit records with no behavioral impact). |
| Medium | Dedicated SQLite WAL database managed through core's reusable store machinery: grows with active scopes and historical entries, requires indexed lookup by key, pending status, and scope, and performs multi-row atomic transitions (such as scope retirement). |
| Write isolation | Dedicated advisory lock `state/effect-intents.lock`, never shared with `state/writer.lock` or `state/runner.lock`. Background writers (reflection loops, pollers, outboxes) commit short local transactions under `state/effect-intents.lock` without ever contending with interactive commands waiting on `state/instrukt.db` (`state/writer.lock`). Callers never hold `state/effect-intents.lock` across external network I/O and never nest `state/effect-intents.lock` with `state/writer.lock`. |
| Lock-free reads | Reading a single active intent, listing unsettled intents, listing a scope's active intents, or reading retired history takes no lock and respects the command's store-access mode (including sidecar-free snapshot reads). An absent store reads as empty without creating files or sidecars. |
| Upgrade boundary and backup | Declared to runner's backup-first upgrade boundary (`project/instrukt/spec/feature/runner/module-installation`) for lock-free schema inspection (`instrukt install --check`), pre-migration backup, and forward migration (`instrukt install` and live `instrukt backup restore`), with behind/newer/below-baseline refusal on ordinary opens and reads. Dynamically included in encrypted home backup snapshots, with `state/effect-intents.lock` registered in live-home restore's fixed lock set (`project/instrukt/spec/feature/runner/home-backup`). |
| Scope and transfer | Per home (`INSTRUKT_HOME` on one computer). Preserved by encrypted home backup and guarded restore; moving a single project or todo across computers does not yet transfer this store (`project/instrukt/design/architecture/homes`, No home yet). |
| Bound and retirement | Active state is bounded by active scopes and currently unsettled writes; settled receipts leave active state only on explicit caller retirement (`retire` or `retire_scope`), never by age. Retired history is bounded by age-based retention pruned in bounded batches from the history table alone. |

### Published contract

`runner` exposes a Rust API over this store for internal consumers (`work`,
`runner`, `company`, and future connectors):

- **Validated identity and input types** for effect keys, new intents,
  settlement payloads, query filters, and retirement/outcome summaries.
- **Lock-free read operations** on a home handle: lookup by effect key, list
  pending intents by optional system/target/kind/scope filter, list active
  intents by system and scope, and list retired history by optional filter.
- **Locked write handle** acquired under `state/effect-intents.lock`: begin an
  intent (atomic record-or-return-existing), record a retry attempt or failure
  note on a pending intent, settle a pending intent (direct or reconciled),
  cancel a pending intent, retire one settled intent or all settled intents in a
  scope, and prune expired retired history in bounded batches.
- **Upgrade-boundary descriptor** registering `state/effect-intents.db` with
  runner's installation and restore boundary.

## Use cases

### UC-EEI1: Recording pre-effect intent and suppressing duplicate external writes after settlement

```gherkin
Given an isolated instrukt home with no prior external-effect intent recorded for a deterministic effect identity
When a consumer records pre-effect intent with a reconciliation marker and target surface before performing an external write
Then the intent is persisted durably as pending before the external call runs
And when the consumer settles the intent directly with the confirmed external receipt
Then the intent transitions to settled with its recorded external receipt
And when a subsequent round encounters the same deterministic effect identity
Then the home returns the existing settled receipt directly without prompting any external lookup or repeating the external write
```

### UC-EEI2: Crash recovery settles an already-landed unsettled intent through targeted reconciliation without duplicating the write

```gherkin
Given an external-effect intent was recorded as pending before a crash left its outcome unsettled
When recovery inspects unsettled intents or re-encounters the same effect identity
Then the home preserves and returns the original pending intent with its reconciliation marker and target surface instead of starting a duplicate attempt
And when targeted lookup on that target surface confirms the effect already landed and recovery settles it as reconciled
Then the intent becomes settled with reconciled provenance and no second external write is needed
```

### UC-EEI3: Scope retirement and history pruning preserve active deduplication and reconciliation state

```gherkin
Given a scope holds both settled deduplication receipts and an unsettled pending intent, alongside settled receipts in another active scope
When the consumer retires the closed scope
Then only the closed scope's settled receipts move into retired history while its unsettled pending intent remains active
And the other active scope's settled receipts remain active untouched
And when age-based history pruning runs with a cutoff past the retired entries
Then expired retired history entries are removed in bounded batches while active settled receipts and pending intents remain intact
```

### UC-EEI4: Write isolation from the state database and sidecar-free lock-free reads

```gherkin
Given an isolated instrukt home where another process currently holds the state database writer lock
When a background consumer records, settles, retires, and prunes external-effect intents
Then every operation commits cleanly under the external-effect intent lock without waiting for or acquiring the state database writer lock
And when a quiet reader inspects an absent external-effect intent store
Then it receives empty state without creating the database file, lock file, or SQLite sidecars
And when a reader inspects a populated store
Then it observes committed intents without acquiring the store's writer lock
```

### UC-EEI5: Upgrade boundary inspection and non-boundary callers refuse a newer external-effect intent schema without modifying it

```gherkin
Given an isolated instrukt home containing an external-effect intent store whose schema version is newer than the running build
When an operator runs `instrukt install --check`
Then installation inspection reports the incompatible external-effect intent store schema without modifying the store or creating sidecars
And when a non-boundary caller opens or quietly inspects the store
Then access is refused fail-closed with the upgrade door
```

### UC-EEI6: Crash recovery retries and settles an unsettled intent confirmed absent on its target surface

```gherkin
Given an external-effect intent was recorded as pending before a crash left its outcome unsettled and targeted lookup confirms the effect did not land
When recovery records a transient attempt failure, records a retry attempt, executes the external write, and settles directly on confirmation
Then the attempt count increments before the retry and the intent transitions to settled with direct provenance and its confirmed external receipt
```

### UC-EEI7: Crash recovery cancels an unsettled intent no longer owed so a later valid request can begin fresh

```gherkin
Given an external-effect intent was recorded as pending before targeted lookup confirmed the effect did not land and is no longer owed
When recovery cancels the pending intent with a reason
Then the attempt moves atomically from active state into retired history as cancelled
And a subsequent request for the same effect identity can record a fresh pending intent and settle it
But attempting to cancel an already-settled intent is refused
```

### UC-EEI8: Upgrade boundary inspection and quiet reads refuse an interrupted rollback journal without modifying the store

```gherkin
Given an isolated instrukt home containing an external-effect intent store paired with an interrupted write's rollback journal
When an operator runs `instrukt install --check`
Then installation inspection reports the unrecovered external-effect intent store without modifying the store or journal or creating WAL sidecars
And when a non-boundary caller quietly inspects the store
Then access is refused fail-closed with the recovery door
```

### UC-EEI9: Upgrade boundary inspection and non-boundary callers refuse a symbolic link at the external-effect intent store path

```gherkin
Given an isolated instrukt home where a symbolic link stands at the external-effect intent store path
When an operator runs `instrukt install --check` or a non-boundary caller opens or quietly inspects the store
Then access is refused fail-closed naming the symbolic link door without modifying the target
```

### UC-EEI10: Home backup snapshots the external-effect intent store and live-home restore refuses while its lock is held

```gherkin
Given an isolated backup-configured instrukt home containing a populated external-effect intent store
When an operator runs `instrukt backup run`
Then the external-effect intent store is snapshotted online, verified, and preserved inside the encrypted backup archive
And when an active writer holds the external-effect intent lock during a live-home `instrukt backup restore`
Then restore refuses before modifying the live home, naming the busy lock
And once the lock is released, live-home restore completes and preserves the archived external-effect intent store
```

## Known caveats

- Losing or deleting `state/effect-intents.db` destroys active settled receipts
  and unsettled intent records; the next pass may repeat bounded external
  effects whose receipts were lost.
- This home records intent and settlement receipts; callers remain responsible
  for choosing deterministic effect keys, embedding verifiable reconciliation
  markers in their external writes, and performing the outside-system lookup
  needed to reconcile an unsettled intent.
- Existing `homes.md` known divergences (such as company conversation answer
  bookkeeping) are not migrated onto this home by its initial establishment.

## See Also

- [project/instrukt/design/architecture/homes](../../../design/architecture/homes.md)
- [project/instrukt/design/architecture/overview](../../../design/architecture/overview.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
- [project/instrukt/spec/feature/runner/home-backup](home-backup.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
- [sdlc/policy/state-storage](../../../../domain/sdlc/policy/state-storage.md)
