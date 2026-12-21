---
description: "Connect a company's WordPress or WooCommerce site over MCP — WordPress 6.9+ native Abilities API and official `WordPress/mcp-adapter`, MCP route cache bypass, separate internal staff and dedicated read-only help-desk accounts (`allow_in_jail: true`), and server-side `_verified_customer_email` ownership scoping."
visibility: local
delivered_by: [jailed-mcp-server-opt-in]
---

# WordPress Service Onboarding — Procedure

## Required reads

- [company/procedure/onboarding/services/overview](overview.md)

## Goal

Connect a company's WordPress (and optional WooCommerce) site into the
company's `mcp` declarations through
`company/procedure/onboarding/service-connection`, keeping internal staff
access separate from stranger-facing jailed help-desk access through two
dedicated least-privilege WordPress user accounts and explicit `allow_in_jail`
opt-in.

## Preconditions

- The preconditions of
  `company/procedure/onboarding/service-connection` hold (platform
  operator session, or verified company administrator direct message; storing
  WordPress Application Password secrets in `secrets.env` and declaring
  `speaker_login: stored` or company `login` references are platform-operator
  steps).
- The site runs WordPress 6.9 or later (providing the native Abilities API)
  over HTTPS (required for WordPress Application Passwords).
- A WordPress site administrator is available to install or verify plugins,
  configure edge/page-cache bypass rules, create dedicated least-privilege
  WordPress user accounts, and generate Application Passwords.

## Steps

1. **Prepare the WordPress MCP endpoint (site administrator handoff).** Give
   the site administrator the prerequisites below and wait for their
   confirmation before proving the endpoint:
   - Confirm WordPress 6.9+ is active and install and activate the official
     `WordPress/mcp-adapter` plugin
     (`https://github.com/WordPress/mcp-adapter`), which bridges WordPress's
     native Abilities API to Streamable HTTP MCP. The adapter's default server
     (`https://<site-fqdn>/wp-json/mcp/mcp-adapter-default-server`) exposes
     generic discovery/execution meta-tools suited to internal staff
     exploration (`mcp.wordpress`). For stranger-facing jailed help-desk use
     (`mcp.wordpress-helpdesk`), register a dedicated custom `mcp-adapter`
     server (for example under `/wp-json/mcp/<helpdesk-server>`) that exposes
     each read-only help-desk ability as a direct MCP tool rather than through
     a generic `execute-ability` meta-tool, so `jail.tools` allowlists
     individual tools by name and the proxy's top-level
     `_verified_customer_email` injection reaches each customer-scoped
     ability's input directly.
   - Bypass full-page caching and edge buffering on `/wp-json/mcp/*` in
     Cloudflare, CDN/WAF rules, managed WordPress host caching, and WordPress
     cache plugins so `POST`/`GET`/`DELETE` MCP requests and `Authorization`
     headers reach WordPress uncached and unmodified.
   - Return trigger: the site administrator confirms the plugin is active,
     the cache bypass rule is in place, and provides the site's exact HTTPS
     MCP endpoint URL.

2. **Create separate least-privilege WordPress accounts (site administrator
   handoff).** Never share one WordPress administrator or staff account
   between internal company agents and stranger-facing jailed help-desk turns:
   - **Internal staff surface (`mcp.wordpress`):** Create least-privilege
     WordPress user accounts (one per staff member when using
     `speaker_login: stored` under `members.<member>.credentials`, plus an
     optional least-privilege staff service user for unattended routines)
     holding only the capabilities internal staff work requires, and generate
     an Application Password for each account.
   - **Dedicated read-only help-desk surface (`mcp.wordpress-helpdesk`, when
     the company serves a jailed public help desk):** Create a separate
     dedicated WordPress user holding strictly read-only help-desk
     capabilities — zero write, order-modification, user-management, or
     administrator capabilities — and generate its Application Password.
   - Return trigger: the site administrator delivers each account's username
     and Application Password to the platform operator through a protected
     channel (never into chat logs or committed repository files).

3. **Verify the customer-facing Abilities contract (when declaring
   `mcp.wordpress-helpdesk`).** Confirm with the site administrator or plugin
   maintainer that every ability exposed to the read-only help-desk WordPress
   user follows both rules:
   - **Public catalog/FAQ abilities** (such as product search, schedules,
     pricing, or published FAQs) require no customer identity and expose only
     public site data.
   - **Customer-scoped read-only abilities** (such as order, booking, ticket,
     or subscription lookup) require the `_verified_customer_email` parameter
     injected by instrukt's guest command proxy and filter every query
     strictly by that email server-side. They never accept an arbitrary order,
     booking, or customer ID without verifying server-side that the record
     belongs to `_verified_customer_email`, and never expose write or admin
     actions.

4. **Store credentials and declare the MCP servers (platform operator).**
   - Encode each WordPress Application Password as an HTTP Basic header value
     (`Basic <base64(username:application-password)>`) and store it in the
     company home's gitignored `secrets.env` via
     `instrukt secrets set <NAME> --company <name>` (for example,
     per-member staff credentials and `WORDPRESS_HELPDESK_LOGIN`).
   - Working in a separate worktree of the company repository per
     `company/procedure/onboarding/service-connection`, declare the separate
     servers in `company.yaml`:
     - `mcp.wordpress`: internal staff server with `speaker_login: stored`
       and `credential: wordpress` (plus optional `login` for unattended
       internal routines), leaving `allow_in_jail` omitted (`false`) so jailed
       procedures can never invoke internal staff tools.
     - `mcp.wordpress-helpdesk` (when used by jailed help-desk procedures):
       dedicated read-only direct-tool server URL with
       `login: ${WORDPRESS_HELPDESK_LOGIN}` and explicit `allow_in_jail: true`.
   - Validate with `instrukt config validate --company <name>`.

5. **Prove both declarations and record company knowledge.**
   - Run `instrukt mcp list --company <name>` and
     `instrukt mcp list-tools --company <name> wordpress-helpdesk` (and verify
     staff access on `wordpress` under a staff member's credential) to confirm
     the MCP endpoint responds uncached with the expected least-privilege tool
     set for each account.
   - Record which WordPress/WooCommerce capabilities the company uses — and
     which read-only tools are exposed to its help desk — in the company's own
     knowledge documents in the separate worktree (omitting URLs, usernames,
     and secrets) per `company/procedure/onboarding/service-connection`.

## Outputs

- WordPress 6.9+ site running `WordPress/mcp-adapter` with `/wp-json/mcp/*`
  excluded from full-page caching.
- `mcp.wordpress` declared in `company.yaml` for internal staff with
  `allow_in_jail: false` (default) and validated.
- When public help-desk lookup is enabled, a separate `mcp.wordpress-helpdesk`
  entry declared with `allow_in_jail: true`, a dedicated read-only WordPress
  Application Password in `secrets.env`, and verified server-side
  `_verified_customer_email` ownership scoping on customer-scoped abilities.
- Tool discovery proven via `instrukt mcp list` / `instrukt mcp list-tools`
  and site usage recorded in the company's knowledge documents.

## Recovery

- **The `/wp-json/mcp/...` endpoint returns 404 Not Found.** Confirm the site
  runs WordPress 6.9+, `WordPress/mcp-adapter` is activated, and pretty
  permalinks are enabled; have the site administrator verify the exact server
  route before retrying.
- **Calls fail with 401 Unauthorized or stripped headers.** Confirm HTTPS is
  active, WordPress Application Passwords are not disabled by a security
  plugin, and the web server/CDN forwards the `Authorization` header to PHP
  (for example Apache `CGIPassAuth On` or proxy header pass-through) with
  page caching bypassed on `/wp-json/mcp/*`.
- **Tool listing returns stale responses or misses newly registered
  abilities.** Confirm Cloudflare/CDN/host page caching is bypassed on
  `/wp-json/mcp/*` and that each intended ability sets public MCP discovery
  metadata and passes the dedicated WordPress user's `permission_callback`.
- **A jailed turn refuses `mcp wordpress/...` or `mcp wordpress-helpdesk/...`,
  or customer-scoped abilities do not receive `_verified_customer_email`.**
  Internal `mcp.wordpress` must remain `allow_in_jail: false`; point jailed
  procedures exclusively at `mcp.wordpress-helpdesk` (`allow_in_jail: true`)
  backed by a dedicated custom direct-tool `mcp-adapter` server (not the
  meta-tool `mcp-adapter-default-server`), and list the exact read-only tool
  names in the procedure's `jail.tools` front matter.

## See Also

- [company/procedure/onboarding/overview](../overview.md)
- [company/procedure/onboarding/service-connection](../service-connection.md)
- https://github.com/WordPress/mcp-adapter
