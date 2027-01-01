---
visibility: internal
number: 14
date: 2027-01-01
description: The ingress stores every webhook delivery whose address has the right form, unread, and the reacting computer verifies it against the home the address names.
---
# Verify Webhooks Where Their Home Is — ADR

## Context

The ingress verified a webhook before it published the event. Verification
needs the declaring home's `webhooks:` declaration and its secret, so every
project and company with a webhook had to be present on the ingress, and its
secret stored there.

- The ingress is the computer the internet reaches. Keeping every home's
  webhook secret there puts them all behind the most exposed process of the
  cluster (`system/principle/security-under-compromise`).
- The reacting computer holds the same homes already, because procedures run
  there. Each declaration existed twice and could drift.
- Connecting a new outside system meant changing two computers, against the
  measure of `project/instrukt/principle/one-home-per-concern`.

The address of a delivery already names its home and source, and the cluster's
NATS server already carries unverified entries from the ingress in streams of
their own (sign-in returns and product feedback).

## Decision

The ingress recognizes the form of a delivery's address and stores the
delivery as received in a bounded work queue on the cluster endpoint. It reads
no home, no secret and no content. The reacting computer takes each delivery
from the queue, verifies it against the home its address names and publishes
the event. What does not verify is removed and never becomes an event.

Every address of the right form gets the same answer, given once the queue has
stored the delivery.

What a body means is read only by the scheme or field the declaration names.
A source that names neither passes its body on unread.

## Consequences

- The ingress holds no webhook secret and is not touched when a project or
  company adds, changes or removes a source.
- Consumers of events are unaffected: the event stream still carries verified
  events alone.
- A sender learns that its delivery was stored, not that it was accepted. A
  wrong secret or a misspelled address shows at the reacting computer, which
  therefore has to make refused deliveries visible.
- Anyone who knows the form of the address can fill queue capacity. Limiting
  how fast one sender may do so belongs to the edge in front of the receiver;
  the queue's own bounds keep the rest of the cluster's storage out of reach.
- A static bearer credential travels with its delivery and rests in the queue
  until the delivery is settled. The queue is readable only by the cluster's
  own authenticated computers.
- A webhook needs the reacting computer to become an event. While that
  computer is away, deliveries wait for it within the queue's bounds.

## Alternatives Considered

- **Keep verifying on the ingress.** A sender gets an exact answer, and no
  unverified delivery is stored. It keeps the secrets and the double
  declaration described above.
- **Ask the reacting computer while the sender waits.** The answer would be
  exact without secrets on the ingress. A delivery arriving while that
  computer is away fails and depends on the sender to send it again, which
  GitHub [does not do by itself](https://docs.github.com/en/webhooks/using-webhooks/handling-failed-webhook-deliveries).
  Each forged delivery would hold a receiver slot and a round trip. Different
  answers would also tell a stranger which projects, companies and sources
  exist.
- **Give the ingress one secret of its own for all senders.** It would turn
  strangers away before the queue. Senders sign with their own schemes, so the
  check could only be a token in the address, where logs and sender settings
  expose it, and the edge already limits rate.
