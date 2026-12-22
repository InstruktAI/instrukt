---
source_sha256: 2909a440768f56a234ff0154d8faaed2dfb2043b4740e57e34928abd508e9cb2
model: gemini-4-neon
---
- MUST read company/procedure/onboarding/services/overview.
- MUST connect company ERPNext in `mcp` via `company/procedure/onboarding/service-connection`, every person using own canonical-email ERPNext login (`speaker_login: sign-in`).
- Preconditions = service-connection preconditions (platform operator session | verified company administrator direct message); Frappe v16+ with `System Settings > AI Agents > Enable MCP`, OAuth discovery in `OAuth Settings` (`Show Auth Server Metadata`, `Show Protected Resource Metadata`); enabled ERPNext accounts matching messaging workspace canonical emails.
## 1. Endpoint
- MUST use built-in Streamable HTTP `/api/v2/mcp`: Instrukt-hosted `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (<company> = company site key); self-hosted/custom domain `https://<site-fqdn>/api/v2/mcp`.
## 2. Connection (platform operator)
- site = own OAuth authorization server (`https://<site-fqdn>`); pre-registered OAuth client when `Enable Dynamic Client Registration` disabled = site-only, never cross-company.
- Frappe v16 omits `jwks_uri` (`instrukt mcp discover` reports `openid_provider: false`) and `scopes_supported`, and `openid_profile` requires `openid` scope; declaring `sign_in.identity` = platform-operator only (`company/procedure/onboarding/service-connection`).
- MUST have platform operator declare `mcp.erpnext` at `https://<site-fqdn>/api/v2/mcp` with `speaker_login: sign-in`, `sign_in.scopes: [all, openid]` and `sign_in.identity` (`url: https://<site-fqdn>/api/method/frappe.integrations.oauth2.openid_profile`, `email_field: email`).
- MUST run discovery (`instrukt mcp discover`), ingress verification, declaration, validation, company-knowledge recording and proof via `company/procedure/onboarding/service-connection`.
## 3. Proof
- MUST have each person sign in during service-connection proof with ERPNext account matching canonical workspace email -- MCP applies that user's ERPNext permissions every tool call.
## 4. Offer routines
- MUST once ERPNext declared and proven (or ready for first sign-in) query `instrukt docs index --areas procedure --domain erpnext` to discover delivered ERPNext routines and advisory `default_schedule` / `default_catch_up` or `default_subscriptions` defaults; present ready-to-enable out-of-the-box routines in plain business words with safe default cadences or event triggers, state clearly unattended automated ERPNext routines require company-scoped ERPNext service credential rather than per-person browser sign-in (`speaker_login: sign-in`), and enable only routines operator or verified company admin chooses via `instrukt config patch --company <name>` (pointing `procedures.<key>.procedure` directly at `erpnext/procedure/...` out of box or layering `visibility: local` override under `docs/project/procedure/` when tailored rules wanted) committed via `company/procedure/onboarding/service-connection` worktree flow.
## 5. Dedicated read-only help-desk entry (optional, platform operator)
- MUST keep internal `mcp.erpnext` at `allow_in_jail: false` (default) so jailed stranger-facing turns never reach staff permissions.
- when jailed help-desk procedure needs read-only ERPNext lookups:
  - site administrator handoff -> create dedicated read-only ERPNext user with minimum help-desk read permissions only (zero write/staff-admin) and deliver API key/secret via protected channel (return trigger = credential delivered to platform operator).
  - MUST store `token <api_key>:<api_secret>` in company `secrets.env` via `instrukt secrets set ERPNEXT_HELPDESK_LOGIN --company <name>` and declare separate `mcp.erpnext-helpdesk` in `company.yaml` with `login: ${ERPNEXT_HELPDESK_LOGIN}` and `allow_in_jail: true`.
  - MUST confirm customer-scoped read-only tools require guest-injected `_verified_customer_email` and filter strictly by that email server-side before exposing in jailed procedure `jail.tools`.
## Outputs
- MUST deliver validated `mcp` declaration at above URL with `speaker_login: sign-in`, `sign_in.scopes: [all, openid]` and `sign_in.identity` (`/api/method/frappe.integrations.oauth2.openid_profile`, `email_field: email`), listed by `instrukt mcp list`; usage recorded in company knowledge in separate worktree; per-person sign-in/tool access proven | reported awaiting first sign-in; ready-to-enable ERPNext routines offered from `instrukt docs index --areas procedure --domain erpnext`, with any admin-chosen routines enabled in committed `company.yaml` `procedures.<key>`; when jailed customer-facing lookups enabled, separate read-only `mcp.erpnext-helpdesk` with `allow_in_jail: true` and dedicated read-only `login` while internal `mcp.erpnext` stays `allow_in_jail: false`.
## Recovery
- MUST on `/api/v2/mcp` 404 Not Found report disabled MCP (`System Settings > AI Agents > Enable MCP`) | Frappe <v16 gap to site administrator before retry.
- MUST on missing OAuth metadata have site administrator enable RFC 9728 / RFC 8414 metadata in `OAuth Settings` (`Show Protected Resource Metadata` / `Show Auth Server Metadata`), rerun `instrukt mcp discover`.
- MUST on sign-in/tool 401 | 403 (incl. `identity request returned HTTP 401`) confirm `company.yaml` declares `sign_in.scopes: [all, openid]` and `sign_in.identity` (`https://<site-fqdn>/api/method/frappe.integrations.oauth2.openid_profile`, `email_field: email`) -- updating `sign_in.scopes` automatically retires and re-registers any cached dynamic OAuth client on next sign-in; confirm enabled ERPNext `User` with exact canonical messaging email and required site permissions; wrong account -> end sign-in via `company/procedure/onboarding/service-connection` (`instrukt mcp sign-out`) so next request signs in matching email.
