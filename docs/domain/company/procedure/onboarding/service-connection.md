---
description: Connect or manage the MCP services a company works with — usable both by the platform operator during onboarding and by a verified company administrator in a direct message; discover remote endpoints via the Official MCP Registry and vendor docs, probe OAuth capabilities live, inherit host-level shared OAuth clients where supported, verify local ingress reachability, prove each declaration, and record the services in company knowledge.
visibility: public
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

This procedure serves two callers without duplicating playbooks:

- **The platform operator's agent** (on the host, outside a company-agent
  session) during initial company onboarding or operator maintenance, with full
  access to `--company <name>`, global `mcp_clients`, and `instrukt secrets`.
- **The company's agent answering a verified workspace administrator in a
  direct message** (`admin=true` and `direct=true` in the platform-framed
  member envelope), scoped strictly to that company's `mcp` declarations,
  `instrukt mcp discover`, `instrukt mcp check-ingress`, and
  `instrukt mcp clients` (read-only names/client IDs). It never reads
  or writes secrets, global configuration, connectors, members, or other
  companies.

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
  - you are the company's agent in a direct-message turn whose platform-framed
    member envelope carries `admin=true` and `direct=true`.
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
<!-- planned-change:verified-mcp-issuer-profiles -->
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
       pre-registered OAuth client. Run `instrukt mcp clients --json` to check
       whether this host already declares a shared global client
       (`mcp_clients.<name>`) whose pinned `issuer` equals the `issuer` that
       `discover` reports (match on that exact value, never on an
       `authorization_servers` entry or by vendor name alone).
       - If a host client matches that exact `issuer`, reference it with
         `sign_in.client_ref: <name>` — the company inherits the host's
         verified OAuth client in one line with no vendor app registration.
       - If no host client matches that `issuer`: as the platform operator,
         register the host client once in global `mcp_clients.<name>` (setting
         required `issuer` to the `issuer` that `discover` reports, `id`, and
         optional `secret` referencing `~/.instrukt/secrets.env`), materialize
         and read its single shared
         return address via `instrukt mcp clients`, register that return
         address at the vendor (applying any vendor-specific client settings in
         the service's guide under
         `company/procedure/onboarding/services/overview`), and
         then reference it via `sign_in.client_ref`. As a company agent in an
         admin DM, do not invent secrets or touch global config — tell the
         admin cleanly that the platform operator must register a host OAuth
         client for that authorization server once before it can be attached.
   - Note any additional requirement reported by `discover`:
     - Missing `iss_parameter_supported` requires explicit acceptance of
       `sign_in.accept_return_without_issuer: true`.
     - `openid_provider: false` requires `sign_in.identity`, which is
       **platform operator only** — in a company-admin DM, stop before patching
       and tell the admin cleanly that the platform operator must connect this
       service because it requires an operator-trusted identity endpoint.
<!-- change:verified-mcp-issuer-profiles -->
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
       pre-registered OAuth client. Run `instrukt mcp clients --json` to check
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
         then reference it via `sign_in.client_ref`. As a company agent in an
         admin DM, do not invent secrets or touch global config — tell the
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
       **platform operator only** — in a company-admin DM, stop before patching
       and tell the admin cleanly that the platform operator must connect this
       service because it requires an operator-trusted identity endpoint.
<!-- /planned-change:verified-mcp-issuer-profiles -->
4. **Verify local callback reachability.** For any server using
   `speaker_login: sign-in`, run `instrukt mcp check-ingress --json`. This
   validates local `ingress.url` and the cluster NATS endpoint and proves end-to-end
   external callback reachability through the real sign-in return path without
   inspecting any other computer's configuration. If it fails, report the
   local-boundary failure (operator resolves it on the host; in a company-admin
   DM, report cleanly that service sign-in infrastructure is currently
   unavailable without exposing internal host details).
5. **Read what a server declaration takes and current settings.** Run
   `instrukt config schema --company <name> mcp` (and `members` for the
   platform operator when a stored login is needed), then
   `instrukt config get --company <name> mcp` and
   `instrukt config get --company <name> --revision`.
6. **Declare the server.** Choose how a person's login is obtained, in this
   order:
   1. `speaker_login: sign-in` (`authorization-code`) — with no client for
      Bucket A (DCR), `sign_in.client_ref` (preferred, matching pinned
      `issuer`) for Bucket B, or `sign_in.client` **(platform operator only)**
      when a company-specific pre-registered client is needed (the operator
      materializes its return address before first sign-in with
      `instrukt mcp clients --company <name>`).
   2. `speaker_login: stored` only for a service without OAuth sign-in
      **(platform operator only)**.
   3. Open server for a server that needs no login.

   **Caller patch boundaries:**
   - **Company-admin DM:** patches are allow-listed to plain YAML (no YAML
     tags, no `${NAME}` secret references) under `mcp.<server>` setting only
     `url`, `description`, `speaker_login: sign-in`, and
     `sign_in.{mode, scopes, client_ref, accept_return_without_issuer}`, or
     `null` to remove a server. Setting `login`, `credential`,
     `speaker_login: stored`, `sign_in.client`, or `sign_in.identity` (even as
     `null`), or changing `url` on an existing server that carries any of
     those fields, is refused — route those changes to the platform operator.
   - **Platform operator:** where a server is already declared under another
     choice, the patch also removes the keys the new choice does not take with
     a `null`.

   Apply with `instrukt config patch --company <name> --revision <rev>`. A
   sign-in that requires accepting an exposure (`accept_return_without_issuer:
   true`) is declared only once the operator/admin, told what the exposure is,
   accepts it (`general/policy/leadership`).
7. **Complete one-time vendor admin approval and any host/company secrets.**
   - **Host/company secrets (platform operator only):** store values only via
     `instrukt secrets set` (without `--company` for host `mcp_clients`, or
     with `--company <name>` for company-only secrets) from `--from-file` or
     redirected stdin; never ask for secrets in conversation, commit them, or
     print them (`sdlc/policy/security-awareness`).
   - **Vendor-specific admin approval:** where a service has a guide under
     `company/procedure/onboarding/services/overview`, complete any
     one-time vendor administrator approval it names (such as trusting a shared
     OAuth Client ID in the company's workspace admin console) so people do not
     hit unverified-app or policy blocks on their one-time sign-in.
8. **Validate the home.** Run `instrukt config validate --company <name>`.
   Validation checks only this computer's own configuration and secrets; it
   never inspects another computer.
9. **Prove what can be proven.**
   - **Platform operator (outside any session):** run
     `instrukt mcp list --company <name>` and, where a company login or open
     access exists, `instrukt mcp list-tools <server> --company <name>`. A
     returned catalog proves the address and non-speaker login; a server whose
     calls carry only a speaker's login is proven by that person's first
     request to the company's agent.
   - **Company-admin DM:** run `instrukt mcp list`. Running
     `instrukt mcp list-tools <server>` inside a DM carries the admin's own
     speaker login (starting a one-time sign-in for the admin on a
     `speaker_login: sign-in` server) and proves the address and the admin's own access — never a
     company login.

   Call a declaration connected only on a returned catalog or proven tool call
   (`general/policy/grounding`).
10. **Commit and push `company.yaml` to `main`.** `instrukt config patch
    --company <name>` writes YAML only and runs no git commands. Once
    validation (Step 8) and proof (Step 9) succeed — for both the platform
    operator and a company agent answering a verified company-admin direct
    message — stage and commit `company.yaml` (allowing `pre-commit` to render
    and stage `AGENTS.md`) and push `main` via normal `git` without
    force-pushing, so the serving checkout returns to clean immediately for
    canonical-branch sync and CI updates `SKILL.md` on push. If `git push`
    fails because `main` advanced concurrently, sync and retry cleanly.
11. **Report.** Give each service with its outcome: connected, with the
    server's name and the number of tools listed; declared and awaiting a
    person's first request (or awaiting one-time vendor admin trust), with how that person's login is obtained; declared and
    unproven, with the failure as given; or not connectable, with why. In a
    company-admin DM, keep the reply in the company's words and never disclose
    host internals or secrets.

## Outputs

- The company's documents in a separate worktree, with a commit naming the
  services the company works with and what for, ready for pull request, review,
  and integration.
- A committed declaration in `company.yaml` (with `pre-commit`-rendered
  `AGENTS.md`) pushed to `main` for each connectable service, and any secret
  values it references stored locally in the gitignored `secrets.env`.
- The report of step 11.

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
- **A service no longer answers as the company.** Run steps 3 to 9 for that
  service: its documentation may name a new address or way to log in.

## See Also

- [company/procedure/onboarding/overview](overview.md)
- [company/procedure/onboarding/services/overview](services/overview.md)
