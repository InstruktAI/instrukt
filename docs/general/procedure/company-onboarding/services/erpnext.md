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

1. **Form the site's MCP endpoint URL.**
   - Instrukt-hosted ERPNext sites:
     `https://<company>.erpnext.instrukt.ai/api/v2/mcp`, where `<company>` is
     the company's site key.
   - Self-hosted or custom-domain ERPNext sites:
     `https://<site-fqdn>/api/v2/mcp`.
2. **Apply per-site issuer scope during generic connection.** Each ERPNext site
   acts as its own OAuth authorization server (`https://<site-fqdn>`): any
   pre-registered OAuth client used when Dynamic Client Registration is disabled
   is scoped to that single site rather than shared across companies. Run
   discovery (`instrukt mcp discover`), ingress verification, `speaker_login:
   sign-in` declaration, validation, company-knowledge recording, and proof
   through `general/procedure/company-onboarding/service-connection`.
3. **Verify per-person role enforcement on proof.** During proof under
   `general/procedure/company-onboarding/service-connection`, each person signs
   in with the ERPNext user account matching their canonical messaging workspace
   email; the site's MCP server executes every tool call under that user's
   ERPNext roles and permissions.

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
