---
visibility: internal
number: 12
date: 2026-12-20
description: Use a narrow direct Cloudflare v4 REST client over instrukt-outside's metered single-send transport for company tunnel provisioning and revocation.
---
# Direct Cloudflare Tunnel REST Client — ADR

## Context

`instrukt ingress provision` and `instrukt ingress revoke` manage per-company
remotely managed Cloudflare Tunnels and their proxied DNS records from an
operator workstation (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).
The operation needs six narrow v4 REST endpoints: zone lookup, tunnel
lookup/create/delete, remote tunnel ingress configuration read/write
(`GET`/`PUT /accounts/{id}/cfd_tunnel/{tid}/configurations`), scoped tunnel
token fetch (`GET /accounts/{id}/cfd_tunnel/{tid}/token`), active replica
connection cleanup (`DELETE /accounts/{id}/cfd_tunnel/{tid}/connections`), and
DNS record lookup/create/update/delete.

Every call must run through the workspace's single-attempt, no-redirect,
no-proxy HTTP client with bounded response reads, per-call metering and IETF
`Ratelimit`/`Ratelimit-Policy` header accounting
(`project/instrukt/design/architecture/outside-gate`), and body-free error
handling that never echoes raw upstream response text or credentials.

## Decision

Implement the narrow Cloudflare v4 client directly in
`crates/instrukt-runner/src/tunnel/_api.rs` on top of
`instrukt_outside::http::build_direct_single_send_client`, `send_metered`
(`ChargeRule::Cloudflare`), and `read_bounded_body`, keeping all route and
hostname validation pure and pre-API in `crates/instrukt-runner/src/tunnel/_routes.rs`.

## Alternatives Considered

- [`cloudflare` Rust crate (`0.14.1` / `0.14.0`, `cloudflare/cloudflare-rs`)](https://github.com/cloudflare/cloudflare-rs):
  covers creating, listing, updating, and deleting tunnels plus DNS records,
  but its `cloudflare/src/endpoints/cfd_tunnel/` module omits all three
  remaining operations required here: remote tunnel configuration read/write
  (`/cfd_tunnel/{tid}/configurations`), scoped tunnel token retrieval
  (`/cfd_tunnel/{tid}/token`), and active-connection cleanup before deletion
  (`/cfd_tunnel/{tid}/connections`). In addition, its
  `framework::client::async_api::Client::new` builds an internal
  `reqwest 0.12.12` client (the workspace uses `reqwest 0.13.5`) with default
  redirect following and ambient proxy inheritance, accepts no caller-supplied
  HTTP transport, exposes no hook for `instrukt-outside` call metering or IETF
  rate-limit headers, and buffers response bodies without a caller byte bound.
- [`cf-tunnel-rs`](https://docs.rs/cf-tunnel-rs): implements the data-plane
  tunnel connector protocol rather than the Cloudflare v4 management API; guest
  data-plane tunnels intentionally run the official pinned
  `cloudflare/cloudflared` image inside guest Docker.
- Invoking `cloudflared` CLI on the operator host: requires interactive
  per-zone `cert.pem` credentials instead of scoped Cloudflare API tokens,
  provides no declarative remote ingress-rule merge or foreign-DNS refusal, and
  adds an operator-host runtime dependency.

## Consequences

All Cloudflare management traffic shares the same single-send, bounded, metered
transport as the rest of `instrukt` without introducing a duplicate `reqwest`
major version or splitting half the endpoints onto an SDK and half onto raw
HTTP. The project owns the six v4 endpoint paths and response envelopes and
must track upstream Cloudflare v4 API changes. Reconsider adopting an official
Rust SDK if it covers remote tunnel configurations, token retrieval, and
connection cleanup while accepting a caller-supplied HTTP client and bounded
header-aware response handling.
