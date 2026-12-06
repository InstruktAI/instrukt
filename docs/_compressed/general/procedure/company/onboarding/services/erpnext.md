---
source_sha256: a3b965187fdbe44e35341b30eaf706355564c84135eba1ec140b7ac42bfb655e
model: gemini-4-neon
---
- MUST read general/procedure/company/onboarding/services/overview.
- MUST connect company ERPNext in `mcp` via `general/procedure/company/onboarding/service-connection`, every person using own canonical-email ERPNext login (`speaker_login: sign-in`).
- Preconditions = service-connection preconditions (platform operator session | verified company administrator direct message); Frappe v16+ with `System Settings > AI Agents > Enable MCP`, OAuth discovery in `OAuth Settings` (`Show Auth Server Metadata`, `Show Protected Resource Metadata`); enabled ERPNext accounts matching messaging workspace canonical emails.
## 1. Endpoint
- MUST use built-in Streamable HTTP `/api/v2/mcp`: Instrukt-hosted `https://<company>.erpnext.instrukt.ai/api/v2/mcp` (<company> = company site key); self-hosted/custom domain `https://<site-fqdn>/api/v2/mcp`.
## 2. Connection
- site = own OAuth authorization server (`https://<site-fqdn>`); pre-registered OAuth client when `Enable Dynamic Client Registration` disabled = site-only, never cross-company.
- MUST run discovery (`instrukt mcp discover`), ingress verification, `speaker_login: sign-in` declaration, validation, company-knowledge recording and proof via `general/procedure/company/onboarding/service-connection`.
## 3. Proof
- MUST have each person sign in during service-connection proof with ERPNext account matching canonical workspace email -- MCP applies that user's ERPNext permissions every tool call.
## Outputs
- MUST deliver validated `mcp` declaration at above URL with `speaker_login: sign-in`, listed by `instrukt mcp list`; usage recorded in company knowledge in separate worktree; per-person sign-in/tool access proven | reported awaiting first sign-in.
## Recovery
- MUST on `/api/v2/mcp` 404 Not Found report disabled MCP (`System Settings > AI Agents > Enable MCP`) | Frappe <v16 gap to site administrator before retry.
- MUST on missing OAuth metadata have site administrator enable RFC 9728 / RFC 8414 metadata in `OAuth Settings` (`Show Protected Resource Metadata` / `Show Auth Server Metadata`), rerun `instrukt mcp discover`.
- MUST on sign-in/tool 401 | 403 confirm enabled ERPNext `User` with exact canonical messaging email and required site permissions; wrong account -> end sign-in via `general/procedure/company/onboarding/service-connection` (`instrukt mcp sign-out`) so next request signs in matching email.
