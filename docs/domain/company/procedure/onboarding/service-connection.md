---
description: Connect or manage the MCP services a company works with — usable both by the platform operator during onboarding and by a verified company administrator in a direct message; discover remote endpoints via the Official MCP Registry and vendor docs, probe OAuth capabilities live, inherit host-level shared OAuth clients where supported, verify local ingress reachability, prove each declaration, and record the services in company knowledge.
visibility: local
---

# Company Service Connection — Procedure

## Required reads

- [general/policy/commits](../../../general/policy/commits.md)
- [general/policy/snippet-value-contract](../../../general/policy/snippet-value-contract.md)
- [general/policy/onboarding](../../../general/policy/onboarding.md)

## Goal

After this procedure the company's agent reaches each service the company
works with that offers a remote MCP server, and the company's own documents say
which services its work runs on.

This procedure serves two caller classes without duplicating playbooks:

- **The platform operator's agent** (on the host, outside a company connector
  session) during initial company onboarding or operator maintenance, with full
  access to `instrukt config --company <name>`, global `mcp_clients`
  (`--global`), and `instrukt secrets`.
- **A company-bound admin caller** — either the company's `company-agent`
  answering a verified workspace administrator in a direct message
  (`admin=true` and `direct=true` in the platform-framed member envelope), or a
  company connector-bound `technical-coordinator` (`admit: admins_only`)
  connecting an adopted or self-hosted Lanes 1–2 service — scoped strictly to
  that company's `mcp`, `timezone`, and `procedures` declarations via
  `instrukt config --company <name>`, `instrukt docs index`,
  `instrukt mcp discover`, `instrukt mcp check-ingress`, and
  `instrukt mcp clients` (names/client IDs). It never reads or writes secrets,
  machine-global or agent-selection configuration (`--global`, `--agents`),
  connectors, members, or other companies (`general/principle/agent-boundaries`).

Where the service lets a person sign in themselves (interactive OAuth), collect
no login of theirs.

Which services the company works with, and what for, is company knowledge and
goes into the company's documents in its home. A server's declaration (address,
description, login mode, and `${NAME}` references only) lives in the company's
committed `company.yaml` (from which `AGENTS.md` and `SKILL.md` project the
Connected Services section); raw secret values stay exclusively in the
gitignored, owner-only `secrets.env` on this computer.

## Preconditions

- The company's home exists on this computer.
- Either:
  - you are the platform operator's agent with the operator at hand to run
    host-level or secret commands outside any session; or
  - you are a company-bound admin caller: `company-agent` in a direct-message
    turn whose platform-framed member envelope carries `admin=true` and
    `direct=true`, or a company connector-bound `technical-coordinator`
    (`admit: admins_only`) connecting an adopted or self-hosted service.
- Someone who knows which services the company's work runs on answers you, or
  the company's documents already say it.

## Steps

1. **Take the company's services.** Ask which services the company's work runs
   on and what each is used for, or read it from the company's documents.
2. **Record them as company knowledge.** Write the services and what each is
   used for into documents under `docs/` in a separate worktree (leaving the
   serving company home checkout on the reviewed default branch,
   `general/policy/commits`), following `general/policy/snippet-value-contract`
   (present-tense current truth without historical narration; self-contained
   within the company's own documents), run `instrukt docs render` /
   `instrukt docs render --check`, and commit the change in that worktree.
   Write no address, login or connection state into them: the company's agent
   works from these documents and from what `instrukt mcp list` shows it
   (`company/procedure/assistance`).
3. **Discover each service's remote MCP server and auth mode.**
   - Check `company/procedure/onboarding/services/overview`: when a
     guide exists for the service, read it alongside this procedure for the
     service's endpoint convention, OAuth client settings, and one-time vendor
     administrator handoffs.
   - Use the Official MCP Registry (`https://registry.modelcontextprotocol.io/v0.1/servers`)
     and the service's own current vendor documentation to find its official
     remote Streamable HTTP MCP URL (`general/principle/grounding`, solution
     truth is grounded in current vendor documentation; the registry is a
     discovery lead, never a substitute for vendor docs). A service with no
     remote MCP server is not connectable directly; note why and go on.
   - Run `instrukt mcp discover <url> --json` against the remote URL to probe
     RFC 9728 / RFC 8414 / OIDC metadata live. Classify the server from the
     probe output:
     - **Bucket A (`registration_supported: true`):** supports Dynamic Client
       Registration — declare `speaker_login: sign-in` with no client entry.
     - **Bucket B (`registration_supported: false`):** requires a
       pre-registered OAuth client. Where the service's guide under
       `company/procedure/onboarding/services/overview` directs a
       company-specific client, follow it and skip the host-client check below.
       Otherwise run `instrukt mcp clients --json` to check
       whether this host already declares a shared global client
       (`mcp_clients.<name>`) whose pinned `issuer` equals the `issuer` that
       `discover` reports (match on that exact value, never on an
       `authorization_servers` entry or by vendor name alone).
       - If a host client matches that exact `issuer`, reference it with
         `sign_in.client_ref: <name>` — the company inherits the host's
         verified OAuth client in one line with no vendor app registration.
       - If no host client matches that `issuer`: as the platform operator,
         register the host client once in global `mcp_clients.<name>` (setting
         required `issuer` to the `issuer` that `discover` reports, `id`,
         optional `secret` referencing `~/.instrukt/secrets.env`, and
         `signed_return: true` when `iss_parameter_supported` is `false`,
         `signed_return_offered` is `true`, and the client is registered at the
         vendor for `code id_token`), materialize and read its single shared
         return address via `instrukt mcp clients`, register that return
         address at the vendor (applying any vendor-specific client settings in
         the service's guide under
         `company/procedure/onboarding/services/overview`), and
         then reference it via `sign_in.client_ref`. As a company-bound admin
         caller, do not invent secrets or touch global config — tell the
         admin cleanly that the platform operator must register a host OAuth
         client for that authorization server once before it can be attached.
   - Note any additional requirement reported by `discover`:
     - Missing `iss_parameter_supported` with `signed_return_offered: true`:
       a dynamically registered client asks for the signed return automatically;
       a declared client (`mcp_clients.<name>` or `sign_in.client`, platform
       operator only) uses the signed return when registered for
       `code id_token` at the provider and declared with `signed_return: true`.
     - Missing both `iss_parameter_supported` and a usable signed return
       requires explicit acceptance of `sign_in.accept_return_without_issuer: true`.
     - `openid_provider: false` requires `sign_in.identity`, which is
       **platform operator only** — as a company-bound admin caller, stop before patching
       and tell the admin cleanly that the platform operator must connect this
       service because it requires an operator-trusted identity endpoint.
4. **Verify local callback reachability.** For any server using
   `speaker_login: sign-in`, run `instrukt mcp check-ingress --json`. This
   validates local `ingress.url` and the cluster NATS endpoint and proves end-to-end
   external callback reachability through the real sign-in return path without
   inspecting any other computer's configuration. If it fails, report the
   local-boundary failure (operator resolves it on the host; as a company-bound
   admin caller, report cleanly that service sign-in infrastructure is currently
   unavailable without exposing internal host details).
5. **Read what a server declaration takes and current settings.** Working inside
   the separate worktree from step 2 (or a dedicated worktree of the company
   repository off the default branch when only configuration is changing,
   keeping the serving home on its reviewed default branch), run
   `instrukt config schema --company <name> mcp` (and `members` for the
   platform operator when a stored login is needed), then
   `instrukt config get --company <name> mcp` and
   `instrukt config get --company <name> --revision`.
6. **Declare the server.** Choose how a person's login is obtained, in this
   order:
   1. `speaker_login: sign-in` (`authorization-code`) — with no client for
      Bucket A (DCR), `sign_in.client_ref` (preferred, matching pinned
      `issuer`) for Bucket B, or `sign_in.client` **(platform operator only)**
      when a company-specific pre-registered client is needed or the service's
      guide directs one (the operator
      materializes its return address before first sign-in with
      `instrukt mcp clients --company <name>`).
   2. `speaker_login: stored` only for a service without OAuth sign-in
      **(platform operator only)**.
   3. Open server for a server that needs no login.

<!-- planned-change:company-mcp-oauth -->

   **Caller patch boundaries:**
   - **Company-bound admin caller:** keep patches to plain YAML (no YAML tags, no
     `${NAME}` secret references) under `mcp.<server>` (setting only `url`,
     `description`, `speaker_login: sign-in`, and
     `sign_in.{mode, scopes, client_ref, accept_return_without_issuer}`, or
     `null` to remove a server), `timezone`, and `procedures.<key>` (for chosen
     out-of-the-box or company-owned routines in Step 11). Never set `login`,
     `credential`, `speaker_login: stored`, `sign_in.client`, or
     `sign_in.identity` (even as `null`), and never change `url` on an existing
     server that carries any of those fields — route those operator-only
     changes to the platform operator.

<!-- change:company-mcp-oauth -->

   **Caller patch boundaries:**
   - **Company-bound admin caller:** keep patches to plain YAML (no YAML tags, no
     `${NAME}` secret references) under `mcp.<server>` (setting only `url`,
     `description`, `speaker_login: sign-in`, and
     `sign_in.{mode, scopes, client_ref, accept_return_without_issuer}`, or
     `null` to remove a server), `timezone`, and `procedures.<key>` (for chosen
     out-of-the-box or company-owned routines in Step 11). Never set `login`,
     `credential`, `speaker_login: stored`, `sign_in.client`,
     `sign_in.identity`, or `sign_in.company_account` (even as `null`), and
     never change `url` on an existing server that carries any of those fields —
     route those operator-only changes to the platform operator.

<!-- /planned-change:company-mcp-oauth -->

   - **Platform operator:** where a server is already declared under another
     choice, the patch also removes the keys the new choice does not take with
     a `null`.

   Apply with `instrukt config patch --company <name> --revision <rev>`. A
   sign-in that requires accepting an exposure (`accept_return_without_issuer:
   true`) is declared only once the operator/admin, told what the exposure is,
   accepts it (`general/policy/leadership`).
<!-- planned-change:company-mcp-oauth -->

7. **Complete one-time vendor admin approval and any host/company secrets.**
   - **Host/company secrets (platform operator only):** store values only via
     `instrukt secrets set` (without `--company` for host `mcp_clients`, or
     with `--company <name>` for company-only secrets) from `--from-file` or
     redirected stdin; never ask for secrets in conversation, commit them, or
     print them.
   - **Vendor-specific admin approval:** where a service has a guide under
     `company/procedure/onboarding/services/overview`, complete any
     one-time vendor administrator approval it names (such as trusting a shared
     OAuth Client ID in the company's workspace admin console) so people do not
     hit unverified-app or policy blocks on their one-time sign-in.

<!-- change:company-mcp-oauth -->

   **The company's own login (platform operator only):** work that runs with
   nobody asking needs one. For a service with OAuth sign-in, declare
   `sign_in.company_account` with the operational account the company
   designated, beside `speaker_login: sign-in` where people use the service
   too. Who that account is and what it may reach at the service is the
   company owner's decision, taken before it is declared. Give it the rights
   the routines need and no more. For a service without OAuth sign-in,
   declare a company `login`.
7. **Complete one-time vendor admin approval and any host/company secrets.**
   - **Host/company secrets (platform operator only):** store values only via
     `instrukt secrets set` (without `--company` for host `mcp_clients`, or
     with `--company <name>` for company-only secrets) from `--from-file` or
     redirected stdin; never ask for secrets in conversation, commit them, or
     print them.
   - **Vendor-specific admin approval:** where a service has a guide under
     `company/procedure/onboarding/services/overview`, complete any
     one-time vendor administrator approval it names (such as trusting a shared
     OAuth Client ID in the company's workspace admin console) so people do not
     hit unverified-app or policy blocks on their one-time sign-in.

<!-- /planned-change:company-mcp-oauth -->

8. **Validate the home.** In the authoring worktree, run `instrukt config
   validate --company <name>`. Validation checks the worktree's configuration
   and rendered `AGENTS.md` against this computer's company secrets; it never
   inspects another computer.
9. **Commit, push, and integrate the configuration change.** `instrukt config
   patch --company <name>` writes configuration only and runs no git commands.
   Once validation (Step 8) succeeds, stage and commit the worktree changes
   through `instrukt repo commit` (allowing `pre-commit` to render and stage
   `AGENTS.md`; use `--exempt` when the commit carries only validated
   configuration per `general/policy/commits`, or normal review when paired
   with `docs/`), push the branch, and open its pull request so the change
   integrates onto `main` — never commit or push directly to `main` in the
   serving checkout. The runner admits company configuration strictly from
   committed `main`; wait for integration (or report the open PR to the admin
   for merge) before running live proof.
<!-- planned-change:company-mcp-oauth -->

10. **Prove what can be proven.** Once the declaration is integrated on `main`:
    - **Platform operator (outside any session):** run
      `instrukt mcp list --company <name>` and, where a company login or open
      access exists, `instrukt mcp list-tools <server> --company <name>`. A
      returned catalog proves the address and non-speaker login; a server whose
      calls carry only a speaker's login is proven by that person's first
      request to the company's agent.

<!-- change:company-mcp-oauth -->

10. **Prove what can be proven.** Once the declaration is integrated on `main`:
    - **Platform operator (outside any session):** run
      `instrukt mcp list --company <name>` and, where a company login or open
      access exists, `instrukt mcp list-tools <server> --company <name>`. A
      returned catalog proves the address and non-speaker login. For a server
      with `sign_in.company_account`, first request the company's link with
      `instrukt mcp sign-in` (`-h` for its company form) and pass it to the
      person holding that account, or have it sent to them; `instrukt mcp
      list --company <name>` shows when the company is signed in. A server whose
      calls carry only a speaker's login is proven by that person's first
      request to the company's agent.

<!-- /planned-change:company-mcp-oauth -->

    - **Company-bound admin caller:** run `instrukt mcp list`. Running
      `instrukt mcp list-tools <server>` inside that conversation carries the
      admin's own speaker login (starting a one-time sign-in for the admin on a
      `speaker_login: sign-in` server) and proves the address and the admin's
      own access — never a company login.

    Call a declaration connected only on a returned catalog or proven tool call
    (`general/principle/grounding`).
<!-- planned-change:company-mcp-oauth -->

11. **Offer ready-to-enable service routines.** After connecting a service
    whose domain is published on this computer, query the deterministic
    published procedure catalog with
    `instrukt docs index --areas procedure --domain <service-domain>` (or
    `instrukt docs index --areas procedure` to check available domains). When
    ready-to-enable routines exist (including any carrying advisory
    `default_schedule` / `default_catch_up` or `default_subscriptions`
    metadata), present them in plain business words with their safe default
    cadences or event triggers and note clearly that unattended automated
    routines require company-scoped service credentials rather than personal
    browser sign-in (`speaker_login: sign-in`). Never pre-activate routines
    automatically; if the operator or verified administrator chooses any
    routines, inspect `instrukt config schema --company <name> procedures`,
    patch `timezone` (when needed) and the chosen `procedures.<key>` entries
    via `instrukt config patch --company <name>` (pointing
    `procedures.<key>.procedure` directly at the shared domain procedure out of
    the box, or layering a `visibility: local` override under
    `docs/project/procedure/` when custom rules are requested), validate, and
    commit the change through Step 8–9's worktree flow.

<!-- change:company-mcp-oauth -->

11. **Offer ready-to-enable service routines.** After connecting a service
    whose domain is published on this computer, query the deterministic
    published procedure catalog with
    `instrukt docs index --areas procedure --domain <service-domain>` (or
    `instrukt docs index --areas procedure` to check available domains). When
    ready-to-enable routines exist (including any carrying advisory
    `default_schedule` / `default_catch_up` or `default_subscriptions`
    metadata), present them in plain business words with their safe default
    cadences or event triggers and note clearly that unattended automated
    routines use the company's own login (step 6) rather than a person's
    sign-in (`speaker_login: sign-in`). Never pre-activate routines
    automatically; if the operator or verified administrator chooses any
    routines, inspect `instrukt config schema --company <name> procedures`,
    patch `timezone` (when needed) and the chosen `procedures.<key>` entries
    via `instrukt config patch --company <name>` (pointing
    `procedures.<key>.procedure` directly at the shared domain procedure out of
    the box, or layering a `visibility: local` override under
    `docs/project/procedure/` when custom rules are requested), validate, and
    commit the change through Step 8–9's worktree flow.

<!-- /planned-change:company-mcp-oauth -->

12. **Report.** Give each service with its outcome: connected, with the
    server's name and the number of tools listed; declared and awaiting a
    person's first request (or awaiting one-time vendor admin trust), with how
    that person's login is obtained; declared and unproven, with the failure as
    given; or not connectable, with why — along with any out-of-the-box
    routines offered or enabled in Step 11. As a company-bound admin caller,
    keep the reply in the company's words and never disclose host internals or
    secrets.

## Outputs

- The company's documents and validated service declarations (plus any chosen
  `procedures` entries) in a separate worktree (with `pre-commit`-rendered
  `AGENTS.md`), pushed on a branch with a pull request ready for
  review/exemption and integration onto `main`, and any secret values it
  references stored locally in the gitignored `secrets.env`.
- The report of step 12.

## Recovery

- **The patch is refused for its revision.** Another writer changed the
  settings: run step 5 again and make the patch from what it returns.
- **`list-tools` cannot reach the server.** Hold the address against the
  service's documentation again and correct the declaration; a server still
  unreachable is reported unproven with the failure as given.
- **A call is refused naming a missing value, client or acceptance.** Store
  the value (step 7), correct the declaration from the schema and the
  service's documentation (steps 4 to 6), or put the acceptance to the
  operator (step 6), and have the operator list again.
- **The service refuses a stored login.** The value is wrong, expired or
  lacks rights at the service; its holder gives the operator a new one
  (step 7).
- **The service refuses a person's signed-in login.** Report the service's
  reason as given. A signed-in login is not a value you store: the person
  ends theirs with a sign-out in their conversation with the company's agent,
  or the operator ends it at their own terminal with `instrukt mcp sign-out
  --company <name> --email <address> <server>` (`instrukt mcp sign-out -h`),
  and the person's next request signs them in again. What a login may do is
  the service's to grant.
<!-- planned:company-mcp-oauth -->

- **The company's own sign-in is needed again.** The operator is asked for
  attention with the command to run. Request a new link with it and have the
  designated account sign in. Where the last attempt used another account,
  `instrukt mcp list --company <name>` says so.
- **The company's designated account changes.** Declare the new account through
  steps 5 to 9 and request a link for it. The earlier account's login is no
  longer used.

<!-- /planned:company-mcp-oauth -->

- **A service no longer answers as the company.** Run steps 3 to 10 for that
  service: its documentation may name a new address or way to log in.

## See Also

- [company/procedure/onboarding/services/overview](services/overview.md)
