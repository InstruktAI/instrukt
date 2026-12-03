---
description: Index of service-specific onboarding guides for connecting company services over MCP alongside `general/procedure/company-onboarding/service-connection`.
visibility: public
---

# Company Onboarding Service Guides — Procedure

## Required reads

- [general/procedure/company-onboarding/service-connection](../service-connection.md)

## Goal

Route an operator or verified company administrator from a named service to its
service-specific onboarding guide, keeping vendor endpoint conventions, OAuth
registration details, and one-time vendor administrator handoffs separate from
the generic flow in `general/procedure/company-onboarding/service-connection`
and separate from each company's own knowledge documents.

Across every service guide, each person connects under their own account
(`speaker_login: sign-in`) identified by their canonical email address — the
email address their messaging workspace shows for them.

## Preconditions

- You are connecting or repairing a company service under
  `general/procedure/company-onboarding/service-connection`, either as the
  platform operator or as the company's agent answering a verified administrator
  in a direct message.
- The service to connect has been named.

## Steps

1. **Select the matching service guide.** Check the index below. When a guide
   exists for the service, read it alongside
   `general/procedure/company-onboarding/service-connection` and apply its
   endpoint convention, OAuth client settings, and one-time vendor administrator
   handoffs during discovery, client registration, vendor approval, and proof.

   | Service | Guide | Covers |
   | --- | --- | --- |
   | ERPNext | `general/procedure/company-onboarding/services/erpnext` | Per-site `/api/v2/mcp` endpoint convention (`https://<company>.erpnext.instrukt.ai/api/v2/mcp`), live OAuth/DCR discovery, and per-person ERPNext sign-in |
   | Google Drive / Google Workspace | `general/procedure/company-onboarding/services/google-drive` | Shared host OAuth client AI-agent setting, Google Workspace Admin Console trusted Client ID approval, and per-person Google Workspace sign-in |

2. **Use the generic flow for unlisted services.** When no guide exists for a
   service, follow `general/procedure/company-onboarding/service-connection`
   directly using the Official MCP Registry, current vendor documentation, and
   `instrukt mcp discover`.
3. **Keep layer boundaries clean.** Vendor-specific connection mechanics live in
   these service guides; the generic discovery, ingress, patch, validation, and
   proof flow lives in
   `general/procedure/company-onboarding/service-connection`; each company's
   repository records only which services the company uses, what each is used
   for, and the company's own conventions (no endpoint URLs, client IDs, or
   secrets).

## Outputs

- The matching service guide selected and applied alongside
  `general/procedure/company-onboarding/service-connection`, or confirmation
  that the generic flow applies directly.

## Recovery

- **A service guide disagrees with live discovery or current vendor
  documentation.** Treat `instrukt mcp discover` and current vendor
  documentation as authoritative (`general/principle/grounding`), complete the
  connection from verified live metadata, and report the stale guide detail to
  the platform operator.

## See Also

- [general/procedure/company-onboarding/overview](../overview.md)
- [general/procedure/company-onboarding/services/erpnext](erpnext.md)
- [general/procedure/company-onboarding/services/google-drive](google-drive.md)
