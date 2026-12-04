---
description: Cross-version interoperability across a computer fleet sharing one cluster NATS endpoint — peer version, channel, protocol and capability advertisement, tolerant additive wire evolution, live capability-gated retirement, and fail-closed protocol boundaries.
---

# Computer Fleet Compatibility — Spec

## What it is

Computer fleet compatibility keeps computers running different versions and
release channels (`edge` and `stable`) on the same cluster NATS endpoint safely
interoperable as the steady state (`sdlc/policy/backward-compatibility-hygiene`).
Newer computers do not break older peers on shared wire surfaces, shared
compatibility behaviors remain in place until every fleet member advertises
support, and breaking wire boundaries fail closed with clear attribution of
which side is outdated.

This contract is owned by the runner context
(`project/instrukt/spec/domain/runner`) and applies
`sdlc/policy/backward-compatibility-hygiene` to the shared cluster wire
surfaces: the fleet membership record, fleet request/reply queries, and the
cluster event boundary.

## Canonical fields

### Fleet membership advertisement

<!-- planned-change:machine-channel-self-update -->
Each computer of the computer fleet advertises its running version, release
channel, wire protocol version, and supported capability set alongside its
last-seen timestamp on the fleet membership record
(`project/instrukt/spec/domain/runner`). When no explicit machine channel
configuration is present, the advertised channel defaults to `stable`.
<!-- change:machine-channel-self-update -->
Each computer of the computer fleet advertises its running version, its
configured global release channel
(`project/instrukt/spec/feature/configuration/layered-configuration`,
defaulting to `stable` when omitted), wire protocol version, and supported
capability set alongside its last-seen timestamp on the fleet membership record
(`project/instrukt/spec/domain/runner`).
<!-- /planned-change:machine-channel-self-update -->

Membership decoding is tolerant of forward and backward evolution
(`sdlc/policy/backward-compatibility-hygiene`):

- Entries written by older builds that record only a last-seen timestamp remain
  valid fleet members whose version, channel, wire protocol version, and
  capability set are reported as absent rather than failing the read.
- Entries written by newer builds that carry unfamiliar fields or unfamiliar
  capability identifiers remain valid fleet members; unfamiliar fields are
  ignored and unfamiliar capability identifiers are preserved or ignored
  without failing the read.
- An entry whose compatibility fields cannot be decoded degrades per member and
  never fails the read of the remaining fleet membership record.

### Tolerant wire evolution within a compatibility series

Shared cluster wire surfaces evolve additively within a compatibility series
(`sdlc/policy/backward-compatibility-hygiene`):

- **Event envelopes:** additive attribute and unfamiliar reference-kind
  tolerance across compatible codecs is governed by
  `project/instrukt/spec/feature/runner/event-envelope`.
- **Fleet membership and fleet queries:** readers tolerate unfamiliar optional
  fields and absent optional fields on requests, answers, and membership
  entries rather than rejecting them.
- **Optional capabilities:** an unfamiliar optional capability advertised by a
  peer or attached to a non-coordinating interaction is ignored cleanly by an
  unaware peer rather than causing a fatal failure.

### Live capability-gated removal

Capabilities distinguish optional behaviors (safe for unaware peers to ignore)
from required coordination behaviors (unsafe to bypass without mutual
agreement).

Whether it is safe to remove a shared wire compatibility behavior or rely on a
capability across the fleet is decided from live advertised peer capabilities
rather than from version strings alone
(`sdlc/policy/backward-compatibility-hygiene`):

- Removal is permitted only when the fleet membership view is readable, holds
  at least one identified member, and every identified member positively
  advertises the capability whose presence permits retirement.
- An unreachable or refusing cluster store, an empty membership view, an
  unidentified or unreadable member entry, any member with absent capability
  advertisement (including legacy last-seen-only entries), or any member
  omitting the required capability leaves removal unsafe.

### Breaking protocol and required-capability boundary

Cross-peer fleet interactions that require mutual agreement across a breaking
wire change enforce an explicit protocol-version and required-capability
compatibility boundary (`sdlc/principle/design-fundamentals`):

- **Incompatible protocol version:** when local and remote peers sit on
  incompatible wire protocol versions, the interaction refuses cleanly and
  fails closed rather than silently misinterpreting, corrupting, or dropping
  data. The refusal identifies which side is outdated: the local computer when
  the remote peer runs a newer protocol version, or the remote peer when this
  computer runs a newer protocol version.
- **Missing required coordination capability:** when a coordinated cross-peer
  operation requires a capability that the target peer does not advertise
  (including a legacy peer advertising none), the interaction fails closed,
  naming the missing capability and identifying the peer as outdated.
- **Diagnostic preservation:** every compatibility refusal preserves safe,
  non-sensitive diagnostic context (peer identity, protocol versions or missing
  capability, and any safe peer-reported diagnostic summary), carrying no URLs,
  credentials, internal or checkout paths, stack traces, or raw internal error
  text across the cluster NATS endpoint or into caller-facing outcomes
  (`sdlc/policy/security-awareness`). Detailed internal error context remains
  in the responding computer's own logs. A peer failure occurring between
  protocol- and capability-compatible peers preserves its safe diagnostic
  without adding a false outdated-side claim.
- **Runner decision boundary:** the runner decides wire and capability
  compatibility and returns the refusal outcome on the fleet query boundary
  (`project/instrukt/spec/domain/runner`).

## Use cases

### UC-CFC1: Read fleet membership across skewed versions without losing compatibility metadata

```gherkin
Given an operator runs a multi-machine fleet sharing one cluster NATS endpoint with computers on skewed versions and channels
And the fleet membership record holds an older member with only a last-seen timestamp, a current member advertising version, channel, wire protocol version and capabilities, and a newer member carrying unfamiliar fields and an unfamiliar optional capability
When the operator or an agent acting for them reads live fleet membership
Then every identified member is returned without failing the read
And the current member exposes its advertised version, channel, wire protocol version and capabilities alongside its last-seen timestamp
And the older member is returned with absent compatibility metadata
And the newer member's unfamiliar fields and optional capability do not break decoding
```

### UC-CFC2: Complete fleet queries across skewed versions within a compatibility series

```gherkin
Given an operator's fleet runs skewed versions within a compatible wire protocol series on the same cluster NATS endpoint
When a newer computer exchanges a fleet query carrying additive optional fields with an older peer, or receives a response omitting newer optional fields
Then the interaction succeeds using the known fields without crashing, misinterpreting, or rejecting the message
And unfamiliar optional capabilities are ignored cleanly rather than failing the query
```

### UC-CFC3: Gate removal of a shared wire compatibility behavior on live fleet capabilities

```gherkin
Given a developer or an agent acting for them evaluates whether a shared wire compatibility behavior is safe to remove across the fleet
When every identified member in a readable, non-empty fleet membership view positively advertises the capability that permits removal
Then removal is reported as safe
But when any member omits that capability, advertises no capabilities, or the fleet membership view is empty or unreadable
Then removal is reported as unsafe regardless of the version strings peers advertise
```

### UC-CFC4: Refuse cross-peer interactions across an incompatible protocol or missing required capability

```gherkin
Given an operator's computer attempts a cross-peer fleet interaction that requires mutual protocol agreement or a required coordination capability
When the remote peer sits on a newer incompatible protocol version
Then the interaction fails closed, identifies the local computer as outdated, and preserves safe diagnostic context without exposing sensitive internal details
But when the remote peer sits on an older incompatible protocol version or lacks the required coordination capability
Then the interaction fails closed, identifies the remote peer as outdated, and preserves safe diagnostic context without exposing sensitive internal details
And when both peers share a compatible protocol version and required capabilities and the operation fails for another reason
Then the peer's safe failure diagnostic is preserved without claiming either side is outdated
```

### UC-CFC5: Fleet reads on a home an earlier release left behind direct to instrukt install

```gherkin
Given an operator's computer whose machine configuration an earlier release left behind
When the operator checks whether a capability can be removed, as text or as JSON
Then the check refuses naming the configuration file, its version and instrukt install, reports no removal verdict or blocking condition, and leaves the home as found
When the operator lists the fleet members
Then the listing refuses naming the configuration file, its version and instrukt install, without presenting the cluster endpoint as unusable
```

<!-- planned:machine-channel-self-update -->
### UC-CFC6: Advertise this computer's configured release channel on the fleet membership record

```gherkin
Given an operator configures this computer's global release channel to edge, or leaves it omitted so it defaults to stable
When this computer records its fleet membership entry
Then its advertised membership entry carries that configured channel alongside its running version, wire protocol version, and capabilities
```
<!-- /planned:machine-channel-self-update -->

## Known caveats

- An offline computer remains on the fleet membership record
  (`project/instrukt/spec/domain/runner`) and continues to be counted in live
  capability-removal checks.
- Machine channel configuration, release polling, binary upgrades, and
  automated upgrade execution are outside this contract.
- Compatibility with pre-advertisement builds is limited to tolerating
  last-seen-only membership entries and additive wire decoding; this contract
  includes no wire upcasters.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/event-envelope](event-envelope.md)
- [sdlc/policy/backward-compatibility-hygiene](../../../../domain/sdlc/policy/backward-compatibility-hygiene.md)
