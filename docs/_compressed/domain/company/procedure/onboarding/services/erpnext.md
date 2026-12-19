---
source_sha256: ad8a1ef6512b7465659249a29e0c72657d2a53398819a80ba4fdbee8c8adf4ed
model: gemini-4-neon
---
- MUST read company/procedure/onboarding/services/overview.
- MUST connect company ERPNext in `mcp` via `company/procedure/onboarding/service-connection`, every person using own canonical-email ERPNext login (`speaker_login: sign-in`).
- Preconditions = service-connection preconditions (platform operator session | verified company administrator direct message); Frappe v16+ with `System Settings > AI Agents > Enable MCP`, OAuth discovery in `OAuth Settings` (`Show Auth Server Metadata`, `Show Protected Resource Metadata`); enabled ERPNext accounts matching messaging workspace canonical emails.
## 1. Endpoint
- MUST use built-in Streamable HTTP `/api/v2/mcp`: Instrukt-hosted `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (<company> = company site key); self-hosted/custom domain `https://<site-fqdn>/api/v2/mcp`.
## 2. Connection
- site = own OAuth authorization server (`https://<site-fqdn>`); pre-registered OAuth client when `Enable Dynamic Client Registration` disabled = site-only, never cross-company.
- MUST run discovery (`instrukt mcp discover`), ingress verification, `speaker_login: sign-in` declaration, validation, company-knowledge recording and proof via `company/procedure/onboarding/service-connection`.
## 3. Proof
- MUST have each person sign in during service-connection proof with ERPNext account matching canonical workspace email -- MCP applies that user's ERPNext permissions every tool call.
## 4. Offer routines
- MUST once ERPNext declared and proven (or ready for first sign-in) query `instrukt docs index --areas procedure --domain erpnext` to discover delivered ERPNext routines and advisory `default_schedule` / `default_catch_up` or `default_subscriptions` defaults; present ready-to-enable out-of-the-box routines in plain business words with safe default cadences or event triggers, state clearly unattended automated ERPNext routines require company-scoped ERPNext service credential rather than per-person browser sign-in (`speaker_login: sign-in`), and enable only routines operator or verified company admin chooses via `instrukt config patch --company <name>` (pointing `procedures.<key>.procedure` directly at `erpnext/procedure/...` out of box or layering `visibility: local` override under `docs/project/procedure/` when tailored rules wanted) committed via `company/procedure/onboarding/service-connection` worktree flow.
## Outputs
- MUST deliver validated `mcp` declaration at above URL with `speaker_login: sign-in`, listed by `instrukt mcp list`; usage recorded in company knowledge in separate worktree; per-person sign-in/tool access proven | reported awaiting first sign-in; ready-to-enable ERPNext routines offered from `instrukt docs index --areas procedure --domain erpnext`, with any admin-chosen routines enabled in committed `company.yaml` `procedures.<key>`.
## Recovery
- MUST on `/api/v2/mcp` 404 Not Found report disabled MCP (`System Settings > AI Agents > Enable MCP`) | Frappe <v16 gap to site administrator before retry.
- MUST on missing OAuth metadata have site administrator enable RFC 9728 / RFC 8414 metadata in `OAuth Settings` (`Show Protected Resource Metadata` / `Show Auth Server Metadata`), rerun `instrukt mcp discover`.
- MUST on sign-in/tool 401 | 403 confirm enabled ERPNext `User` with exact canonical messaging email and required site permissions; wrong account -> end sign-in via `company/procedure/onboarding/service-connection` (`instrukt mcp sign-out`) so next request signs in matching email.
