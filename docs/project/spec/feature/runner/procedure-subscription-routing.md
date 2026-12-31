---
description: Published subscriptions deterministically accept one activation per event, procedure and exact home on the activating computer — the emitting computer, or the reacting computer for external facts.
---
# Procedure Subscription Routing — Spec

## What it is

One independent procedure-activation consumer per computer reads only the
domain event streams (`INSTRUKT_LOCAL` and `INSTRUKT_EVENTS`) for known-origin
events that computer emitted that are not external facts and, on the reacting
computer alone, external facts
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). It
never attaches to the local conversation stream (`INSTRUKT_CONVERSATIONS`), so
company conversation messages structurally never reach routing or activate any
subscribed procedure, including wildcard `*` subscriptions
(`project/instrukt/spec/feature/runner/event-transport`,
`project/instrukt/spec/feature/company/conversations`). It matches the current
published subscription set and durably accepts each matched responsibility in
the local SQLite store. Routing chooses no session and performs no runtime
start, wake or domain effect.

## Canonical fields

### Declaration and ownership

Docs validates and resolves these procedure-only fields, and publication carries
them into its existing generated index. Reading an inline supporting procedure
changes no session. Event enablement gates activation, not document publication.

| Field | Meaning and validation |
| --- | --- |
| `subscriptions` | Nonempty list of shared validated type patterns; mutually exclusive with `activation_trigger`; omitted `role` resolves to `event-handler`. |
| `subscription_home` | Required with subscriptions; exactly `project`, `platform`, `company` or `person`. |
| `subscription_identity` | `home` (default) or `subject`; selects one agent per home or per subject in that home. |
| `subscription_attendance` | `attended` (default) or `unattended`; runtime audience statement, not event reach or trust. |
| `interruptible` | Boolean, default true (ASAP); false requests only-at-entry. Missing steering is no finding. |

Home/identity/attendance/delivery fields without subscriptions are findings.
Unknown values, malformed patterns and incompatible publication reach are
findings and cannot publish an active subscription. Pattern validation and
routing share the consumer matcher; no second glob implementation is admitted.
An explicit role is retained; absence resolves to `event-handler` with the class
and grants in `project/instrukt/spec/feature/configuration/roles-and-capabilities`.
The resolved role is independent of workflow membership and todo enablement.
Handling instructions come from the procedure's authored Required reads, resolved
through ordinary closure. Metadata injects no documentation dependencies.

General and domain positions answer every origin of their declared kind.
Project-position procedures must declare project home and answer only that
project's origin. This is instrukt's existing project-local reach. A domain's owner project
never silently restricts or broadens domain publication reach. A general or
domain procedure declaring company home answers the origin of every company
home (`project/instrukt/spec/feature/configuration/company-homes`). Person
vocabulary is retained at general/domain positions; resolving a person home
remains an unsupported execution capability with a visible activation failure.

### Published set and matching

Publication is registration: no separate handler registration is needed. Pending
new snippets are indexed as pending and excluded from the active set; a current
snippet with pending changes uses its current declaration. Subscribed procedures
are listed as configured responsibilities with the patterns they answer, not
as self-service triggered procedures. Publication does not activate them while
events are off.

<!-- planned-change:cluster-operator-alert-routing -->
The consumer excludes both disk pressure transitions before consulting
published subscriptions. Neither an exact pattern nor a wildcard activates
a procedure for them. The retained operator alert consumer handles the
stall under `project/instrukt/spec/feature/runner/anomaly-notification`.
<!-- change:cluster-operator-alert-routing -->
The consumer excludes both disk pressure transitions and
`runner.operator_anomaly_reported` before consulting published subscriptions.
Neither an exact pattern nor a wildcard activates a procedure for them. The
retained operator alert consumer handles disk pressure stalls and reported
runner anomalies under `project/instrukt/spec/feature/runner/anomaly-notification`.
<!-- /planned-change:cluster-operator-alert-routing -->

When a scheduled-procedure due `state` event emitted by task timing
(`project/instrukt/spec/feature/runner/task-timing`, Scheduled procedures)
reaches the consumer, subscribed procedures — including wildcard `*` patterns —
are excluded from matching it. Instead, the consumer resolves the delivered
published procedure named by the event (within domain reach or that company's
own `project/company-<name>/` position) for the event's company origin
`company:<name>`, recording one durable activation keyed by
`(event ID, canonical procedure ID, company:<name>)` with `state` delivery
semantics so `project/instrukt/spec/feature/runner/procedure-event-delivery`
owns supersession of any older unselected activation for that procedure and
home (`project/instrukt/principle/one-home-per-concern`). If the referenced
procedure is absent from the published index or pending-only, activation
records a visible failure without substituting another procedure or home.

<!-- planned-change:cluster-operator-alert-routing -->
When any other admitted domain event (excluding `unknown` origin, disk
headroom transitions, `runner.company_procedure_due`, and structurally
excluding `INSTRUKT_CONVERSATIONS`) carries a `company:<name>` origin, the
<!-- change:cluster-operator-alert-routing -->
When any other admitted domain event (excluding `unknown` origin, disk
headroom transitions, `runner.operator_anomaly_reported`,
`runner.company_procedure_due`, and structurally excluding
`INSTRUKT_CONVERSATIONS`) carries a `company:<name>` origin, the
<!-- /planned-change:cluster-operator-alert-routing -->
consumer also matches every enabled (`enabled: true` or omitted) entry
declaring `subscriptions` in that company's admitted committed default-branch
`company.yaml` `procedures` map
(`project/instrukt/spec/feature/configuration/company-homes`), in deterministic
entry-key order, alongside any matching frontmatter-subscribed procedures.
Entries with `enabled: false` are skipped. Patterns on a `company.yaml` entry
match strictly against that company's own `company:<name>` origin — never
fanning out to other companies, projects, or platform events, even when a
pattern is `*`. Each matching entry resolves its referenced delivered published
procedure within company reach (any published domain excluding `system`, or
`project/company-<name>/procedure/...`) and records one durable activation
keyed by `(event ID, canonical procedure ID, company:<name>)` with
`subscription_home: company`, `subscription_identity: home`,
`subscription_attendance: unattended`, `interruptible: false`, effective role
(`entry.role`, else the procedure's declared `role`, else `event-handler`), and
the event's delivery kind (`occurrence` or `state`, applying existing state
supersession for `state` events). If the referenced procedure is absent from
the published index, pending-only, or outside company reach, activation records
a visible failure for `(event ID, procedure, company:<name>)` without
substituting another procedure or home and without suppressing other matching
procedures. Overlapping patterns or multiple entries matching the same
`(event ID, canonical procedure ID, company:<name>)` reuse the single keyed
activation record.

For each event admitted to matching, the consumer checks publication-index
identity and reloads on change. Additions, edits and removals take effect
at the next eligible event without a restart. An unreadable or invalid
index clears the cached set and surfaces a read failure. The consumer
drops stale subscriptions. An unchanged unreadable generation
need not emit repeated error reports; a repaired generation is read afresh.
Clearing the set is not proof that a formerly matching responsibility executed.
The contract supplies no historical replay of events matched against an empty set.

Interest is every type and known origin: an event that is not an external fact when this computer emitted it, and an external fact when this computer is the reacting computer, whichever computer emitted it. `unknown`
activates nothing. `none` matches platform home only. A named origin matches its
exact kind and identity within publication reach; a project is never converted
to its owner and a company event never fans out to projects. Matching reads no
data. No match is a normal outcome with no activation.

External facts have ingress source and activate only on the reacting computer:
the computer `ingress.reactions` names, or the ingress when it names none. That
computer is their activating computer; for every other event the activating
computer is the emitting one. The reacting computer changes only as the owning
reach contract coordinates it. A project or company home missing on the
activating computer, or a person home, fails visibly at the accepted
activation's execution boundary; it is never rerouted to another home or
computer. Patterns
are membership only: overlapping patterns select one procedure once, while two
procedures remain two responsibilities. Pattern edits never create a new standing
identity.

### Durable acceptance and partial retry

An activation key derives from `(event ID, canonical procedure ID, exact home)`.
The exact home includes kind and slug, or platform; same-slug homes of different
kinds are distinct. The record retains the immutable event, procedure, selected
home and accepted identity, attendance and delivery intent. One event has
one subject, so subject need not be added to the activation key; subject-bound
resolution still receives the original subject.

All matched activations are submitted even if another submission fails. Repeated
submission of an existing key finds its durable accepted record. A failed
submission fails that consumer's event handling; bounded retry resubmits only
missing acceptance, and persistent failure follows normal consumer dead-lettering.
Durable keyed acceptance is established before the consumer's acknowledgement
on the stream; a repeated message finds its keyed records already accepted. No runtime call is held
inside that write section. Successful acceptance does not claim a started agent,
delivered event or completed domain mutation.

### Runtime delivery boundary

Acceptance precedes runtime input. Assignment-first briefing, untrusted data,
bounded batch selection and fixed session settings are owned by
`project/instrukt/spec/feature/runner/procedure-event-delivery`. Routing carries
the resolved intent unchanged; the adapter realizes ASAP with steering, queued
input or idle entry according to capability. Only-at-entry work waits for idle
entry. Missing steering creates no validation finding. The acceptance record
retains its declaration; the continuing session uses its initialized settings.
Runtime execution and continuation remain separate from subscription routing.

## Use cases

### UC-PSR1: Make a responsibility active by publishing its subscription

```gherkin
Given a developer publishes a delivered subscribed procedure and enables events
When a matching local event arrives
Then its keyed activation is accepted without separate handler registration
```

### UC-PSR2: Select the declared event vocabulary

```gherkin
Given a developer has procedures with exact, whole-segment and all-type patterns
When an event reaches routing
Then only procedures selected by the shared matcher receive activations
And a type matching none produces no activation and no routing failure
```

### UC-PSR3: Keep unrelated home kinds separate

```gherkin
Given a developer has project and platform responsibilities
When events have project, none or unknown origins
Then project matches only project and platform matches only none
And unknown activates nothing
```

### UC-PSR4: Answer a computer's own facts only where they were emitted

```gherkin
Given a developer holds the same published subscriptions on two computers
When one computer emits an event of its own, not an external fact, that both read
Then only the emitting computer accepts its procedure activations
```

### UC-PSR5: Keep every matched responsibility distinct

```gherkin
Given a developer publishes two procedures and one has overlapping matching patterns
When one local event matches both
Then one activation is accepted for each procedure and overlapping patterns do not duplicate either
```

### UC-PSR7: Avoid a second activation during retry

```gherkin
Given a developer's event handling is interrupted after some matched activations are durably accepted
When routing retries the event
Then existing event-procedure-home keys are reused and only missing activations are accepted
And persistent submission failure is retried then parked visibly
```

### UC-PSR11: Confine a scoped responsibility to its published reach

```gherkin
Given a developer has a project-position responsibility for project demo and a domain responsibility for project origins
When another project emits a matching event
Then only the domain responsibility can match it and the local one stays confined to demo
```

### UC-PSR12: Preserve the exact origin instead of inferring ownership

```gherkin
Given a developer receives a project event with company or person ownership and another origin with the same slug
When subscriptions are matched
Then ownership never converts the project into another kind and home keys keep the kinds distinct
```

### UC-PSR13: See an unavailable execution home as a failure

```gherkin
Given a developer has an accepted activation for a project checkout or company home missing on the activating computer, or an unsupported person home
When the execution boundary resolves that home
Then it records a visible failure and never substitutes another home or computer
```

### UC-PSR14: Carry subject-bound responsibility without changing the fact

```gherkin
Given a developer publishes subscription_identity subject
When an event matches that procedure
Then acceptance retains the subject and declared identity unchanged for runtime resolution
And the activation key remains event, procedure and exact home
```

### UC-PSR15: Make subscription edits effective on the next event

```gherkin
Given a developer edits or removes a delivered subscription and publishes the changed index
When the next local event arrives
Then routing uses the new publication without restart and a removed procedure receives no new activation
```

### UC-PSR16: Avoid using stale subscriptions after an index failure

```gherkin
Given a developer's active publication index becomes unreadable or invalid
When the next local event arrives
Then the cached subscriptions are cleared and a visible read failure is reported
And a repaired index generation is read before a later match
```

### UC-PSR17: Keep late attention separate from a business effect

```gherkin
Given a developer receives a distinct late or superseded domain event
When its subscription matches
Then its activation is accepted as attention due
And routing does not assert that a domain mutation is necessary or complete
```

### UC-PSR18: Carry the procedure audience declaration

```gherkin
Given a developer declares attended or unattended subscription attendance
When an event activates that procedure
Then durable acceptance carries the resolved declaration unchanged
And attendance changes neither selection reach nor event trust
```

### UC-PSR19: Carry delivery policy without reinterpreting it in routing

```gherkin
Given a developer publishes an interruptibility setting for bounded batch delivery
When an activation is accepted
Then its record carries the resolved settings and effective procedure-read references
And runtime delivery remains a separate boundary using the continuing session's fixed settings
```

### UC-PSR20: Keep a project-local subscription responsive within its project

```gherkin
Given a developer publishes a subscribed procedure in project demo
When that computer emits a matching event with demo project origin
Then the project-local procedure receives one accepted activation
And events for another project or none origin cannot activate it
```

### UC-PSR21: Route company-origin events to enabled company-configured subscriptions without cross-company fan-out

```gherkin
Given two company homes on a computer where company alpha configures enabled, paused, and overridden event-subscribed procedures in committed company settings and company beta configures none
When a matching event with alpha company origin arrives on the activating computer
Then only alpha's enabled matching procedures receive one accepted activation each for company alpha, paused entries receive none, and overlapping patterns do not duplicate an activation
And an event with beta company origin, project origin, or none origin activates none of alpha's company-configured subscriptions even when alpha declares a wildcard pattern
When an alpha company-configured subscription references a procedure that is absent from the published index or pending-only
Then routing records a visible failed activation for that procedure and company alpha without substituting another procedure or home and without suppressing other matching procedures
```

## Known caveats

- Runtime acceptance is not entry consumption or domain completion. Delivery uses the adapter's supported input boundary under procedure-event-delivery, including queue-only T3; standing T3 threads stay reachable after human settling.
- A person home is representable but not executable; its resolution fails visibly.
- Scheduled-only readers react at their next wake within stream retention. No other computer substitutes after missed retention.
- Replay protection is bounded by consumer marks and retained activation/delivery records, not exactly-once business effects.
- Source headings PSR1–PSR5, PSR7 and PSR11–PSR19 survive; absent PSR6 and PSR8–PSR10 are not recreated.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/event-consumers](event-consumers.md)
- [project/instrukt/spec/feature/docs/snippet-validation](../docs/snippet-validation.md)
- [project/instrukt/spec/feature/publication/project-publication](../publication/project-publication.md)
