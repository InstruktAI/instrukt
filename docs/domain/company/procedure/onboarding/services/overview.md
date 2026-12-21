---
description: Index of service-specific onboarding guides for connecting company services over MCP alongside `company/procedure/onboarding/service-connection`.
visibility: local
---

# Company Onboarding Service Guides — Procedure

## Required reads

- [company/procedure/onboarding/service-connection](../service-connection.md)

## Goal

Route an operator or verified company administrator from a named service to its
service-specific onboarding guide, keeping vendor endpoint conventions, OAuth
registration details, and one-time vendor administrator handoffs separate from
the generic flow in `company/procedure/onboarding/service-connection`
and separate from each company's own knowledge documents.

<!-- planned-change:jailed-mcp-server-opt-in -->
Across every service guide, each person connects under their own account
(`speaker_login: sign-in`) identified by their canonical email address — the
email address their messaging workspace shows for them.
<!-- change:jailed-mcp-server-opt-in -->
Across every service guide, internal staff connect under their own accounts
(`speaker_login: sign-in` identified by canonical messaging email, or
least-privilege per-member `speaker_login: stored` where a service lacks OAuth
sign-in) with `allow_in_jail: false` (the default). When a service also feeds
stranger-facing jailed help-desk procedures, declare a separate dedicated
read-only `mcp.<service>-helpdesk` entry with `allow_in_jail: true` and its
own read-only service credential so jailed turns never reach internal staff
MCP servers.
<!-- /planned-change:jailed-mcp-server-opt-in -->

## Preconditions

- You are connecting or repairing a company service under
  `company/procedure/onboarding/service-connection`, either as the
  platform operator or as the company's agent answering a verified administrator
  in a direct message.
- The service to connect has been named.

## Steps

1. **Select the matching service guide.** Check the index below. When a guide
   exists for the service, read it alongside
   `company/procedure/onboarding/service-connection` and apply its
   endpoint convention, OAuth client settings, and one-time vendor administrator
   handoffs during discovery, client registration, vendor approval, and proof.

<!-- planned-change:jailed-mcp-server-opt-in -->
   | Service | Guide | Covers |
   | --- | --- | --- |
   | ERPNext | `company/procedure/onboarding/services/erpnext` | Per-site `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, and per-person ERPNext sign-in |
   | Google Workspace | `company/procedure/onboarding/services/google-workspace` | The company's own Internal Google OAuth client and Cloud project, the agreed Workspace MCP services enabled and declared, Workspace admin settings, and per-person Google Workspace sign-in |
<!-- change:jailed-mcp-server-opt-in -->
   | Service | Guide | Covers |
   | --- | --- | --- |
   | ERPNext | `company/procedure/onboarding/services/erpnext` | Per-site `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, per-person ERPNext sign-in, and optional dedicated read-only `mcp.erpnext-helpdesk` (`allow_in_jail: true`) |
   | Google Workspace | `company/procedure/onboarding/services/google-workspace` | The company's own Internal Google OAuth client and Cloud project, the agreed Workspace MCP services enabled and declared, Workspace admin settings, and per-person Google Workspace sign-in |
   | WordPress / WooCommerce | `company/procedure/onboarding/services/wordpress` | WordPress 6.9+ native Abilities API and official `WordPress/mcp-adapter`, `/wp-json/mcp/*` page-cache bypass, separate internal (`mcp.wordpress`) and dedicated read-only help-desk (`mcp.wordpress-helpdesk`, `allow_in_jail: true`) accounts, and server-side `_verified_customer_email` ownership scoping |
<!-- /planned-change:jailed-mcp-server-opt-in -->

2. **Use the generic flow for unlisted services.** When no guide exists for a
   service, follow `company/procedure/onboarding/service-connection`
   directly using the Official MCP Registry, current vendor documentation, and
   `instrukt mcp discover`.
3. **Keep layer boundaries clean.** Vendor-specific connection mechanics live in
   these service guides; the generic discovery, ingress, patch, validation, and
   proof flow lives in
   `company/procedure/onboarding/service-connection`; each company's
   repository records only which services the company uses, what each is used
   for, and the company's own conventions (no endpoint URLs, client IDs, or
   secrets).

## Outputs

- The matching service guide selected and applied alongside
  `company/procedure/onboarding/service-connection`, or confirmation
  that the generic flow applies directly.

## Recovery

- **A service guide disagrees with live discovery or current vendor
  documentation.** Treat `instrukt mcp discover` and current vendor
  documentation as authoritative (`general/principle/grounding`), complete the
  connection from verified live metadata, and report the stale guide detail to
  the platform operator.

## See Also

- [company/procedure/onboarding/overview](../overview.md)
- [company/procedure/onboarding/services/erpnext](erpnext.md)
- [company/procedure/onboarding/services/google-workspace](google-workspace.md)
<!-- planned:jailed-mcp-server-opt-in -->
- [company/procedure/onboarding/services/wordpress](wordpress.md)
<!-- /planned:jailed-mcp-server-opt-in -->
