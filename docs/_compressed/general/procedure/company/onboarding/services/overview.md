---
source_sha256: dc384b43f5c4fbb1fcd965ea62b00f7ba315818cbd801ef86654ae8d1640bdb6
model: gemini-4-neon
---
- goal = route operator or verified company administrator from named service to vendor-specific guide, separate from generic flow and company knowledge documents.
- MUST each person connect under own account (`speaker_login: sign-in`) identified by canonical email (messaging workspace email).
- preconditions = named service; connecting or repairing under [general/procedure/company/onboarding/service-connection](../service-connection.md) as platform operator | company agent answering verified administrator in direct message.

## Steps

1. MUST select matching guide when present, read alongside `general/procedure/company/onboarding/service-connection`; apply endpoint convention, OAuth client settings and one-time vendor administrator handoffs during discovery, client registration, vendor approval and proof.
- ERPNext = `general/procedure/company/onboarding/services/erpnext`: per-site `/api/v2/mcp` endpoint (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, per-person ERPNext sign-in.
- Google Drive / Google Workspace = `general/procedure/company/onboarding/services/google-drive`: shared host OAuth client AI-agent setting, Google Workspace Admin Console trusted Client ID approval, per-person Google Workspace sign-in.
2. MUST for unlisted services follow `general/procedure/company/onboarding/service-connection` directly using Official MCP Registry, current vendor documentation and `instrukt mcp discover`.
3. MUST keep vendor-specific mechanics in guides; generic discovery, ingress, patch, validation and proof in `general/procedure/company/onboarding/service-connection`; company repository records only services used, purposes and company conventions, NEVER endpoint URLs, client IDs or secrets.

## Outputs

- output = matching guide selected and applied alongside generic flow | confirmation generic flow applies directly.

## Recovery

- MUST on guide disagreement treat `instrukt mcp discover` and current vendor documentation as authoritative (`general/principle/grounding`); complete connection from verified live metadata and report stale guide detail to platform operator.
