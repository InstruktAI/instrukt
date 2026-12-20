---
description: Per-company outbound-only Cloudflare Tunnel ingress — operator provisioning with scoped per-company tunnel tokens, fail-closed loopback routing for signed webhooks and public connectors, single-level Universal-SSL-compatible hostnames, and live guest tunnel status without inbound host or guest ports.
delivered_by: [guest-public-ingress]
---

# Outbound Tunnel Ingress — Spec

## What it is

An isolated company Linux guest reaches public HTTPS callers without opening any
inbound network port on the host box or inside the guest. Each company guest
runs its own outbound-only Cloudflare Tunnel (`cloudflared` in Docker) dialing
out with a per-company tunnel token. Shared hosts and dedicated company hosts
use the exact same topology, so no public-facing capability requires splitting a
company onto its own machine.

The platform operator provisions, updates, and revokes each company's tunnel
through the Cloudflare API under the operator's account (keeping Cloudflare API
credentials off the guest). Inside the guest, only the single company's scoped
tunnel token is stored in the machine-local protected secrets store; global
configuration validation belongs to
`project/instrukt/spec/feature/configuration/layered-configuration`, and guest
tunnel container lifecycle convergence, drift verification, and withdrawal
belong to `project/instrukt/spec/feature/runner/module-installation`.

## Canonical fields

### Per-company hostname convention

Each company guest with public ingress uses one public HTTPS base address
recorded in global `ingress.url`:

- **Operator-hosted default:** Single-level subdomain `in-<company>.<domain>`
  (for example `https://in-acme.example.com`), where `<company>` is the
  company's slug and `<domain>` is the operator's hosted zone. Using a single
  label below the apex works under standard Cloudflare Universal SSL without
  requiring paid multi-level edge certificates and avoids colliding with
  reserved top-level hostnames (`www`, `api`, `app`, `mail`, `docs`, `erpnext`).
- **Company-owned domain (graduation):** A company that moves to its own
  Cloudflare account or domain replaces only `ingress.url` (for example
  `https://in.yourcompany.com`) and its tunnel token reference in machine-local
  protected secrets, then re-converges installation; no guest routing or
  connector behavior changes.

### Operator provisioning, route reconciliation, and revocation

The operator manages remotely managed Cloudflare Tunnels (`config_src:
cloudflare`) against the Cloudflare API using credentials loaded from the
operator environment (never stored in the company guest, never committed, and
never printed in stdout, stderr, or logs):

- **Provisioning (idempotent):** Creates (or reuses by stable per-company
  tunnel name) one remotely managed Cloudflare Tunnel per company, configures
  its remote ingress rules, upserts a proxied DNS `CNAME` record pointing the
  company's hostname to `<tunnel-id>.cfargotunnel.com`, and writes the
  per-company tunnel token exclusively to an owner-only (`0600`) output file so
  the operator can load it into the guest's protected secrets without exposing
  it in any terminal or conversation transcript.
- **Allowlisted loopback routing:** Every tunnel ingress rule binds the
  company's hostname and an explicit URL path prefix to a loopback origin
  target (`http://127.0.0.1:<port>`):
  - The inbound webhook and callback prefix (`^/hooks/inbound/.*`) always
    routes to `http://127.0.0.1:<ingress.port>`, serving signed company and
    project webhooks, push conversation webhooks (such as Teams and WhatsApp),
    and MCP sign-in returns through the existing loopback receiver
    (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`,
    `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`).
  - Additional public connector HTTP endpoints (such as a company's website
    chat widget serving static assets, chat API, and server-sent events) are
    declared as explicit `(path, loopback_port)` routes on the same tunnel so
    each connector binds only its own loopback port with no buffering proxy
    between `cloudflared` and the loopback listener.
  - Every target outside `127.0.0.1:<port>` (any non-loopback IP, external
    hostname, Unix socket, or port `0`) is refused before any Cloudflare API
    mutation occurs.
  - A mandatory fail-closed catch-all rule (`http_status:404`) closes every
    ingress configuration so unrouted paths, runtime control ports, local NATS,
    SSH, and sibling services remain unreachable.
- **Route reconciliation:** Re-applying a company's tunnel routes updates the
  remote ingress configuration idempotently with zero tunnel duplication while
  preserving the `/hooks/inbound/.*` route and the catch-all `404` rule.
- **Revocation:** Revoking one company's tunnel removes only that company's DNS
  `CNAME` record and Cloudflare Tunnel, leaving every other company's tunnel and
  DNS records untouched.

All Cloudflare API calls leave through `instrukt-outside` so outbound request
metering and cooldowns follow the single outside-call home
(`project/instrukt/design/architecture/outside-gate`).

### Guest execution and diagnostics

Inside the company guest:

- `cloudflared` runs inside the guest's native Docker daemon using only the
  company's scoped tunnel token (zero Cloudflare API credentials inside the
  guest, zero local ingress override file).
- The container uses Linux host loopback networking so it can forward matched
  requests to `127.0.0.1:<ingress.port>` and declared loopback connector ports
  while keeping every `instrukt` listener strictly bound to loopback.
- The token is supplied through an owner-only (`0600`) runtime environment file
  and never passed in command-line arguments, container command strings, logs,
  or status output.
- The container runs with hardened defaults (pinned image reference, non-root
  execution, read-only root filesystem, dropped Linux capabilities, no new
  privileges).
- `instrukt events status` reports the outbound tunnel's configured state and
  live health alongside `ingress` placement and public address, naming an
  actionable diagnostic when the tunnel is stopped or unhealthy while never
  disclosing the tunnel token.
- During a quiesced host-to-host guest migration
  (`company/procedure/migration`), stopping the source guest's managed services
  stops `cloudflared` so two guests never connect to the same tunnel
  simultaneously, and converging installation on the destination guest restores
  the same tunnel without DNS or host-level ingress changes.

## Use cases

### UC-OTI1: Provision an isolated company guest's outbound public ingress tunnel

```gherkin
Given a platform operator holds Cloudflare account and zone credentials in their environment for a hosted domain
When the operator provisions outbound public ingress for a company with its public hostname and local receiver port
Then a remotely managed tunnel and proxied DNS record are created for that company's hostname
And the tunnel routes the inbound webhook path prefix to the guest's loopback receiver and closes all other paths with not found
And the per-company tunnel token is written only to a protected file and never appears in command output or diagnostics
```

### UC-OTI2: Reconcile allowlisted connector routes and refuse non-loopback targets

```gherkin
Given a company already has a provisioned outbound public ingress tunnel
When the operator updates the tunnel to include an additional public connector path routed to a loopback port
Then the existing tunnel and DNS record are reused without duplication and both the inbound webhook prefix and connector path route to their loopback ports with a not-found catch-all
But when the operator supplies a route targeting a non-loopback address or an invalid path
Then provisioning refuses the request before calling Cloudflare and leaves the tunnel unchanged
```

### UC-OTI3: Revoke one company's public ingress tunnel without affecting sibling companies

```gherkin
Given two hosted companies each have their own provisioned outbound tunnel and DNS record under the operator's Cloudflare account
When the operator revokes public ingress for one company
Then that company's DNS record and tunnel are removed
And the other company's tunnel and DNS record remain intact
```

### UC-OTI4: Observe outbound tunnel health alongside ingress diagnostics without leaking secrets

```gherkin
Given a designated ingress computer has an outbound tunnel configured with a protected token reference
When an operator inspects event and ingress status while the tunnel container is running
Then status reports the public ingress address and confirms the outbound tunnel is running without disclosing the tunnel token
But when the tunnel container is stopped or unavailable
Then status reports the tunnel unhealthy with an actionable remediation message and still discloses no token
```

## Known caveats

- Cloudflare edge rate limiting, bot filtering, and path-specific cache bypass
  rules (such as bypassing edge caching for server-sent events) are configured
  at the Cloudflare zone/edge layer alongside the tunnel; downstream consumers
  (such as browser-facing chat connectors) own verifying streaming behavior and
  origin allowlists end-to-end.
- Using a multi-level hosted subdomain (such as `<company>.in.<domain>`)
  requires Cloudflare Advanced Certificate Manager or a delegated child zone;
  the default single-level pattern (`in-<company>.<domain>`) works on standard
  Universal SSL.
- Operator-side provisioning requires valid Cloudflare API credentials with
  Cloudflare Tunnel Write and DNS Write permissions for the target account and
  zone; the guest itself never holds those credentials.

## See Also

- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](single-ingress-webhook-termination.md)
- [project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework](inbound-webhook-endpoint-framework.md)
- [project/instrukt/spec/feature/runner/module-installation](module-installation.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/configuration/owned-files](../configuration/owned-files.md)
