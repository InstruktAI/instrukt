---
source_sha256: 0a1a83ee6de2d37da5d7abcad5e75f2a45a51191491de30f1f75053b205cbae1
model: claude-opus-5-6
---
- goal = route operator or verified company administrator from named service to vendor-specific guide, separate from generic flow and company knowledge documents.
- MUST internal staff connect under own accounts (`speaker_login: sign-in` by canonical messaging email, or least-privilege per-member `speaker_login: stored` when service lacks OAuth sign-in) with `allow_in_jail: false` (default); stranger-facing jailed help-desk procedures -> MUST declare separate dedicated read-only `mcp.<service>-helpdesk` with `allow_in_jail: true` and own read-only service credential so jailed turns never reach internal staff MCP servers.
- server only unattended work may read (such as Traccar) = declares company `login` and no `speaker_login` -> no conversation reaches it.
- preconditions = named service; connecting or repairing under [company/procedure/onboarding/service-connection](../service-connection.md) as platform operator | company agent answering verified administrator in direct message.

## Steps

1. MUST select matching guide when present, read alongside `company/procedure/onboarding/service-connection`; apply endpoint convention, OAuth client settings and one-time vendor administrator handoffs during discovery, client registration, vendor approval and proof.
- ERPNext = `company/procedure/onboarding/services/erpnext`: per-site `/api/v2/mcp` endpoint (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, per-person ERPNext sign-in, optional dedicated read-only `mcp.erpnext-helpdesk` (`allow_in_jail: true`).
- Google Workspace = `company/procedure/onboarding/services/google-workspace`: company's own Internal Google OAuth client and Cloud project, agreed Workspace MCP services enabled and declared, Workspace admin settings, per-person Google Workspace sign-in.
- Traccar = `company/procedure/onboarding/services/traccar`: automatic hours from phone locations on shared Traccar server: login limited to company's own phones and used by unattended work only, phone address per company, code per person in staff record, hours round, removal.
- WordPress / WooCommerce = `company/procedure/onboarding/services/wordpress`: WordPress 6.9+ native Abilities API and official `WordPress/mcp-adapter`, `/wp-json/mcp/*` page-cache bypass, separate internal (`mcp.wordpress`) and dedicated read-only help-desk (`mcp.wordpress-helpdesk`, `allow_in_jail: true`) accounts, server-side `_verified_customer_email` ownership scoping.
2. MUST for unlisted services follow `company/procedure/onboarding/service-connection` directly using Official MCP Registry, current vendor documentation and `instrukt mcp discover`.
3. MUST keep vendor-specific mechanics in guides; generic discovery, ingress, patch, validation and proof in `company/procedure/onboarding/service-connection`; company repository records only services used, purposes and company conventions, NEVER endpoint URLs, client IDs or secrets.

## Outputs

- output = matching guide selected and applied alongside generic flow | confirmation generic flow applies directly.

## Recovery

- MUST on guide disagreement treat `instrukt mcp discover` and current vendor documentation as authoritative (`general/principle/grounding`); complete connection from verified live metadata and report stale guide detail to platform operator.
