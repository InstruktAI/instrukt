---
description: Opt-in one-way product feedback submission, receive-only ingress intake into a bounded cluster stream, and nightly safety-screened curation handed to a runtime agent thread that publishes a domain-grouped Markdown digest and raises a deep-link operator alert.
delivered_by:
  - upstream-feedback-loop
---

# Product Feedback — Spec

## What it is

Product feedback closes the loop between day-to-day agent operation across
company and platform sessions and upstream platform craft without coupling
company homes to platform internals, inventing a new notification transport, or
exposing tool-bearing agents to unscreened public input
(`system/principle/security-under-compromise`,
`project/instrukt/principle/one-home-per-concern`).

The flow has three separated stages:

1. **Sender (`instrukt feedback`).** An imperative one-way CLI command sends
   size-bounded, plain-English generalized feedback by direct HTTPS POST to the
   computer's globally configured destination. It defaults to `off` (zero
   outbound traffic), supports `upstream`
   (`https://feedback.instrukt.ai/hooks/inbound/feedback`) or a custom HTTPS
   URL with an optional secret reference from machine-local `secrets.env`,
   accumulates no local guest bucket, runs no local rate-limit or regex
   scrubbing machinery, and emits no platform events.
2. **Receive-only ingress (`/hooks/inbound/feedback`).** On the designated
   ingress computer, when explicitly enabled in global configuration, the
   existing loopback webhook receiver accepts `POST` submissions under the
   existing `/hooks/inbound` prefix, validates method, payload size, minimal
   JSON shape, and optional shared secret, publishes immediately to a dedicated
   bounded cluster NATS JetStream stream (`INSTRUKT_FEEDBACK`), and returns
   accepted (`202`). It stores nothing locally and runs no model on ingress.
3. **Nightly safety-screened curation.** On the explicitly named reacting
   computer (distinct from the ingress computer and free of public listeners), a
   scheduled nightly job pulls pending messages from `INSTRUKT_FEEDBACK` through
   a durable consumer. On empty days it finishes silently without screening,
   starting a thread, or notifying. When pending submissions exist, it screens
   each submission through `instrukt-screening` (`is_safe`) first, discarding
   unsafe entries before any agent sees them; when safe submissions remain, it
   hands the screened batch to a runtime agent thread (model selected through
   `agents.yaml`) and acknowledges consumed messages only after handoff
   succeeds. That agent groups the observations by owning domain into a plain
   Markdown digest in its own thread and calls `instrukt events alert` so the
   platform administrator receives a concise notification with the deep link
   back to that thread.

Global configuration ownership and validation live in
`project/instrukt/spec/feature/configuration/layered-configuration`; role
capability admission (granting `default`, `company-agent`, and standing/platform
roles while withholding focused unattended builder/worker roles) lives in
`project/instrukt/spec/feature/configuration/roles-and-capabilities`; ingress
placement and loopback edge termination live in
`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`;
untrusted-text safety screening lives in
`project/instrukt/spec/feature/screening/untrusted-text-screening`; runtime
session launch lives in `project/instrukt/spec/feature/runtime/adapter`; and
concise reference-and-link operator alerting lives in
`project/instrukt/spec/feature/runner/anomaly-notification`.

## Canonical fields

### Sender contract (`instrukt feedback`)

- **Command surface:** `instrukt feedback --text <text>` accepts a non-empty,
  tightly size-bounded plain-text observation and sends it as one direct HTTPS
  POST to the global configured feedback destination.
- **Payload privacy boundary:** An outbound submission carries only the
  submitted plain-text observation in its payload and includes no company,
  installation, computer, user, or session identifier fields (beyond standard
  transport headers and any optional operator-configured authentication
  credential); because delivery is a direct HTTPS POST, the sending host's
  network origin remains inherently visible to the collector's edge proxy for
  transport and abuse filtering (`system/policy/public-surface-privacy`).
- **Destination pinning:** The destination is read exclusively from global
  machine configuration (never from committed `company.yaml`, rendered skills,
  or command-line URL overrides) so tenant repositories and untrusted prompts
  cannot redirect outbound traffic
  (`system/principle/security-under-compromise`,
  `project/instrukt/spec/feature/configuration/layered-configuration`).
- **Default off with clear door:** When global feedback is `off` (the default),
  the command makes zero network requests and exits non-zero with a concise
  message explaining how the operator can opt in or contribute via GitHub
  (`general/principle/trust-and-guardrails`).
- **Minimalist client boundary:** The client performs no local queueing or
  bucket accumulation, no client-side rate limiting, no regex scrubbing engine
  (clean generalized prose is governed by agent briefs and
  `system/policy/public-surface-privacy`), and no cross-guest NATS traffic.
- **Role admission:** Capability admission is enforced by
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`:
  `default`, `company-agent`, and standing/platform agent roles hold the grant,
  while focused unattended `builder` and `worker` roles do not, keeping
  untrusted code/repository sessions free of an outbound POST surface
  (`system/principle/security-under-compromise`).

### Ingress contract (`/hooks/inbound/feedback`)

- **Opt-in placement:** Disabled (`404`) by default unless explicitly enabled
  in global configuration on the designated ingress computer; when enabled, it
  supplies receiver demand on that computer alongside existing inbound routes
  (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).
- **Validation and admission:** Accepts `POST` only, enforces a tight payload
  size ceiling, validates a minimal JSON payload shape carrying the plain-text
  observation, and verifies an optional configured shared secret for private or
  managed collectors. Edge TLS termination, rate limiting, and abuse filtering
  remain with the operator's edge proxy under `/hooks/inbound`.
- **Stream isolation:** Accepted submissions are published immediately to a
  dedicated bounded cluster NATS JetStream stream (`INSTRUKT_FEEDBACK` with
  `max_messages` and `max_age` bounds) structurally separate from domain event
  streams so procedure activation never sees untrusted public POSTs and no
  standing agent wakes per request
  (`system/principle/security-under-compromise`,
  `project/instrukt/principle/one-home-per-concern`).
- **Zero local state or inference:** Ingress stores nothing locally and invokes
  no model. Unavailability of the cluster messaging endpoint returns a
  transient failure (`503`) rather than buffering locally.

### Nightly curation contract

- **Scheduled execution on reacting computer:** Runs on a nightly schedule on
  the explicitly named reacting computer (`ingress.reactions`, distinct from
  `ingress.computer` and free of public listeners), pulling pending submissions
  from `INSTRUKT_FEEDBACK` through a durable JetStream consumer. When no pending
  submissions exist, the run finishes silently without screening, launching a
  thread, or notifying (`sdlc/policy/outside-call-cost`).
- **Mandatory safety screening before agent handoff:** Every pending submission
  is screened through `instrukt-screening` (`is_safe`,
  `project/instrukt/spec/feature/screening/untrusted-text-screening`) before
  any tool-bearing agent sees it; unsafe or flagged entries are excluded
  (`system/principle/security-under-compromise`). If all pending submissions
  are excluded as unsafe, the batch is acknowledged and no agent thread is
  started.
- **Runtime agent curation and deep-link alert:** When safe submissions remain,
  the runner hands the screened batch to a normal runtime agent thread (using
  its configured role/model selection in `agents.yaml` and curation procedure)
  and acknowledges consumed `INSTRUKT_FEEDBACK` messages only after that
  handoff succeeds (leaving them unacknowledged on screening or launch failure
  so the next run retries). The agent deduplicates and groups observations by
  owning domain (`general`, `company`, `marketing`, `erpnext`, `sdlc`, or
  `unserved domain demand`), distinguishes autonomous structural friction/gaps
  from human-approved upstream donations, preserves original observations
  alongside synthesis, includes a short filtered-out tail for brief tuning,
  presents the plain Markdown digest in its own runtime thread, and calls
  `instrukt events alert` so the platform administrator receives one concise
  alert carrying the deep link back into that thread
  (`project/instrukt/spec/feature/runner/anomaly-notification`).

## Use cases

### UC-PF1: Submit generalized feedback to the configured destination

```gherkin
Given an operator has enabled global product feedback pointing at a configured HTTPS endpoint
When a company's agent, a standing platform agent, or a human-attended session submits a non-empty plain-text observation within the size bound
Then instrukt sends one direct HTTPS POST to that configured endpoint and succeeds
And when global product feedback is off
Then instrukt makes no outbound request and exits with guidance explaining how to opt in or contribute via GitHub
And when the observation is empty or exceeds the size bound
Then instrukt refuses the submission before making any outbound request
```

### UC-PF2: Accept opt-in feedback on ingress into an isolated bounded cluster stream

```gherkin
Given an operator has enabled the feedback receiver on the designated ingress computer
When a valid POST submission within the size bound and matching any configured shared secret arrives at the inbound feedback path
Then the receiver publishes the submission to the dedicated bounded cluster feedback stream and responds with accepted
And it stores nothing locally and invokes no model or standing agent
But when the feedback receiver is disabled
Then the receiver responds with not found without publishing
And when a request uses another method, exceeds the size bound, has an invalid payload shape, or fails the configured shared secret
Then the receiver rejects it without publishing
```

### UC-PF3: Screen pending feedback nightly and hand safe observations to a curation agent thread

```gherkin
Given pending feedback submissions are queued in the cluster feedback stream
And the reacting computer is configured with untrusted-text screening and a runtime
When the nightly feedback curation run executes
Then it pulls the pending submissions and screens each through untrusted-text screening before any agent reads them, excluding unsafe entries
And when safe submissions remain it hands only the safe batch to a runtime agent thread whose procedure produces a domain-grouped plain Markdown digest in that thread and raises a concise deep-link operator alert, acknowledging the consumed submissions only after handoff succeeds
But when screening or thread launch fails
Then the consumed submissions remain unacknowledged for the next run
And when no submissions are pending
Then the run finishes silently without screening, launching a thread, or notifying
```

## Known caveats

- Feedback submission is strictly one-way: senders receive delivery acceptance
  or failure from the HTTP endpoint and no ticket number or downstream status.
- Clean, tenant-data-free prose is governed by agent briefs and human
  confirmation rather than client-side regex redaction; any private text
  submitted over HTTPS cannot be recalled by the sender once accepted.
- Stream retention bounds (`max_messages` and `max_age`) cap pending volume;
  submissions that expire before a successful nightly run are dropped by
  JetStream retention.
- Because the curation agent runs in a normal tool-bearing runtime thread so
  the administrator can read the digest and delegate follow-up work directly,
  untrusted-text screening (`is_safe`) is a mandatory gate before any
  submission reaches that thread.

## See Also

- project/instrukt/principle/one-home-per-concern
- project/instrukt/design/architecture/homes
- project/instrukt/spec/feature/runner/single-ingress-webhook-termination
- project/instrukt/spec/feature/runner/anomaly-notification
- project/instrukt/spec/feature/runtime/adapter
- project/instrukt/spec/feature/configuration/layered-configuration
- project/instrukt/spec/feature/configuration/roles-and-capabilities
- project/instrukt/spec/feature/screening/untrusted-text-screening
- system/policy/public-surface-privacy
