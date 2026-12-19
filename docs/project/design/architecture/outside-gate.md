---
description: The outside gate — internal daemon utility (`instrukt-outside`) through which long-lived retrying loops share in-process cooldowns, judge outages versus defects, and report waits once per episode, and through which every process counts outside-service requests per caller and reads service allowance headers while keeping each service's established client.
---

# Outside Gate — Design

## Required reads

- [project/instrukt/design/architecture/overview](overview.md)

## Purpose

Long-lived daemon loops that talk to external services across repeated passes
or transports (such as company connectors, the keyed conversation consumer, and
background runner pollers) use the outside gate to coordinate availability. The
gate turns what the service said into a judgment — temporarily unavailable or a
defect — holds shared in-process cooldowns across callers of the same scope or
key, decides when the next try may happen, and tells the operator once per
outage episode.

Each caller keeps its established SDK, protocol client or CLI without
wrapping or fighting an SDK to route through the gate
(`sdlc/policy/substrate-anchoring`). A one-shot command normally uses its
client directly. A command that can make repeated attempts during one
invocation, such as `instrukt is-safe`, shares a command-scoped gate across
them (`project/instrukt/spec/domain/screening`). Its waits end with the
process.

The crate also counts. The host meters outside requests where they leave
their client, including one-shot commands whether or not they use waits
(Counting calls, `sdlc/policy/outside-call-cost`).

The term is always "the outside gate". "Gate" alone refers to an entry or
integrity check that refuses with its door (`general/principle/trust-and-guardrails`).

## Inputs/Outputs

### Where it lives

The crate `instrukt-outside`, which depends on nothing of instrukt
(`project/instrukt/design/architecture/overview`, Modules and crates).

### Key and extent

A part names what a call reaches by a key: a service name the operator
recognises (`slack`, an MCP server's declared name), the scope it reaches (such
as a company and a connector), and optionally what within that scope the call
uses (such as a Web API method). A temporary unavailability applies to one of
three extents, as the service's answer says:

- **the scope**: the service cannot be reached or says it is unavailable;
- **the key**: what within the scope the call used, such as a method the
  service limited;
- **the call**: only the request that received it, which the service says it
  could not complete; it says nothing about any other request.

The gate keeps waits for the scope and the key: a call is not tried while its
scope or its own key is inside a wait, and a wait on one key never delays
another key of the same scope. A failure of the call holds back no other call;
the part that made it receives a wait whose moment follows its key's backoff
and paces its own next try by it.

### Independent destinations

For ordered alternatives, the adapter gives each destination its own scope.
A scope-wide outage can then hold only that destination. A shared service
name or network host does not imply a shared wait. The adapter supplies the
service-specific extent and a safe display identity. The gate keeps the same
host-owned wait table across calls, independent of how the caller groups
requests for metering (`project/instrukt/principle/one-home-per-concern`).

### The judgment a part's adapter gives

One try through the part's own client ends in its result or in a failure
classified as:

- **temporarily unavailable**: a reason from a closed vocabulary — unreachable,
  timed out, rate limited, unavailable as the service said, or a refusal the
  part's service rules count as temporary — its extent, and the moment the
  service named for the next try when it named one;
- **a defect**: anything else. A defect is never retried by the gate and
  returns to the part unchanged.

### Settings

A part's settings for its calls, each with the gate's default when it brings
none:

- **backoff**: the first and the longest pause when the service named no
  moment; pauses double from the first to the longest and start again from the
  first after a success;
- **service rules**: what counts as temporarily unavailable for this service
  beyond the protocol's standard, applied before the standard rules. A service
  rule decides whether an answer is temporary, its reason and its extent; a
  moment the answer names still sets the next try.

### Operations

<!-- planned-change:simplify-core-config-and-fs-guards -->
- **Attempt** — one try at most, never a pause. A key or scope inside a wait is
  not tried. Answers the result, the defect, or the wait: its reason and the
  moment of the next possible try. Used by a part that must not block, such as
  a pass of a long-running loop, and by every call whose repetition is not
  safe.
- **Call** — for a call whose repetition is safe, in a part that may wait.
  Takes, beside the settings, the caller's wait — until the service returns, or
  within a stated duration — and a stop request. Tries, and after a temporary
  unavailability pauses until the next moment and tries again. Answers the
  result, the defect, or — when the next moment falls after the caller's wait or
  stop is requested — the wait, at once, without pausing into it.

A try brought to an attempt or a call makes its request through the part's own
client, never through another operation of the gate, so each failure is judged
once and reported once.
<!-- change:simplify-core-config-and-fs-guards -->
- **Attempt** (`attempt`, `attempt_async`) — one try at most, never a pause. A
  key or scope inside a wait is not tried. Answers the result, the defect, or
  the wait: its reason and the moment of the next possible try. Used by a part
  that must not block, such as a pass of a long-running loop, by every call
  whose repetition is not safe, and as the per-destination primitive under an
  ordered call.

A try brought to an attempt makes its request through the part's own client,
never through another operation of the gate, so each failure is judged once and
reported once.
<!-- /planned-change:simplify-core-config-and-fs-guards -->

The wait a part receives renders as the operator sees it: the service, the
reason and the moment of the next try. A part that records a cause records
that rendering.

### An ordered call

For a repeatable operation with alternatives the part supplies ordered keys,
a single try per key and a decision on each completed result. The part
chooses whether a result satisfies the operation and interprets terminal
failures. The gate owns the timing of the entire operation
(`sdlc/principle/architectural-defaults`).

A pass visits each remaining key once in order through the non-pausing
attempt path. A wait leaves the key eligible for another pass. A defect or
a completed result retires that key for this operation. An accepted result
ends the operation immediately. With no remaining keys, control returns to
the part for its exhaustion decision.

Only between passes can the gate pause. It respects call-only waits as well
as active scope and key waits, taking
the earliest eligibility across keys, with supplied order breaking ties.
A key already due starts another pass immediately. Each attempt rechecks
its own scope and key, including waits extended by concurrent calls.
The gate observes stop during pauses and before dispatch.

<!-- planned-change:simplify-core-config-and-fs-guards -->
A zero wait allows one pass and returns the earliest outstanding wait if
work remains. A positive budget uses one monotonic deadline
across passes, pauses and in-flight work, including when a caller shares
the deadline across operations. A next try outside the budget returns the
earliest wait immediately. If time runs out before a ready key completes
or starts, that key is due now. The gate returns an immediately eligible,
call-only timeout for unfinished work unless all remaining keys are held,
in which case it returns the earliest of their waits.
Budget expiry leaves shared cooldowns and failure counts intact. A stopped
operation sends nothing further.
<!-- change:simplify-core-config-and-fs-guards -->
Two budgets govern ordered calls: `SinglePass` allows one pass over ready
keys without pausing and returns the earliest outstanding wait if work
remains, and `UntilReturns` pauses between passes until one destination is
accepted, all retire, or `stop` is requested. A stopped operation sends
nothing further.
<!-- /planned-change:simplify-core-config-and-fs-guards -->

### The HTTP adapter

For a client speaking HTTP, the gate's adapter classifies a response or a
transport failure the part's service rules left unjudged:

| Answer | Judgment | Extent |
| --- | --- | --- |
| `429 Too Many Requests` (RFC 6585) | rate limited | the key |
| `503 Service Unavailable` (RFC 9110) | unavailable | the scope |
| `408 Request Timeout`, `425 Too Early`, `500 Internal Server Error` | unavailable | the call |
| `502`, `504`, any other `5xx` | unavailable | the scope |
| any other `4xx` | defect | — |
| name not resolved, connection not opened | unreachable | the scope |
| timeout or broken connection after sending | timed out / unreachable | the scope |

`Retry-After` (RFC 9110) is read on every answer judged temporarily
unavailable, whether a service rule or the table judged it, in both forms: a
number of seconds, counted
from the moment the answer was received and rounded up to whole seconds, or an
HTTP-date in any of the three formats RFC 9110 requires a recipient to accept.
An unreadable value is treated as absent. A moment too far to represent is
taken as the farthest representable one.

### Counting calls

Every request a part or a one-shot command sends to an outside service is
counted once its answer, or its failure after sending, is in. An outside
service is one the project does not run; its own NATS cluster and the local
runtime are not outside services. The unit is the request on the wire, not
the gate's attempt or call. An attempt that sends several requests, such as
an App credential issuance, counts each of them, and a request sent outside
any attempt counts the same.

The host makes one call meter per process and hands it to its parts, as it
makes the gate; nothing is a global. Each part attaches the meter where every
request of its established client passes (`sdlc/policy/substrate-anchoring`).
That is the client's own per-request hook where the client offers one without
the part giving up the client's defaults, and otherwise the part's single
send function that every request of that client goes through:

- **The clients `http` builds** (`build_client`, `shared_no_redirect_client`):
  counted in the part's function that sends each request.
- **`octocrab`**, built with its default configuration over the shared client
  (`Octocrab::builder()` … `build_with_reqwest`): counted in the part's send
  functions. That builder offers no per-request layer; `with_layer` exists
  only on a builder that drops octocrab's default configuration. The send
  functions call octocrab's raw request methods (`_get`, `_post`, `_patch`,
  `_put`) and read the `http::Response`, GraphQL included, so the answer's
  status and headers (`304`, `x-ratelimit-*`) reach the meter. No part sends
  through octocrab's typed helpers, which do not return them.
- **`slack-morphism`**: counted in the part's `sdk_call`, which every Web API
  method call passes through. One method call is one request.
- **`rmcp`'s streamable HTTP transport**: counted in the part's
  `StreamableHttpClient` implementation, which wraps the reqwest one. OAuth
  calls are counted in the part's HTTP execution function.
- **An AWS SDK client**: counted in an interceptor registered on its
  configuration (the SDK's `Intercept`, read after each attempt).
- **A long-lived connection** (a WebSocket or a protocol stream): the requests
  that open or renew it are counted, not the messages it carries.

A request a client makes inside one send without the part seeing it, such as
a redirect the client follows, counts once with that send.

A count is kept per hour of the host's clock for:

- **what the call spent**: the service and the scope whose allowance it
  spends, as the call's key names them, and the resource the service says the
  call counted against where its answer names one;
- **the caller**: the stable name of the part or command that decided to make
  the call, which the operator recognises. A long-lived part names one caller
  per loop or pass it runs; a one-shot command is named by its command path;
- **charged or not**: the part's service rules name the answers the service
  does not charge, each citing the service's own documentation; every other
  call, a transport failure after sending included, counts as charged. A
  service whose rules name nothing free has every call counted as charged.
  For GitHub, an authorized conditional request answered `304 Not Modified`
  is not charged.

The host keeps the counts in its process and hands them to the runner's
record (`project/instrukt/spec/domain/runner`, Outside call count) at the end
of each pass of a long-lived loop and when a one-shot command ends, in one
short local transaction that spans no network call
(`sdlc/policy/state-storage`).

Where a service states on its answers how much of an allowance remains, the
part's adapter reads it from each answer: for GitHub the `x-ratelimit-limit`,
`x-ratelimit-remaining`, `x-ratelimit-reset` and `x-ratelimit-resource`
headers. An answer saying that a fifth or less of the allowance's limit
remains marks that allowance as nearing its end for the window the answer
names, together with the caller whose call received it. A service that states
no allowance on its answers has none to near; its limits are met by the
gate's waits.

Each operator surface of the count belongs to its owner: the runner shows it
in `instrukt status` and notifies a nearing allowance as an anomaly
(`project/instrukt/spec/feature/runner/anomaly-notification`).

## Invariants

- **The service's word governs.** Where the service names a moment, the next
  try is not before it and is allowed at it. Otherwise the pause follows the
  part's backoff.
- **One report per wait.** While a key or a scope is waited on, the operator is
  told once: when its first unavailability starts the wait, and when a try at
  that level next succeeds, with how long the wait lasted. A failure of the
  call is reported on its key the same way, without holding the key. No record is written
  per try. The report names the service, the key or scope, the reason and the
  moment of the next try, and never a credential, a request body or an answer
  body.
- **A named moment holds on the host's clock; a pause runs on a monotonic
  clock.** A wait's moment is fixed when the wait starts, on the clock of the
  gate's host: the clock at the answer's receipt plus the delay the service
  named, the date it named, or the clock at the failure plus the pause. A wait
  the service named lasts until the host's clock reaches its moment. A backoff
  pause is measured on a monotonic source the host supplies, so a frozen or
  adjusted host clock never holds a pause open.
- **Bookkeeping holds nothing shared.** The gate holds its own state only to
  read or record one key, never across a try or a pause.
- **The host makes the gate.** The host of the parts makes the gate and hands
  it to them, so every client of one service in a process shares its waits.
  Nothing is a global.
- **Counting never holds a call.** A count is taken after the answer is in;
  it delays, retries and refuses nothing, and a count that cannot be handed
  to the runner's record is logged and dropped, never retried by the call.
- **The service's word decides the allowance.** The remaining allowance is
  read from the service's answers and never computed from the count: other
  computers and other clients of the same credential spend it too.

## Primary flows

<!-- planned-change:simplify-core-config-and-fs-guards -->
### A call that may wait

```mermaid
sequenceDiagram
  participant P as Part
  participant G as Outside gate
  participant S as Service (through the part's client)
  P->>G: key, settings, caller's wait, stop, one try
  G->>G: key or scope inside a wait? pause until it (within the caller's wait)
  G->>S: try
  S-->>G: unavailable (reason, extent, named moment?)
  G->>G: first of this wait: report it started
  G->>G: next moment = named moment, else backoff
  alt next moment within the caller's wait
    G->>S: try again at that moment
    S-->>G: result
    G->>G: report the wait ended and how long it lasted
    G-->>P: result
  else beyond the caller's wait, or stop requested
    G-->>P: the wait: reason and next moment
  end
```
<!-- change:simplify-core-config-and-fs-guards -->
### An ordered call that may wait

```mermaid
sequenceDiagram
  participant P as Part
  participant G as Outside gate
  participant S as Service (through the part's client)
  P->>G: ordered keys, settings, budget, stop, try_one, decide
  G->>G: skip keys held by scope, key, or call wait
  G->>S: attempt_async(key)
  S-->>G: unavailable (reason, extent, named moment?)
  G->>G: first of this wait: report it started
  G->>G: next moment = named moment, else backoff
  alt UntilReturns and not stopped
    G->>G: pause until earliest remaining wait
    G->>S: attempt_async(next ready key)
    S-->>G: result
    G->>G: report the wait ended and how long it lasted
    G-->>P: accepted result
  else SinglePass or stop requested
    G-->>P: earliest wait or stopped
  end
```
<!-- /planned-change:simplify-core-config-and-fs-guards -->

### An attempt

A pass asks for one try. A key or scope inside a wait is answered with the wait
without a try. Otherwise the try runs and its outcome is judged and recorded as
in a call, with the same report. The part schedules its next pass for the
moment it received and serves other work meanwhile.

### Where the report goes

The report is written to the log of the command the gate runs in, under the
gate's own event names (`project/instrukt/spec/feature/configuration/logging`).
A command run in the foreground also shows it on its standard error. A status
surface that shows a part's state, such as `instrukt events status`, shows the
wait the part received; it is not a second report.

## Failure modes

- **The service returns during a pause:** the gate notices at the next try, at
  most the longest pause or the named moment later.
- **The process restarts during a wait:** waits live in the process. The first
  try after a restart reaches the service, unless the part kept the moment it
  received in its own durable record and does not try before it.
- **An adapter classifies a defect as temporary:** the gate waits it out, and
  the report shows the reason; the adapter is corrected.
- **A call fails with its effect unknown:** the part receives the wait from the
  attempt and relies on the external service's native idempotency, broker
  delivery, or benign duplicate tolerance rather than introducing a local
  pre-effect intent store (`sdlc/policy/state-storage`).
- **The caller's wait is shorter than the outage:** the caller receives the
  wait within it (`sdlc/principle/architectural-defaults`).
- **The process ends before its counts are handed over:** the counts since
  its last hand-over are lost; the count shows less than was spent, never
  more, and the service's stated allowance still raises attention.
- **A part leaves a call uncounted:** the count cannot name who spent the
  allowance; the part's call site is corrected, as the cost review of
  `sdlc/policy/outside-call-cost` finds when the count and the service's
  stated use disagree.
