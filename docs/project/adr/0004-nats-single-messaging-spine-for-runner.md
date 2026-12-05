---
description: Commit to NATS JetStream as the single messaging spine for all reactive instrukt-runner features, turning external connectors into thin protocol adapters over NATS events.
number: 4
date: 2026-12-05
---

# NATS JetStream as Single Runner Messaging Spine — ADR

## Context

`instrukt` installs and operates an owned local NATS server (`nats-server`) whenever a host demands messaging (`project/instrukt/spec/feature/runner/module-installation`). Existing surfaces use NATS across two endpoint scopes with distinct semantics:

- **Event transport (JetStream on the configured messaging endpoints):** delivers declared events and signed webhooks with durable buffering, occurrence-ID deduplication, retry backoff, and dead-letter streams (`project/instrukt/spec/feature/runner/event-transport`, `project/instrukt/spec/feature/runner/event-consumers`).
- **Cluster endpoint (`EventScope::Cluster`, which defaults to the local server unless `nats.cluster.url` names a separate cluster):** carries fleet request-reply queries (`computer_fleet`) and MCP sign-in returns (subject-keyed retrieve-and-delete entries, without JetStream dead-letter streams).

Alongside that NATS infrastructure, `instrukt-company` implemented a separate ~12.4k-line SQLite-backed inbound queue, relay loop, and retry scheduler to connect external chat channels (such as Slack) to agent sessions. Operating two independent inbound delivery and retry engines splits the platform down the middle: SDLC workflows and webhooks are event-driven over NATS JetStream, while chat connectors are hard-wired into a bespoke SQLite relay. Active `instrukt-runner` hosts commonly already run local NATS for events, operator history search, or MCP sign-in, so keeping a second SQLite-based broker for connectors pays NATS's operational footprint while duplicating delivery, buffering, and retry logic — and forces every future external channel (email, GitHub mentions, additional chat platforms) to choose between incompatible plumbing styles.

## Decision

Make **NATS JetStream the single messaging spine for all reactive `instrukt-runner` features** — events, webhooks, and company connectors alike:

1. **Standard runner messaging dependency:** Local NATS is demanded whenever any reactive or connector feature is enabled on a host, including company connectors. Plain non-runner CLI operations (`docs`, `repo`, static validation) remain NATS-free.
2. **Thin protocol connectors:** External connectors act solely as protocol adapters translating external platform traffic into internal NATS events (and invoking vendor SDKs directly for outbound replies under `sdlc/policy/state-storage`). Connectors own no message queue, no retry scheduler, and no agent session lifecycle logic.
3. **Conversation-capable NATS consumer delivery:** Extend the runner's NATS consumer contract to support per-key conversation concurrency and single-turn framing alongside existing standing-agent batch delivery, while preserving strict isolation so wildcard (`*`) procedure subscriptions never fire on company conversation traffic.
4. **Pure state in `state/instrukt.db`:** Under `project/instrukt/adr/0003-two-store-sqlite-ceiling`, `state/instrukt.db` retains only durable local state (such as external-thread-to-session bindings and minimal cursors), never feature-local message queues or retry schedules.

## Alternatives Considered

- **Two-lane split (NATS for async system events; in-process SQLite relay for interactive chat):** Rejected because active runner hosts already pay the cost of local NATS, leaving a permanent duplicate delivery/retry engine in `instrukt-company` and splitting future channel integrations across two incompatible paradigms.
- **Route company chat through the existing single-in-flight (`max_ack_pending: 1`) batched notification consumer unchanged:** Rejected because `max_ack_pending: 1` introduces cross-conversation head-of-line blocking and 32-entry non-conversation batch framing breaks single-turn interactive semantics, active-speaker correlation, and wildcard isolation.
- **Drop NATS and use SQLite tables for all event queuing:** Rejected because SQLite lacks native JetStream subject routing, occurrence-ID deduplication, dead-letter streams, and cross-computer fleet request-reply.

## Consequences

- **Positive:** One coherent event-driven architecture across every external surface; adding a new channel means implementing a thin translator over NATS rather than wiring into runner relay loops; retires bespoke SQLite queuing, retry scheduling, and gap-repair machinery.
- **Negative:** Hosts running company connectors require local NATS, retiring the former guarantee that company chat operates when local NATS event transport is absent or degraded.
- **Negative:** Converging company conversations onto NATS requires extending the runner's consumer layer with per-key concurrency and single-turn framing and migrating existing company conversation contracts and acceptance tests as a dedicated architectural change.
