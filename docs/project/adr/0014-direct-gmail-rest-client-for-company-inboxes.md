---
visibility: internal
number: 14
date: 2026-12-30
description: Use a narrow direct Gmail v1 REST client over instrukt-outside's metered single-send transport with a dedicated inbox OAuth namespace separate from agent MCP declarations.
---
# Direct Gmail REST Client for Company Inboxes — ADR

## Context

Event-driven shared-mailbox intake (`project/instrukt/spec/feature/company/mail-arrival-events`)
needs five narrow read-only Gmail operations over six Gmail v1 endpoints for a
designated company inbox: registering and renewing push watches
(`POST /gmail/v1/users/me/watch`), reading incremental INBOX history deltas
(`GET /gmail/v1/users/me/history`), bounded fallback recovery when a history
cursor expires (`GET /gmail/v1/users/me/profile` and
`GET /gmail/v1/users/me/messages`), reading a single verified message's MIME
structure (`GET /gmail/v1/users/me/messages/{id}?format=full`), and fetching a
verified MIME part's binary attachment bytes
(`GET /gmail/v1/users/me/messages/{id}/attachments/{attachmentId}`).

Every call must run under the company mailbox's own read-only OAuth grant
(`gmail.readonly` + `offline_access`, encrypted at rest in `state/instrukt.db`
under `INSTRUKT_STATE_KEY`), obey `instrukt-outside`'s single-send no-redirect
bounded-body HTTP transport and `CallMeter` accounting
(`project/instrukt/design/architecture/outside-gate`), never echo raw mail,
attachment bytes, or credentials in errors or logs, and never grant unattended
agent sessions direct unscreened access to arbitrary mailbox messages.

## Decision

Implement a narrow Gmail v1 REST client in
`crates/instrukt-company/src/mail_inbox/_gmail.rs` directly over
`instrukt_outside::http::build_direct_single_send_client`, `send_metered`, and
`read_bounded_body`, gated through `instrukt-outside::Gate`. Keep the company
inbox OAuth lifecycle inside runner's existing MCP sign-in owner
(`crates/instrukt-runner/src/mcp/inbox.rs`) over `rmcp`/`oauth2` and
`mcp_registrations`/`mcp_logins`/`mcp_sign_ins`/`mcp_generations` under a
reserved non-slug namespace (`inbox:<key>`) that `instrukt mcp list|list-tools|call`
never exposes, reusing `/hooks/inbound/sign-in/<return_id>`, PKCE `S256`,
generation fencing, renewal leases, issuer-proof checks, OIDC account matching
against `inboxes.<key>.address`, and RFC 7009 revocation.

## Alternatives Considered

- **Google's hosted Gmail MCP server (`gmailmcp.googleapis.com`):** exposes no
  `get_attachment` tool for binary PDFs, rejects `RAW` format on messages with
  attachments, and exposes neither `users.watch` nor `users.history.list`.
  Additionally, declaring a company-login Gmail MCP server in `mcp:` would
  allow any unattended company session to invoke `get_message` across all
  messages without pre-screening or per-message event confinement.
- **`google-gmail1` / generated Google Discovery crates:** pull in legacy
  `hyper`/`yup-oauth2` stacks incompatible with the workspace's `reqwest 0.13`
  + `rustls` + `instrukt-outside` metered transport, bypass `StateCredentialKey`
  encrypted token storage, and carry transitive crates failing `cargo deny`.
- **Google Workspace Domain-Wide Delegation with service-account keys:**
  authorizes access across all mailboxes in the domain rather than one
  designated shared mailbox, and newer Google Cloud organizations block
  service-account key creation by default.

## Consequences

All company inbox Gmail calls share `instrukt`'s metered, gated, bounded,
no-redirect HTTP client and runner-owned `rmcp`/`oauth2` encrypted token
storage with zero new Cargo dependencies and zero exposure of arbitrary mailbox
reads to agent MCP sessions. The project owns the six Gmail v1 REST endpoint
shapes and tracks upstream Gmail API changes; adding another provider later
adds a sibling adapter behind the same provider-neutral `company.mail.received`
event and `instrukt company mail` CLI.
