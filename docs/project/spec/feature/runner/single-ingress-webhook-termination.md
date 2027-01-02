---
description: "One loopback receiver stores external deliveries unread in a bounded cluster queue, and one computer verifies them, publishes their events and reacts to them."
---
# Single-Ingress Webhook Termination — Spec

## What it is

One configured computer receives external requests for the cluster. It stores
each webhook delivery unread. The reacting computer verifies the delivery
against the home its address names and publishes the event, which every
consumer reads from the same stream.
Conversation requests have a separate destination and acceptance boundary
(`project/instrukt/spec/domain/runner`).

## Canonical fields

### Receiver and public edge

The global-only `ingress.computer` names the existing stable instrukt machine ID.
Only that computer serves source endpoints, the MCP sign-in return and
configured conversation routes.
The receiver checks placement before serving and exits when no longer ingress.
The designation itself supplies receiver demand: the ingress computer runs the
receiver whenever `runner.runtime` is configured there or it acts as a
receive-only ingress. It needs no declared source for that, because it cannot
know which homes declare one. Installation/withdrawal
mechanisms belong to S7.

The standalone receiver serves HTTP on `127.0.0.1` at global-only `ingress.port`.
A local operator-controlled edge terminates TLS, filters abuse, forwards only
the inbound prefix with any `Authorization` header and body intact, excludes
authorization headers and payloads from access logs (`sdlc/policy/security-awareness`),
and never relies on plaintext HTTP-to-HTTPS redirects for bearer-authenticated
webhooks. The edge limits how fast one sender may send; the receiver adds no
rate limit of its own. A delivery from the local computer is verified like any
other. The sign-in return under the same prefix
is unsigned and knows no company: it takes a `GET`, or a form `POST` whose
origin is that of `ingress.url`, checks only the request's method, origin,
form, size and path, and hands a code or an error, with an ID token when the
return carries one, on through the cluster NATS endpoint as a bounded,
short-lived entry that is no event
(`project/instrukt/spec/feature/runner/mcp-access`). Alongside it,
`/hooks/inbound/helpdesk/verify/<token>` serves unsigned public visitor email
verification clicks (rejecting `HEAD` and other methods with 405; `GET` renders
a non-mutating HTML confirmation form so automated mail-security link scanners
cannot complete verification; deliberate same-origin `POST` consumes the
single-use expiring token against `state/helpdesk.db` and notifies the
originating channel) without logging tokens or emails
(`project/instrukt/spec/feature/company/visitor-assistance`). A company home
with an admitted `admit: public_visitors` connector also supplies receiver
demand on the ingress computer. The edge filters abuse of this path, its rate
and size, as for sources. No session-control, work-command or general public
API surface is exposed.

The edge forwards a conversation POST only on its configured path, with
the provider authorization header and body intact. Limit request size,
rate and duration there and at the receiver. Keep authorization and message
content out of access logs (`sdlc/policy/security-awareness`). An unavailable
verification or handoff returns a temporary failure. An authenticated
activity that addresses nobody needs no handoff.

For an isolated company guest (`project/instrukt/design/architecture/company-hosting`),
the public edge role may be fulfilled by an outbound-only managed Cloudflare
Tunnel (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`) instead
of a local host reverse proxy. In that topology, Cloudflare's edge terminates
TLS and supplies zone-level abuse and rate protection, the tunnel's allowlisted
ingress rules forward only `/hooks/inbound/*` (and any explicitly declared
public connector prefixes) with authorization headers and bodies intact while
closing all other paths as not found, the loopback receiver continues enforcing
request size, concurrency, and duration limits inside the guest, and neither
tunnel logs nor edge logging record authorization headers or message payloads.

The admitted service manager holds the listening socket across receiver restarts
and passes it to each process. Connections queue during restart within provider
timeouts. The receiver outlives stopped/restarting `run` or scheduled tick;
it is not hosted in a new consumer daemon and has no daemon fallback. A validated
machine configuration change requiring restart is applied through receiver
lifecycle; invalid configuration leaves its last valid running configuration.

### Bodies, connections and several requests at once

The receiver counts a body as it arrives, whatever its headers say, and
refuses one over its route's limit. A signature is checked over exactly the
bytes received. A request whose body is refused unread, too large, malformed
or incomplete is answered where an answer can still be given, and that answer
ends its connection: what the sender still sends is read for a limited time
and discarded. A connection takes a further request only after one that
declared its body's length and had it read to the end.

Waiting is limited. An open connection has to send the head of its next request
within a time longer than the usual edges keep an unused connection, so an
edge never sends a delivery on one the receiver is closing. A body has to
arrive within its own time; a delivery or sign-in form that takes longer is
answered `408`. Conversation and feedback routes keep their whole-request
budget and answer `503` when it runs out. The
[receiver's connections](../../../../../crates/instrukt-runner/src/webhooks/_http.rs)
declare these times with their reasons.

Requests are handled at the same time within a fixed bound, so a slow sender
does not hold up the others. Conversation and feedback requests each have a
bound of their own and are refused beyond it; every other request waits for a
free place. The readiness probe takes no place. What may happen only once is
guaranteed where it is kept, not by the order of handling: the claim of a
delivery below, the first return for a sign-in state
(`project/instrukt/spec/feature/runner/mcp-access`) and the use of a
verification link.

The queue fixes the order of deliveries. An event's time is the time the queue
stored its delivery, because that time decides which pending state is the newest
(`project/instrukt/spec/feature/runner/procedure-event-delivery`).

A receiver that is told to stop or is no longer the ingress takes no further
request, lets the ones it has taken finish within a limited time and leaves
new connections to the listening socket.

### Product feedback route

The exact path `/hooks/inbound/feedback` belongs to the loopback receiver
alongside the sign-in return. Its own admission supplies receiver demand
even without a webhook source or public sign-in address
(`project/instrukt/spec/feature/runner/module-installation`). The edge
preserves the POST body and authorization header, limits rate, size and
duration and excludes both credentials and content from access logs
(`sdlc/policy/security-awareness`).

This route accepts observations under
`project/instrukt/spec/feature/runner/product-feedback`. Its cluster
destination is independent of signed source claims and external-fact
subscription matching. The reacting computer consumes through an outbound
connection alone. Before a placement change, stop submissions and finish
the active curation pass so the next reader takes over the same consumer
position (`project/instrukt/spec/domain/runner`).

### Storing a delivery

The receiver takes a `POST` whose address has the form
`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`
declares and whose body it has received whole within the limits. It appends one
entry to the webhook intake queue
(`project/instrukt/spec/feature/runner/event-transport`): the address's kind,
slug and domain, the request's headers and the exact body bytes. It reads no
project, company home, declaration or webhook secret, and it interprets neither
headers nor body. The entry is no event, and no event consumer can read it.

| Condition | Answer |
| --- | --- |
| The address has no known form | 404, nothing stored |
| A method other than `POST` on a delivery address | 405, nothing stored |
| The delivery is larger than one queue entry may be | 413, nothing stored |
| The body is malformed in transfer or ended early | 400, nothing stored |
| The body did not arrive in time | 408, nothing stored; the sender may retry |
| The queue is full, unreachable or did not confirm | Transient 502, no local buffer; the sender may retry |
| The queue confirmed the entry | 202 |

The answer depends on nothing but the form, the transfer and the storage. It is
the same whether or not the address names an existing home or source, and it
says nothing about the signature. A confirmed entry is a stored delivery, not an
accepted one.

Headers and body stay out of every log, status and diagnostic, whoever sent
them. They can carry a static credential.

### Verification and publication

The reacting computer alone takes entries from the queue, in order, through one
durable reader, which belongs to the queue and not to a computer: another
reacting computer goes on where the one before it stopped. `instrukt run` reads as they arrive; `instrukt tick` takes a
bounded pass before the change notices are read. For each entry it reads the
declaring home's current declaration, verifies the delivery and publishes its
event, or refuses it
(`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`). An
entry leaves the queue once its event is appended, recognized as a duplicate, or
refused. An interruption before that leaves the entry for the next pass, and the
claim below keeps it from becoming two events. An entry that has to wait for a
repair holds up none for another home and never moves to a dead-letter stream,
which keeps its headers and body where they were sent.

Every verified, well-formed delivery is published to the cluster endpoint's
event stream regardless of matching subscribers or local reaction readiness. Its
source is the ingress computer; origin is the declaring project or company;
subject is its typed inbound source including domain. It references no session,
regardless of request identity headers. Relayed names require no per-name
registration.

One publication claims and appends a new delivery: the claim is the message's
identity, so the stream stores it once and drops a repeat. The claim key
includes domain, verification scheme, declaring home, provider delivery ID
(GitHub's `X-GitHub-Delivery`, when present) or SHA-256 digest of the verified
raw body, then emitted-event index. A claim lasts the cluster stream's
seven-day duplicate window. A failed append stores nothing, so no false
completed claim swallows a retry. Two source domains, homes or verification
schemes never share a claim. All admitted sources emit one event per verified
delivery in this scope.

Publishing invokes neither procedure matching nor provider reactions inline. All
reactions use independent stream consumers. Protocol interpretation follows
the retained `inbound_verify` extension, not the event type prefix: a native
`github.push` stays native. GitHub normalization is shared wherever that
provider document is translated, retaining original timestamp and payload; this
does not install a second generic handler registry or postponed conversation
adapters.

### Activation reach

An external fact is an event published from a verified webhook delivery;
its subject is an inbound source (`inbound_source:…`). Each computer may read
the cluster stream. Exactly one computer, the reacting computer, activates
procedures for external facts. The global-only `ingress.reactions` names it by
its stable instrukt machine ID; left out, the ingress computer reacts. All
participating computers agree on it, as on `ingress.computer`. The reacting
computer's procedure-activation consumer selects external facts by their
inbound-source subject, and their source stays the ingress computer. Every
other computer's consumer, the ingress's included when it is not the reacting
computer, activates nothing for them. An event a computer emits itself
activates only on that computer, whatever `ingress.reactions` names.

When the ingress and the reacting computer differ, they need different things:

| Computer | Needs | Does not need |
| --- | --- | --- |
| Ingress | The receiver, and the cluster endpoint to store deliveries | A project checkout, a company home, a webhook declaration or secret, a runtime (`project/instrukt/spec/feature/runtime/adapter`), or any procedure run for an external fact |
| Reacting computer | The homes the deliveries are addressed to: the registered project checkout or company home, with its `webhooks:` declaration, the signing values in that home's owner-only secrets file, its published procedures and configured `runner.runtime` | A receiver |

Changing `ingress.reactions` or `ingress.computer` is a change the operator
coordinates while nothing is in flight. It is supported only when the webhook
intake queue is empty, no participating computer's procedure consumer, the
computer that reacted so far and the one that will react included, has entries
from before the change still to read or settle, and the computer that reacted so
far has settled what it accepted. Stopping intake keeps new entries from arriving; it does not satisfy
the condition by itself. The setting is then changed on every participating
computer and intake resumes. An
activation a computer has accepted stays with that computer and runs there. A
fact read after the change is handled under the new setting.

A home missing on the reacting computer fails visibly at the accepted
activation's execution boundary. Another home or computer never substitutes
for it, and no fact is routed per project or per home. Other explicitly
admitted consumers retain their own source-selection contracts.

## Use cases

### UC-SIT-1: Make external facts available throughout a private cluster

```gherkin
Given a developer has private computers consuming one cluster stream
When a provider delivers a valid signed project webhook to ingress
Then each running computer can read the resulting fact without exposing an inbound listener
```

### UC-SIT-2: Accept a verified fact even with no local reaction

```gherkin
Given a developer has no matching procedure for a declared source
When a valid signed delivery arrives
Then its event is still published to the cluster endpoint
```

### UC-SIT-3: Keep unauthenticated external input out of the event stream

```gherkin
Given a developer exposes only the loopback receiver through an edge
When an invalidly signed request arrives
Then no event is published and no reaction is dispatched
```

### UC-SIT-4: Keep external listeners off other computers

```gherkin
Given a developer selects one stable ingress machine ID
When the receiver is started on another computer or its computer loses ingress placement
Then it serves no external endpoint
```

### UC-SIT-5: Serve all declared projects and protocols through one ingress

```gherkin
Given a developer declares native and GitHub sources for multiple projects
When each sends valid signed input to its derived path
Then each delivery through the one ingress is verified against its own project and published
```

### UC-SIT-6: Consume a relayed fact as an ordinary platform event

```gherkin
Given a developer receives a verified external fact
When their consumer reads it
Then it carries ingress source, declaring-project origin, typed source subject, occurrence ID, time and original data
```

### UC-SIT-7: Subscribe to an external vocabulary without registering every name

```gherkin
Given a developer publishes an enabled matching procedure for a project
When a new well-formed external type reaches that project
Then its event name can select the procedure without adding a catalog declaration
```

### UC-SIT-8: Avoid false session attribution from external headers

```gherkin
Given a developer receives a webhook carrying session or identity headers
When its event is published
Then no session reference is inferred from those headers
```

### UC-SIT-10: Retain native provenance for provider-looking names

```gherkin
Given a developer sends a signed native event named github.push
When it reaches stream consumers
Then its domain-qualified subject and verification metadata still identify the native source and it receives no GitHub provider treatment
```

### UC-SIT-11: Distinguish the same facts received through different protocols

```gherkin
Given a developer receives the same type, project and payload before and after changing a domain source from native to GitHub verification
When their consumer inspects the events
Then verification metadata keeps them distinguishable and their claims do not collide
```

### UC-SIT-12: React to external facts on a computer other than the ingress

```gherkin
Given a developer's server is the ingress and names their other computer as the reacting computer
And the server holds no project, no company home and no webhook secret
And the other computer holds the project with its declared source and secret, its published procedure and a chosen runtime
When a valid signed delivery for that project matches the procedure
Then the procedure runs on the other computer in that project's checkout
```

### UC-SIT-13: Keep deliveries while the reacting computer is away

```gherkin
Given a developer's reacting computer is switched off
When a valid signed delivery arrives at the ingress and that computer later returns within the retention bound
Then the delivery's event is published without the sender sending it again
```

### UC-SIT-14: Learn nothing about homes from the ingress

```gherkin
Given a stranger sends unsigned requests to addresses of the right form
When some name a declared source and others name no existing project or company
Then every answer is the same
And none of the requests publishes an event
```

## Known caveats

- UC-SIT-9's WhatsApp delivery is outside this port; its ID is not reused.
- Ingress is a single intake point. Cluster availability and the intake queue's bounds limit recovery. An entry that reaches the queue's age bound is removed without becoming an event.
<!-- planned-change:github-messages-acted-on-at-once -->
- A flood from many senders at once can pass the edge's limit per sender and fill the queue. Real deliveries then receive a transient failure until the reacting computer has made room. GitHub's changes are still found by the awaited reads and the sweep (`project/instrukt/spec/feature/runner/event-activation`); other senders depend on their own retries.
<!-- change:github-messages-acted-on-at-once -->
- A flood from many senders at once can pass the edge's limit per sender and fill the queue. Real deliveries then receive a transient failure until the reacting computer has made room. GitHub's failed deliveries are recovered from GitHub's delivery list on connected projects (and caught by awaited reads on unconnected projects and the sweep on all projects, `project/instrukt/spec/feature/runner/event-activation`); other senders depend on their own retries.
<!-- /planned-change:github-messages-acted-on-at-once -->
- A static bearer credential rests in the cluster server's storage until its delivery settles. Every computer with access to the cluster endpoint could read it there.
- Socket queuing survives receiver restart only within the provider timeout and an admitted service manager's support; it supplies no outage store-and-forward.
- GitHub's delivery ID and event-type headers are not signed body fields. Source-scoped claim deduplication is bounded replay suppression, not independent authentication of those headers.
- A scheduled-only reacting computer activates on its next tick within retention even while the receiver continues accepting.
- Changing `ingress.reactions` or `ingress.computer` other than as a coordinated change while nothing is in flight is not supported, including a change made while any participating procedure consumer still has entries from before it to read or settle: a fact may then find no reacting computer or two. No work moves between computers.
- Activation keys are kept per computer. instrukt does not detect two computers that disagree on `ingress.computer` or `ingress.reactions`: then no computer reacts to external facts, the wrong one does, or two do, and nothing reports it. Agreement is established when the computers are configured (`project/instrukt/spec/feature/configuration/configuration-skill`); `instrukt events status` on each computer shows its machine ID and both settings as it reads them, for a person or an agent to compare.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
- [project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework](inbound-webhook-endpoint-framework.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [project/instrukt/adr/0014-verify-webhooks-where-their-home-is](../../../adr/0014-verify-webhooks-where-their-home-is.md)
