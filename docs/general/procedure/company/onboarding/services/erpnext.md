---
description: Connect a company's ERPNext site over MCP — `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, and per-person canonical-email sign-in.
visibility: public
---

# ERPNext Service Onboarding — Procedure

## Required reads

- [general/procedure/company/onboarding/services/overview](overview.md)

## Goal

Connect a company's ERPNext site into the company's `mcp` declarations through
`general/procedure/company/onboarding/service-connection` so every person in the
company operates ERPNext under their own ERPNext login (`speaker_login:
sign-in`) matching their canonical email address.

## Preconditions

- The preconditions of
  `general/procedure/company/onboarding/service-connection` hold (platform
  operator session, or verified company administrator direct message).
- The company's ERPNext site runs Frappe v16 or later with the built-in MCP
  server enabled (`System Settings > AI Agents > Enable MCP`, per [Frappe's MCP
  guide](https://docs.frappe.io/framework/guides-integration/mcp)) and OAuth
  metadata discovery enabled in `OAuth Settings` (`Show Auth Server Metadata`
  and `Show Protected Resource Metadata`, per [Frappe's OAuth2
  documentation](https://docs.frappe.io/framework/oauth2)).
- The company's people hold enabled ERPNext user accounts under the canonical
  email addresses their messaging workspace shows.

## Steps

1. **Form the site's MCP endpoint URL.** Frappe serves its built-in Streamable
   HTTP MCP server at `/api/v2/mcp` ([Frappe's MCP
   guide](https://docs.frappe.io/framework/guides-integration/mcp)):
   - Instrukt-hosted ERPNext sites:
     `https://<company>.erpnext.instrukt.ai/api/v2/mcp`, where `<company>` is
     the company's site key.
   - Self-hosted or custom-domain ERPNext sites:
     `https://<site-fqdn>/api/v2/mcp`.
2. **Apply per-site issuer scope during generic connection.** Each Frappe site
   acts as its own OAuth authorization server (`https://<site-fqdn>`, per
   [Frappe's OAuth2 documentation](https://docs.frappe.io/framework/oauth2)):
   any pre-registered OAuth client used when `Enable Dynamic Client
   Registration` is disabled is scoped to that single site rather than shared
   across companies. Run discovery (`instrukt mcp discover`), ingress
   verification, `speaker_login: sign-in` declaration, validation,
   company-knowledge recording, and proof through
   `general/procedure/company/onboarding/service-connection`.
3. **Verify per-person role enforcement on proof.** During proof under
   `general/procedure/company/onboarding/service-connection`, each person signs
   in with the ERPNext user account matching their canonical messaging workspace
   email; the site's MCP server applies that user's ERPNext permissions on every
   tool call ([Frappe's MCP
   guide](https://docs.frappe.io/framework/guides-integration/mcp)).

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

- **The `/api/v2/mcp` endpoint returns 404 Not Found.** MCP is disabled on the
  site (`System Settings > AI Agents > Enable MCP`) or the site runs a Frappe
  version earlier than v16 ([Frappe's MCP
  guide](https://docs.frappe.io/framework/guides-integration/mcp)). Report the
  gap to the site administrator before retrying discovery.
- **Discovery fails to locate OAuth metadata.** The site's `OAuth Settings` do
  not expose RFC 9728 / RFC 8414 metadata (`Show Protected Resource Metadata` /
  `Show Auth Server Metadata`, per [Frappe's OAuth2
  documentation](https://docs.frappe.io/framework/oauth2)). Have the site
  administrator enable them and run `instrukt mcp discover` again.
- **A person's sign-in or tool call is refused with 401 or 403.** Confirm the
  person holds an enabled ERPNext `User` under the exact canonical email address
  shown in their messaging workspace with permissions required on that site
  ([Frappe's MCP
  guide](https://docs.frappe.io/framework/guides-integration/mcp)). If they
  signed in under a different ERPNext account, end their sign-in per
  `general/procedure/company/onboarding/service-connection`
  (`instrukt mcp sign-out`) so their next request signs in under the matching
  email.

## See Also

- [general/procedure/company/onboarding/overview](../overview.md)
- [general/procedure/company/onboarding/service-connection](../service-connection.md)
- https://docs.frappe.io/framework/guides-integration/mcp
- https://docs.frappe.io/framework/oauth2
