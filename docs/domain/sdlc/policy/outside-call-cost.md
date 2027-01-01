---
description: What a system may spend on a service it does not run — calls follow changes and requests, a periodic read is a safety net, a declared fallback or an uncharged check on something awaited, every design states its cost when nothing happens, and calls are counted per caller.
---

# Outside Call Cost — Policy

## Rules

- **A call to an outside service follows a change or a request.** A change
  in that service, a change in the system's own record that the service must
  show, or a request a person or an agent made is what causes a call. Time
  passing causes none: when nothing changed and nobody asked, the system
  makes no charged call.
- **A change arrives as an event where the service can send one.** Where the
  service offers a webhook, a stream or a subscription, the system receives
  its changes that way and reads only the subject the event names. The event
  says where to look; the subject's current state is what the system reads,
  so a repeated or reordered delivery changes nothing.
- **A periodic read is a safety net, a declared fallback or an awaited read.**
  As a safety net
  it catches a change whose event was missed: it runs at start and at a
  cadence slow enough that its cost when nothing changed is negligible against
  the service's allowance. As a fallback it replaces events where none can
  arrive, such as a service that sends nothing or an installation no service
  can reach; it is a setting that installation declares, and its design
  states what it costs per subject and per hour. As an awaited read it asks
  about something a next step is waiting for, so that step never depends on
  an event arriving. It covers only what is awaited, its design says when
  each wait ends, an unchanged answer is not charged, and it steps back
  before any other call when the service asks to wait or the allowance runs
  low.
- **Prefer knowing recurring external state from the system's own record,
  weighed against architectural economy.** For repeated or sweeping reflection,
  write where the local record differs from what was last written and read back
  only on an event, safety net, write confirmation, or uncertain-write
  recovery. For rare or one-shot event-driven transitions, bounded live
  reconciliation is permitted when maintaining a persistent local mirror, cache,
  or TTL retention state machine would add disproportionate complexity relative
  to the measured call cost (`sdlc/policy/code-quality`); explicitly state
  cold-start and ambiguous-write behavior.
- **A design that calls an outside service states its cost.** Anything that
  runs without a request (a loop, a schedule, a retry, a sweep) and anything
  that calls a service the project does not run states three numbers: the
  charged calls when nothing changes, the charged calls per change, and how
  both grow with the number of subjects. Each is a property a count can prove
  false, such as "idle: no charged calls".
- **Calls are counted where they leave.** Each outside service has a count of
  calls per caller, split into the calls the service charges and the calls it
  does not, which an operator and a reviewer can read. A caller that nears
  the service's allowance raises attention before the allowance is spent.
- **What a service charges is the service's to say.** A statement that a kind
  of call is free cites the service's own documentation and holds for this
  system once the count confirms it.

## Rationale

A cost paid by the clock grows with the number of subjects times the cadence,
whatever the need, and one allowance is shared by every part that uses the
same credential: when a quiet loop spends it, unrelated work waits. The cost
compounds across every installation of the same software and falls on a
service someone else runs. A design reviewed without its idle cost hides
this until the allowance runs out, and an unmeasured belief about what a
service charges hides it longer.

## Scope

Everyone who designs, builds or reviews code that calls a service the project
does not run: an API client, a poller, a connector, a reflection of the
system's state onto another system, an installer that downloads.

## Enforcement

Plan review and code review read the stated cost of each such design and
compare it with the count for its caller.

## Exceptions

None.

## See Also

- [sdlc/policy/substrate-anchoring](substrate-anchoring.md) — the established client a call goes through.
- [sdlc/policy/state-storage](state-storage.md) — where the record a write is decided from is kept.
