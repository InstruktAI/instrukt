---
description: Per-company outbound-only Cloudflare Tunnel ingress — operator provisioning with scoped per-company tunnel credentials, fail-closed loopback routing for signed webhooks and public connectors, per-company revocation, graduation parity, and live tunnel health visibility without inbound host or guest ports.
---

# Outbound Tunnel Ingress — Spec

## What it is

<!-- planned-change:native-cloudflared-tunnel-service -->
An isolated company Linux guest reaches public HTTPS callers without opening any
inbound network port on the host box or inside the guest. Each company guest
runs its own outbound-only Cloudflare Tunnel (`cloudflared` inside the guest's
Docker runtime) dialing out with a per-company tunnel credential. Shared
operator host boxes and dedicated company hosts use the exact same topology, so
no public-facing capability requires splitting a company onto its own machine.
<!-- change:native-cloudflared-tunnel-service -->
An isolated company Linux guest (or a host box) reaches public HTTPS callers
without opening any inbound network port on the host box or inside the guest.
Each designated machine runs its own native outbound-only Cloudflare Tunnel
(`cloudflared` supervised through `instrukt install`'s service manager:
`systemd --user` on Linux and `launchd` on macOS) dialing out with a scoped
tunnel credential. Lean non-Docker company guests, builder guests, and shared
operator host boxes all share the exact same supervision model, so no
public-facing capability requires Docker or splitting a company onto its own
machine.
<!-- /planned-change:native-cloudflared-tunnel-service -->

The platform operator provisions, updates routes on, and revokes each company's
tunnel through the Cloudflare API under the operator's account while keeping
Cloudflare account credentials off the guest. Inside the guest, only that
company's scoped tunnel credential is present, never shared across companies
and never printed or logged. Public edge duties for inbound webhook and
callback traffic follow
`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`.

## Canonical fields

### Per-company public hostname

Each company guest with public ingress receives one public HTTPS hostname on a
Cloudflare-active zone managed by the operator (or on the company's own domain
and Cloudflare account when a company graduates):

- **Operator-hosted default:** Single-level subdomain `in-<company>.<domain>`
  (for Instrukt-hosted guests, `in-<company>.instrukt.ai`), where `<company>`
  is the company's slug and `<domain>` is the operator's Cloudflare-active
  hosted zone. Using a single label below the apex works under standard
  Cloudflare Universal SSL without paid multi-level edge certificates and
  avoids colliding with reserved top-level hostnames (`www`, `api`, `app`,
  `mail`, `docs`, `erpnext`).
- **Company-owned graduation:** A company that moves to its own Cloudflare
  account or custom domain replaces only its public hostname and per-company
  tunnel credential; guest routing and connectors remain unchanged.

### Operator provisioning, route updates, and revocation

The operator manages each company's tunnel under the operator's Cloudflare
account using credentials kept outside the company guest and never disclosed in
command output, errors, or logs:

- **Idempotent per-company provisioning:** Creates or reuses one remotely
  managed Cloudflare Tunnel for the company, routes the company's public
  hostname to that tunnel via proxied DNS, configures allowlisted ingress
  routing, and delivers the company's scoped tunnel token through a protected
  channel without printing it.
- **Fail-closed allowlisted loopback routing:** Every public route binds the
  company's hostname and an explicit URL path prefix to a loopback service
  inside the guest:
  - The inbound webhook and callback prefix routes to the guest's existing
    loopback ingress receiver
    (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`,
    `project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`),
    serving signed company and project webhooks, push conversation webhooks
    (such as Teams and WhatsApp), and MCP sign-in returns.
  - Additional public connector HTTP endpoints (such as an embeddable website
    chat widget serving static assets, chat API, and server-sent events) are
    admitted as explicit allowlisted path-to-loopback routes on the same tunnel
    with no buffering reverse proxy between the tunnel and the connector's
    loopback listener.
  - Any route targeting a non-loopback host or invalid path is refused before
    mutating Cloudflare.
  - Every unrouted path is closed as not found, keeping the guest's agent
    runtime port, local messaging server, SSH, and sibling services
    unreachable from the public internet.
- **Idempotent route updates:** Adding or updating a public connector route on
  an existing company tunnel reuses the existing tunnel and DNS record without
  duplication while preserving the inbound webhook route and fail-closed
  catch-all.
- **Per-company revocation:** Revoking one company's public ingress removes
  only that company's DNS record and tunnel, leaving every sibling company
  untouched.

All outbound calls to the Cloudflare API pass through the single outside-call
accounting boundary (`project/instrukt/design/architecture/outside-gate`).

### Guest operation, visibility, and migration continuity

Inside the company guest:

<!-- planned-change:native-cloudflared-tunnel-service -->
- `cloudflared` runs inside the guest's native Docker runtime dialing outward
  only, with zero inbound ports opened on the host box or guest and zero host
  socket or host-agent forwarding (`project/instrukt/adr/0005-per-company-linux-guest-isolation`).
- The guest holds only its own scoped tunnel credential (never Cloudflare
  account API credentials), and the credential is never exposed in process
  arguments, command output, logs, or diagnostics.
- An operator can inspect whether the guest's outbound tunnel is active and
  healthy alongside ingress diagnostics without exposing the tunnel credential.
- During a quiesced host-to-host guest migration
  (`company/procedure/migration`), stopping the source guest stops its tunnel
  so source and destination guests never attach concurrently, and starting the
  destination guest restores the same public hostname without DNS or
  host-level ingress changes.
<!-- change:native-cloudflared-tunnel-service -->
- Native `cloudflared` runs under the machine's OS service manager
  (`systemd --user` on Linux with portable unprivileged hardening:
  `NoNewPrivileges=yes`, `UMask=0077`, `UnsetEnvironment=TUNNEL_TOKEN
  TUNNEL_TOKEN_FILE`, and `Restart=always`; `launchd` on macOS with
  `KeepAlive` and `Umask`), dialing outward only with zero inbound ports opened
  on the host box or guest and zero host socket or host-agent forwarding
  (`project/instrukt/adr/0005-per-company-linux-guest-isolation`). Within one
  company guest, same-user filesystem boundaries stay governed by the guest
  isolation model (`project/instrukt/design/architecture/company-hosting`).
- The machine holds only its own scoped tunnel credential (never Cloudflare
  account API credentials), passed exclusively through an owner-only `0600`
  token file via `--token-file` and never exposed in process arguments,
  environment variables, command output, logs, or diagnostics.
- An operator can inspect whether the outbound tunnel service is active and
  healthy alongside ingress diagnostics without exposing the tunnel credential.
- During a quiesced host-to-host guest migration
  (`company/procedure/migration`), stopping and disabling the source guest's
  tunnel service stops its tunnel so source and destination guests never attach
  concurrently, and converging the destination guest restores the same public
  hostname without DNS or host-level ingress changes.
<!-- /planned-change:native-cloudflared-tunnel-service -->

## Use cases

### UC-OTI1: Provision an isolated company guest's outbound public ingress tunnel

```gherkin
Given a platform operator holds Cloudflare account credentials for a Cloudflare-active hosted zone
When the operator provisions outbound public ingress for a company guest with its public hostname and local webhook receiver port
Then a remotely managed tunnel and proxied DNS record are established for that company's hostname
And the inbound webhook path prefix routes to the guest's loopback receiver while all other paths are closed as not found
And the company's scoped tunnel credential is never printed in command output or diagnostics
```

### UC-OTI2: Update allowlisted public connector routes without duplicating the tunnel or admitting non-loopback targets

```gherkin
Given a company already has a provisioned outbound public ingress tunnel
When the operator adds a public connector path routed to a loopback port inside the guest
Then the existing tunnel and DNS record are reused without duplication and both the inbound webhook prefix and connector path reach their loopback targets while all other paths stay closed
But when the operator supplies a non-loopback target or invalid path
Then the update is refused before calling Cloudflare and the tunnel remains unchanged
```

### UC-OTI3: Revoke one company's public ingress without affecting sibling companies

```gherkin
Given two hosted companies each have their own provisioned outbound tunnel and DNS record under the operator's Cloudflare account
When the operator revokes public ingress for one company
Then that company's DNS record and tunnel are removed
And the other company's tunnel and DNS record remain intact
```

### UC-OTI4: Inspect outbound tunnel health without disclosing credentials

```gherkin
Given a company guest has outbound public ingress configured with its scoped tunnel credential
When an operator checks ingress and tunnel status while the tunnel is running
Then status confirms the public hostname and active tunnel health without disclosing the credential
But when the tunnel is stopped or unreachable
Then status reports the tunnel unhealthy with actionable recovery guidance and still discloses no credential
```

## Known caveats

- Cloudflare edge rate limiting, bot protection, and path-specific cache bypass
  rules (such as bypassing edge caching for server-sent events) belong to the
  Cloudflare zone edge configuration; downstream browser-facing connectors own
  verifying streaming behavior and origin allowlists end-to-end.
- Provisioning requires a Cloudflare-active zone for the chosen company
  hostnames and operator Cloudflare API credentials with Tunnel and DNS write
  permissions; company guests never hold those credentials.

## See Also

- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](single-ingress-webhook-termination.md)
- [project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework](inbound-webhook-endpoint-framework.md)
- [project/instrukt/design/architecture/outside-gate](../../../design/architecture/outside-gate.md)
- [project/instrukt/adr/0012-direct-cloudflare-tunnel-rest-client](../../../adr/0012-direct-cloudflare-tunnel-rest-client.md)
