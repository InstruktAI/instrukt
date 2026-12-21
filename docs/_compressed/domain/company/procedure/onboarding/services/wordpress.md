---
source_sha256: c4aba5dd3243476e727b06d5be8e1823c1494db775d96eedb36ef0cc064fe8ed
model: gemini-4-neon
---
- MUST read company/procedure/onboarding/services/overview.
- goal = connect company WordPress/WooCommerce site in `mcp` via `company/procedure/onboarding/service-connection`, keeping internal staff separate from stranger-facing jailed help-desk via two dedicated least-privilege WordPress accounts and explicit `allow_in_jail` opt-in.
- Preconditions = service-connection preconditions (platform operator session | verified company admin DM; storing Application Passwords in `secrets.env` and declaring `speaker_login: stored` or company `login` = platform operator only); WordPress 6.9+ (native Abilities API) over HTTPS (required for Application Passwords); WordPress site admin available for plugins, cache bypass, accounts and Application Passwords.
## 1. Endpoint and cache bypass (site admin handoff)
- MUST give site admin prerequisites and wait confirmation before proof: WordPress 6.9+ active; official `WordPress/mcp-adapter` (`https://github.com/WordPress/mcp-adapter`) installed/activated bridging native Abilities API to Streamable HTTP MCP; default server (`https://<site-fqdn>/wp-json/mcp/mcp-adapter-default-server`) exposes generic discovery/execution meta-tools suited to internal staff (`mcp.wordpress`), whereas jailed help-desk use (`mcp.wordpress-helpdesk`) registers a dedicated custom `mcp-adapter` server (e.g. `/wp-json/mcp/<helpdesk-server>`) exposing each read-only help-desk ability as a direct MCP tool rather than generic `execute-ability` so `jail.tools` allowlists individual tools by name and proxy top-level `_verified_customer_email` injection reaches each customer-scoped ability's input directly; full-page caching and edge buffering bypassed on `/wp-json/mcp/*` (Cloudflare, CDN/WAF, host cache, cache plugins) so `POST`/`GET`/`DELETE` and `Authorization` reach WordPress uncached and unmodified; return trigger = admin confirms plugin active, cache bypass in place and exact HTTPS URL.
## 2. Separate least-privilege accounts (site admin handoff)
- NEVER share one WordPress admin/staff account between internal agents and jailed help-desk turns.
- internal staff (`mcp.wordpress`) = least-privilege WordPress user accounts (per-member under `speaker_login: stored` + `members.<member>.credentials`, optional least-privilege staff service user for unattended routines) with Application Passwords.
- dedicated read-only help-desk (`mcp.wordpress-helpdesk`, when jailed public help desk used) = separate dedicated WordPress user with strictly read-only help-desk capabilities (zero write, order-modification, user-management or admin capabilities) and Application Password.
- return trigger = site admin delivers each username and Application Password to platform operator via protected channel (NEVER chat logs or committed files).
## 3. Customer-facing Abilities contract (when declaring `mcp.wordpress-helpdesk`)
- MUST confirm every ability exposed to read-only help-desk user obeys:
  - public catalog/FAQ abilities (product search, schedules, pricing, FAQs) = no customer identity, public data only.
  - customer-scoped read-only abilities (order, booking, ticket, subscription lookup) = MUST require proxy-injected `_verified_customer_email`, filter strictly by that email server-side, NEVER accept arbitrary order/booking/customer ID without server-side ownership verification against `_verified_customer_email`, and expose zero write/admin actions.
## 4. Store credentials and declare servers (platform operator)
- MUST encode each Application Password as `Basic <base64(username:application-password)>` in company gitignored `secrets.env` via `instrukt secrets set <NAME> --company <name>`.
- MUST declare in `company.yaml` in separate worktree per `company/procedure/onboarding/service-connection`:
  - `mcp.wordpress`: `speaker_login: stored`, `credential: wordpress` (optional `login` for unattended internal routines), `allow_in_jail` omitted (`false`).
  - `mcp.wordpress-helpdesk` (when jailed help desk used): dedicated read-only direct-tool server URL with `login: ${WORDPRESS_HELPDESK_LOGIN}` and `allow_in_jail: true`.
- MUST validate via `instrukt config validate --company <name>`.
## 5. Proof and company knowledge
- MUST prove via `instrukt mcp list --company <name>` and `instrukt mcp list-tools --company <name> wordpress-helpdesk` (and verify staff `wordpress` access under a staff credential) confirming uncached least-privilege tool sets.
- MUST record WordPress/WooCommerce usage and help-desk read-only tools in company knowledge documents in separate worktree (omitting URLs, usernames, secrets) per `company/procedure/onboarding/service-connection`.
## Outputs
- WordPress 6.9+ with `WordPress/mcp-adapter` and `/wp-json/mcp/*` uncached; validated `mcp.wordpress` (`allow_in_jail: false`); when help desk enabled, separate `mcp.wordpress-helpdesk` (`allow_in_jail: true`), read-only Application Password in `secrets.env`, verified `_verified_customer_email` server-side scoping; tool discovery proven and usage recorded in company knowledge.
## Recovery
- 404 on `/wp-json/mcp/...` -> confirm WordPress 6.9+, `WordPress/mcp-adapter` active and pretty permalinks; site admin verifies exact route.
- 401 or stripped headers -> confirm HTTPS, Application Passwords enabled (not blocked by security plugin), `Authorization` forwarded to PHP (e.g. `CGIPassAuth On`) and `/wp-json/mcp/*` uncached.
- stale tool list or missing abilities -> confirm `/wp-json/mcp/*` uncached and abilities have public MCP discovery metadata and pass dedicated user `permission_callback`.
- jailed turn refuses `mcp wordpress/...` or `mcp wordpress-helpdesk/...`, or customer-scoped abilities miss `_verified_customer_email` -> keep `mcp.wordpress` at `allow_in_jail: false`, point jailed procedures only at `mcp.wordpress-helpdesk` (`allow_in_jail: true`) backed by a dedicated custom direct-tool `mcp-adapter` server (not meta-tool `mcp-adapter-default-server`) with exact read-only tool names in `jail.tools`.
