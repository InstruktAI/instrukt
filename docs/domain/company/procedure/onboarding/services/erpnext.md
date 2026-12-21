---
description: Connect a company's ERPNext site over MCP — `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, and per-person canonical-email sign-in.
visibility: local
---

# ERPNext Service Onboarding — Procedure

## Required reads

- [company/procedure/onboarding/services/overview](overview.md)

## Goal

Connect a company's ERPNext site into the company's `mcp` declarations through
`company/procedure/onboarding/service-connection` so every person in the
company operates ERPNext under their own ERPNext login (`speaker_login:
sign-in`) matching their canonical email address.

## Preconditions

- The preconditions of
  `company/procedure/onboarding/service-connection` hold (platform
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
<!-- planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
2. **Apply per-site issuer scope during generic connection.** Each Frappe site
   acts as its own OAuth authorization server (`https://<site-fqdn>`, per
   [Frappe's OAuth2 documentation](https://docs.frappe.io/framework/oauth2)):
   any pre-registered OAuth client used when `Enable Dynamic Client
   Registration` is disabled is scoped to that single site rather than shared
   across companies. Run discovery (`instrukt mcp discover`), ingress
   verification, `speaker_login: sign-in` declaration, validation,
   company-knowledge recording, and proof through
   `company/procedure/onboarding/service-connection`.
<!-- change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
2. **Declare per-site `speaker_login: sign-in` with Frappe's required scopes
   and identity endpoint (platform operator).** Each Frappe site acts as its
   own OAuth authorization server (`https://<site-fqdn>`, per [Frappe's OAuth2
   documentation](https://docs.frappe.io/framework/oauth2)): any pre-registered
   OAuth client used when `Enable Dynamic Client Registration` is disabled is
   scoped to that single site rather than shared across companies. Frappe v16
   omits `jwks_uri` (`instrukt mcp discover` reports `openid_provider: false`)
   and `scopes_supported`, and its `openid_profile` endpoint requires the
   `openid` scope. Because declaring `sign_in.identity` is platform-operator
   only (`company/procedure/onboarding/service-connection`), the platform
   operator declares the ERPNext entry with `speaker_login: sign-in`,
   `sign_in.scopes: [all, openid]`, and `sign_in.identity` (`url:
   https://<site-fqdn>/api/method/frappe.integrations.oauth2.openid_profile`,
   `email_field: email`):

   ```yaml
   mcp:
     erpnext:
       url: https://<site-fqdn>/api/v2/mcp
       description: Operate the company's ERPNext records
       speaker_login: sign-in
       sign_in:
         scopes: [all, openid]
         identity:
           url: https://<site-fqdn>/api/method/frappe.integrations.oauth2.openid_profile
           email_field: email
   ```

   Run discovery (`instrukt mcp discover`), ingress verification, declaration,
   validation, company-knowledge recording, and proof through
   `company/procedure/onboarding/service-connection`.
<!-- /planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
3. **Verify per-person role enforcement on proof.** During proof under
   `company/procedure/onboarding/service-connection`, each person signs
   in with the ERPNext user account matching their canonical messaging workspace
   email; the site's MCP server applies that user's ERPNext permissions on every
   tool call ([Frappe's MCP
   guide](https://docs.frappe.io/framework/guides-integration/mcp)).
4. **Offer ready-to-enable ERPNext routines.** Once the ERPNext connection is
   declared and proven (or ready for first sign-in), query
   `instrukt docs index --areas procedure --domain erpnext` to discover
   delivered ERPNext routines and any advisory `default_schedule` /
   `default_catch_up` or `default_subscriptions` defaults. Present the
   ready-to-enable out-of-the-box routines in plain business words with their
   safe default cadences or event triggers, state clearly that unattended
   automated ERPNext routines require a company-scoped ERPNext service
   credential rather than per-person browser sign-in (`speaker_login: sign-in`),
   and enable only the routines the operator or verified company administrator
   chooses via `instrukt config patch --company <name>` (pointing
   `procedures.<key>.procedure` directly at the `erpnext/procedure/...` ID out
   of the box, or layering a `visibility: local` override under
   `docs/project/procedure/` when the company wants tailored rules) committed
   through `company/procedure/onboarding/service-connection`'s worktree flow.
5. **Declare a separate read-only help-desk entry when jailed procedures need
   ERPNext data (optional, platform operator).** Keep the internal staff
   `mcp.erpnext` entry at `allow_in_jail: false` (omitted by default) so
   jailed stranger-facing turns can never reach staff permissions. When a
   company's jailed help-desk procedure needs read-only customer or catalog
   lookups from ERPNext:
   - Have the ERPNext site administrator create a dedicated read-only ERPNext
     user holding strictly the minimum read permissions required for
     customer-facing help-desk queries (zero write or staff-admin permissions)
     and supply its API key/secret through a protected channel (return
     trigger: credential delivered to the platform operator).
   - Store the header value (`token <api_key>:<api_secret>`) in the company
     home's `secrets.env` via
     `instrukt secrets set ERPNEXT_HELPDESK_LOGIN --company <name>`, and
     declare a separate `mcp.erpnext-helpdesk` entry in `company.yaml` with
     `login: ${ERPNEXT_HELPDESK_LOGIN}` and `allow_in_jail: true`.
   - Confirm that customer-scoped read-only tools served through that endpoint
     require `_verified_customer_email` injected by instrukt's guest command
     proxy and filter strictly by that email server-side before exposing them
     in a jailed procedure's `jail.tools`.

## Outputs

<!-- planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
- The company's ERPNext site declared in `mcp` at
  `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (or
  `https://<site-fqdn>/api/v2/mcp`) with `speaker_login: sign-in`, validated and
  listed by `instrukt mcp list`.
<!-- change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
- The company's ERPNext site declared in `mcp` at
  `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (or
  `https://<site-fqdn>/api/v2/mcp`) with `speaker_login: sign-in`,
  `sign_in.scopes: [all, openid]`, and `sign_in.identity` pointing to
  `/api/method/frappe.integrations.oauth2.openid_profile`
  (`email_field: email`), validated and listed by `instrukt mcp list`.
<!-- /planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
- ERPNext usage recorded in the company's knowledge documents in a separate
  worktree.
- Per-person ERPNext sign-in and tool access proven, or reported as awaiting the
  person's first sign-in.
- Ready-to-enable ERPNext routines offered from `instrukt docs index --areas
  procedure --domain erpnext`, with any administrator-chosen routines enabled
  in committed `company.yaml` `procedures.<key>`.
- When jailed customer-facing lookups are enabled, a separate read-only
  `mcp.erpnext-helpdesk` entry declared with `allow_in_jail: true` and its own
  read-only `login` secret, while internal `mcp.erpnext` remains
  `allow_in_jail: false`.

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
<!-- planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
- **A person's sign-in or tool call is refused with 401 or 403.** Confirm the
  person holds an enabled ERPNext `User` under the exact canonical email address
  shown in their messaging workspace with permissions required on that site
  ([Frappe's MCP
  guide](https://docs.frappe.io/framework/guides-integration/mcp)). If they
  signed in under a different ERPNext account, end their sign-in per
  `company/procedure/onboarding/service-connection`
  (`instrukt mcp sign-out`) so their next request signs in under the matching
  email.
<!-- change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->
- **A person's sign-in or tool call is refused with 401 or 403.** When sign-in
  fails at the identity check (`identity request returned HTTP 401`), confirm
  `company.yaml` declares `sign_in.scopes: [all, openid]` and
  `sign_in.identity` pointing to
  `https://<site-fqdn>/api/method/frappe.integrations.oauth2.openid_profile`
  (`email_field: email`) — updating `sign_in.scopes` automatically retires and
  re-registers any cached dynamic OAuth client on the next sign-in. Also confirm
  the person holds an enabled ERPNext `User` under the exact canonical email
  address shown in their messaging workspace with permissions required on that
  site ([Frappe's MCP
  guide](https://docs.frappe.io/framework/guides-integration/mcp)). If they
  signed in under a different ERPNext account, end their sign-in per
  `company/procedure/onboarding/service-connection`
  (`instrukt mcp sign-out`) so their next request signs in under the matching
  email.
<!-- /planned-change:fix-mcp-dcr-omits-scopes-and-erpnext-signin-guide -->

## See Also

- [company/procedure/onboarding/overview](../overview.md)
- [company/procedure/onboarding/service-connection](../service-connection.md)
- https://docs.frappe.io/framework/guides-integration/mcp
- https://docs.frappe.io/framework/oauth2
