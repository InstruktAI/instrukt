---
description: Connect a company's ERPNext site over MCP — `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, and per-person canonical-email sign-in.
visibility: public
---

# ERPNext Service Onboarding — Procedure

## Required reads

- [general/procedure/company-onboarding/services/overview](overview.md)

## Goal

Connect a company's ERPNext site into the company's `mcp` declarations through
`general/procedure/company-onboarding/service-connection` so every person in the
company operates ERPNext under their own ERPNext login (`speaker_login:
sign-in`) matching their canonical email address.

## Preconditions

- The preconditions of
  `general/procedure/company-onboarding/service-connection` hold (platform
  operator session, or verified company administrator direct message).
- The company's ERPNext site is provisioned and reachable, serves Frappe's
  built-in MCP endpoint (MCP enabled in System Settings and OAuth metadata
  enabled in OAuth Settings), and holds ERPNext user accounts for the company's
  people under the canonical email addresses their messaging workspace shows.

## Steps

1. **Construct the site's MCP endpoint URL.**
   - For Instrukt-hosted ERPNext sites, use
     `https://<company>.erpnext.instrukt.ai/api/v2/mcp`, where `<company>` is
     the company's site key.
   - For self-hosted or custom-domain ERPNext sites, use
     `https://<site-fqdn>/api/v2/mcp`.
2. **Probe OAuth capabilities live.** Run `instrukt mcp discover` against the
   `/api/v2/mcp` URL per
   `general/procedure/company-onboarding/service-connection`. Each ERPNext site
   is its own OAuth issuer (`https://<site-fqdn>`):
   - **Dynamic Client Registration supported (Bucket A):** declare
     `speaker_login: sign-in` with no client entry.
   - **Dynamic Client Registration disabled (Bucket B):** declare a dedicated
     OAuth client for that site (platform operator only, via `sign_in.client` or
     a host client pinned to that site's exact `issuer`). Because each ERPNext
     site is its own issuer, each site's pre-registered client is scoped to that
     site alone rather than shared across companies.
   - **Issuer-return acceptance:** if `instrukt mcp discover` reports
     `iss_parameter_supported` absent, state the exposure to the operator or
     administrator and declare `sign_in.accept_return_without_issuer: true` only
     after they accept it (`general/policy/leadership`).
3. **Verify ingress, declare the server, and validate.** Run
   `instrukt mcp check-ingress`, apply the `mcp.<server>` declaration with
   `instrukt config patch` using `speaker_login: sign-in`, and validate with
   `instrukt config validate` per
   `general/procedure/company-onboarding/service-connection`.
4. **Record in company knowledge and prove per-person sign-in.** Record ERPNext
   and what the company uses it for in the company's knowledge documents per
   `general/procedure/company-onboarding/service-connection`, keeping site URLs,
   OAuth settings, and credentials out of the repository. Confirm the server
   appears in `instrukt mcp list`, then prove it through a person's first
   request (or an administrator's `instrukt mcp list-tools` in an admin direct
   message): the person completes their one-time ERPNext sign-in with the
   ERPNext account matching their canonical messaging workspace email, and
   ERPNext enforces their site roles on every tool call.

## Outputs

- The company's ERPNext site declared in `mcp` at
  `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (or
  `https://<site-fqdn>/api/v2/mcp`) with `speaker_login: sign-in`, validated and
  listed by `instrukt mcp list`.
- ERPNext usage recorded in the company's knowledge documents in a separate
  worktree.
- Per-person ERPNext sign-in and tool access proven, or reported as awaiting the
  person's first sign-in.

## Recovery

- **The `/api/v2/mcp` endpoint returns 404 Not Found.** MCP is not enabled on
  the site (`enable_mcp` in System Settings) or the site runs a Frappe version
  without the built-in MCP server. Report the gap to the site administrator
  before retrying discovery.
- **Discovery fails to locate OAuth metadata.** The site's OAuth Settings do not
  expose `/.well-known/oauth-protected-resource` or
  `/.well-known/oauth-authorization-server`. Have the site administrator enable
  OAuth metadata on the site and run `instrukt mcp discover` again.
- **A person's sign-in or tool call is refused with 401 or 403.** Confirm the
  person has an enabled ERPNext `User` under the exact canonical email address
  shown in their messaging workspace and holds a role allowed MCP access on that
  site. If they signed in under a different ERPNext account, end their sign-in
  (via sign-out in conversation or `instrukt mcp sign-out` per
  `general/procedure/company-onboarding/service-connection`) so their next
  request signs in under the matching email.

## See Also

- [general/procedure/company-onboarding/overview](../overview.md)
- [general/procedure/company-onboarding/service-connection](../service-connection.md)
- https://docs.frappe.io/framework
