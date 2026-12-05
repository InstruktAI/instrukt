---
description: "Independent retained reactions with attribute-only selection, duplicate dropping, ordered retries and dead letters, their delivery bookkeeping held by NATS."
---
# Event Consumers — Spec

## What it is

Each logical reaction on each computer has its own stream progress. Failure or
lag in one consumer neither hides an event from another nor blocks its handler.
The shared consumer runtime owns selection and reactions; the stream owns
delivery bookkeeping: keeping a message until acknowledged, offering it again,
dropping a repeat, counting attempts and each reader's position.

## Canonical fields

### Interest and one matcher

Interest consists only of type patterns, an own-emitting-computer filter, and
optional subject/origin kinds. The procedure-activation consumer applies the
own-emitting-computer filter only to events that are not external facts; an
external fact it selects by its inbound-source subject on the reacting computer
alone (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). Selection never inspects data. Each declaration
uses the same validated matcher: an exact type; a whole-segment prefix followed
by `.*`, selecting at least one further segment; or `*`. Thus `erp.invoice.*`
selects `erp.invoice.paid` and `erp.invoice.overdue.reminded`, but neither
`erp.invoice` nor `erp.invoices.paid`. Embedded/partial wildcards, empty segments
and other forms are refused at declaration with the invalid pattern named.

### Retained progress and completion

A consumer is a logical reaction with a stable unique name on this computer. It
has one durable reader, `<name>-<computer>`, on each event stream it reads; two
consumers are separate readers, never competing for one. The
procedure-activation matcher is one consumer, not one reader per procedure.

<!-- planned-change:route-company-inbound-via-nats -->
New readers start at the present, prepared before relevant producers. A reader
holds one message in flight: a pending or retried message is offered again
before anything newer, also after a crash, and later messages wait. Each handler
is serialized across its streams; consumers run independently. A bounded tick
gives each reader an opportunity and retains unresolved work across
invocations.
<!-- change:route-company-inbound-via-nats -->
New readers start at the present, prepared before relevant producers. Two
delivery concurrency modes are supported on the shared consumer runtime:

- **Serialized single-in-flight mode (default for event-procedure reactions):**
  a reader holds one message in flight; a pending or retried message is offered
  again before anything newer, also after a crash, and later messages wait. Each
  handler is serialized across its streams; consumers run independently.
- **Keyed-concurrency mode (for interactive keyed workloads such as company
  conversations):** a reader may hold multiple messages in flight across
  distinct keys concurrently so a slow, waiting, or failing key never blocks
  unrelated keys, while serializing active execution per key (at most one
  active in-flight message per key at a time, in stream arrival order among
  ready messages). When a message fails and enters delayed retry backoff, it
  releases the key's active slot so newer ready messages for that same key may
  proceed ahead of the deferred retry. Each message is delivered individually
  for single-turn framing rather than batched across messages, acknowledged only
  once its handler settles it, and retried or dead-lettered independently of
  other keys. Company conversation traffic stays isolated from the
  procedure-activation consumer so wildcard (`*`) or general event procedure
  subscriptions never activate on conversation messages
  (`project/instrukt/spec/feature/company/conversations`,
  `project/instrukt/spec/feature/runner/procedure-subscription-routing`).

A bounded tick gives each reader an opportunity and retains unresolved work
across invocations.
<!-- /planned-change:route-company-inbound-via-nats -->

A repeat of an occurrence ID is dropped by the stream before any reader sees
it (`project/instrukt/spec/feature/runner/event-transport`, Retention
contracts). An uninterested message is acknowledged
without calling the reaction. An interested one calls the reaction and is
acknowledged after it succeeds; the acknowledgement is confirmed by the server.
A crash before that acknowledgement offers the message again, including after
an external side effect whose response was lost: handlers own idempotent
effects. For activation, success is durable acceptance of keyed activations,
not a session's start, delivery, turn completion or domain mutation
(`project/instrukt/spec/feature/runner/procedure-subscription-routing`). Existing readers catch up only
while stream messages remain; new consumers do not scan the SQLite history or
replay old stream messages.

### Ordered failure and dead letters

<!-- planned-change:route-company-inbound-via-nats -->
The reliability defaults are three handling attempts, a 30,000 ms wait before a
message whose attempt ended without an outcome is offered again, and a
5,000 ms recovery sweep while running. While running, a reader with nothing to read
waits on its stream for the next message for up to that sweep, instead of
sleeping between reads, so a new message is handled as it arrives. A failed attempt is offered again at the
next opportunity; later work in that consumer waits until the message is
handled or parked. An attempt cut off by a crash or a stop counts as an attempt.
Invocation shutdown retains pending obligations for the next drain. A malformed
message enters this failure path with its original payload as evidence.

At the third failed attempt the handler parks the message: it publishes a
dead-letter record to the dead-letter stream of the message's endpoint
(`INSTRUKT_LOCAL_DLQ` or `INSTRUKT_DLQ`) and ends the message's delivery. The
record names the consumer and the source coordinate, retains the original
envelope or raw payload, and records the attempt count, the message's stream
time as first attempt, the last attempt and the last failure. When the last
attempt ended without an outcome, the server's notice that attempts ran out is
kept by the endpoint's advisory stream, and the consumer parks that message with
the failure "attempts ran out without an outcome". A message whose attempts ran
out unparked, because its last attempt was cut off or the park of its third
failure failed, is parked with that failure before the reader handles any
later message; one that no later message follows is parked from the server's
notice. Each park carries one identity per
reader and message, so the stream keeps one record however many times it is
published. The parked message stays in its source stream; other consumers still
read it.
<!-- change:route-company-inbound-via-nats -->
The reliability defaults are three handling attempts, a 30,000 ms wait before a
message whose attempt ended without an outcome is offered again, and a
5,000 ms recovery sweep while running. While running, a reader with nothing to
read waits on its stream for the next message for up to that sweep, instead of
sleeping between reads, so a new message is handled as it arrives. Under
serialized single-in-flight mode, a failed attempt is offered again at the next
opportunity and later work in that consumer waits until the message is handled
or parked. Under keyed-concurrency mode, a failed attempt enters delayed retry
backoff and releases its key's active slot so unrelated keys and newer ready
messages for the same key proceed while the deferred attempt waits. An attempt
cut off by a crash or a stop counts as an attempt. Invocation shutdown retains
pending obligations for the next drain. A malformed message enters this failure
path with its original payload as evidence.

At the final failed attempt the handler parks the message: it publishes a
dead-letter record to the dead-letter stream of the message's endpoint
(`INSTRUKT_LOCAL_DLQ` or `INSTRUKT_DLQ`) and ends the message's delivery. The
record names the consumer and the source coordinate, retains the original
envelope or raw payload, and records the attempt count, the message's stream
time as first attempt, the last attempt and the last failure. When the last
attempt ended without an outcome, the server's notice that attempts ran out is
kept by the endpoint's advisory stream, and the consumer parks that message with
the failure "attempts ran out without an outcome". Under serialized
single-in-flight mode, a message whose attempts ran out unparked (because its
last attempt was cut off or the park of its final failure failed) is parked
with that failure before the reader handles any later message; under
keyed-concurrency mode, parking an unparked exhausted message is isolated to
that message's own delivery path and never blocks unrelated keys. One that no
later message follows is parked from the server's notice. Each park carries one
identity per reader and message, so the stream keeps one record however many
times it is published. The parked message stays in its source stream; other
consumers still read it.
<!-- /planned-change:route-company-inbound-via-nats -->

Every dead letter is announced as `instrukt.system.event.dead_lettered`, a
fact recorded in the local event log and published like any other local fact,
retried until accepted. It preserves the consumer, parked message,
stream-entry subject, causation and none origin as a declared stateless fact;
it never states successful business handling. A failed dead-letter
announcement that is itself parked is not announced again.

A reaction that panics is caught where it is called: the message counts a
failed attempt, as any failure does, and the reader goes on.

A message the stream discarded before a reader reached it is a visible loss:
the reader compares its acknowledged position with the stream's first message
and records an `instrukt.system.event.lost` fact naming the stream and the lost
sequence range, published like any other local fact.

The activation matcher reads the published subscriptions entry by entry: an entry
that cannot be decoded, or that is invalid, is dropped and named in
`instrukt events status`, and every other subscription stays active. An index that
cannot be read as a whole, including a document whose snippet list is missing or is not a YAML sequence, fails
the event's handling, which is retried and then parked. A valid procedure
can start a successor and be read with `instrukt docs get` while another
index entry is broken. The reading names the dropped entries.

### Lifetime distinction

This port's procedure reactions are retained occurrences. Live notifications
have no durable readers, capture a current position and use a
bounded backlog; current-state owners recover their authoritative source before
resuming after gaps, while transient presentation intentionally omits missed
frames. That distinction creates no UI, correlation or notification consumer.

## Use cases

### UC-EC1: Keep one responsibility responsive while another fails

```gherkin
Given a developer has two independent consumers interested in an occurrence
When one reaction fails or remains slow
Then the other receives and settles it without waiting for the first
```

### UC-EC2: Avoid acting twice on a retained occurrence

```gherkin
Given a developer has a successful reaction for an event ID
When that ID is published again within seven days
Then the repeat is dropped and the reaction is not repeated
But after the duplicate window the repeat may be handled again
```

### UC-EC3: Resume handling that was interrupted

```gherkin
Given a developer has a pending reaction when instrukt stops
When it resumes before stream retention ends
Then work whose acknowledgement was not confirmed is offered again
And an effect accepted before a lost acknowledgement is not accepted twice
```

### UC-EC4: Act only where a procedure event was emitted

```gherkin
Given a developer runs an own-computer consumer on two computers
When one emits a matching occurrence
Then only that computer is handed it for reaction
```

### UC-EC5: Select a vocabulary branch precisely

```gherkin
Given a developer subscribes to erp.invoice.*
When invoice.paid and invoice.overdue.reminded events arrive in the erp domain
Then both are selected
And erp.invoice and erp.invoices.paid are not selected
```

### UC-EC6: Correct an invalid event selection before publication

```gherkin
Given a developer declares a partial or embedded wildcard or an empty-segment type pattern
When the declaration is validated
Then it is refused naming the invalid pattern and cannot become an active subscription
```

### UC-EC7: Route the same facts independently of opaque payloads

```gherkin
Given a developer receives events with the same selection attributes but different opaque data
When consumer interest is evaluated
Then selection is identical and only the selected reaction interprets data
```

### UC-EC8: Inspect a persistent failure while later work proceeds

```gherkin
Given a developer has an event that fails through the attempt ceiling, including a malformed entry
When parking succeeds
Then its original evidence and failure facts are inspectable as that consumer's dead letter
And later entries proceed
And the dead letter is announced as a recorded fact, published until accepted
But a failed park leaves it unparked and retries the park before later entries
```

### UC-EC9: Catch up an existing responsibility after downtime

```gherkin
Given a developer stops a retained consumer while events arrive
When it runs again
Then its pending entries precede new entries within the retained stream
And discarded messages are recorded as a loss rather than successful handling
```

### UC-EC10: Start a newly registered reaction from the present

```gherkin
Given a developer registers a new retained consumer after older events exist
When its reader is prepared and new producers are admitted
Then it receives subsequent occurrences without replaying stream or local-log history
```

### UC-EC13: A developer's procedure keeps responding while another's subscription is broken

```gherkin
Given a developer has published two procedures that subscribe to events, and the subscription entry of one of them is broken
When an event the other procedure subscribes to arrives
Then that procedure's agent takes the event up
And if the agent has closed, its successor takes the next event up
And the developer can read that procedure and sees the broken entry named in the reading and in status
```

<!-- planned:route-company-inbound-via-nats -->
### UC-EC14: Process independent keyed messages concurrently while serializing active work per key

```gherkin
Given a developer has a keyed-concurrency consumer handling messages partitioned by key
When an active message for a first key is slow and messages arrive for a second key and again for the first key
Then the second key's message is handled and acknowledged without waiting for the first key
And the later message for the first key waits until the active message for that same key finishes
When an earlier message for a key fails and enters delayed retry backoff while a newer message arrives for that same key
Then the newer message is handled without waiting for the deferred retry
```
<!-- /planned:route-company-inbound-via-nats -->

## Known caveats

- Repeat dropping and replay are bounded as `project/instrukt/spec/feature/runner/event-transport` (Retention contracts) states. This is no permanent exactly-once business-effect contract.
- After a hard kill of the server, acknowledgements given in its last moments can be lost and their messages offered again; handlers' idempotent effects absorb the repeat.
- UC-EC11 and UC-EC12's notification/correlation goals have no admitted instrukt consumers and are not repurposed.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/event-transport](event-transport.md)
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md)
