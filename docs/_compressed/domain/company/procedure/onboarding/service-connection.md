---
source_sha256: 4492ced416d56b03dd719fac325d53372b0b24fd41ce10b5f3e947ca923306a4
model: gpt-6.3-astra
---
## Required reads
- [general/policy/commits](../../../general/policy/commits.md)
- [general/policy/snippet-value-contract](../../../general/policy/snippet-value-contract.md)
- [general/policy/onboarding](../../../general/policy/onboarding.md)
## Scope and preconditions
- goal = company agent reaches each service with remote MCP server; company documents name services and uses.
- eligible callers = platform operator agent on host outside company connector session (initial onboarding | operator maintenance; full `instrukt config --company <name>`, global `mcp_clients` via `--global`, `instrukt secrets` access; operator at hand for host/secret commands outside any session) | company-bound admin caller (`company-agent` in DM turn with platform-framed envelope `admin=true` and `direct=true` | company connector-bound `technical-coordinator` with `admit: admins_only` connecting adopted/self-hosted Lanes 1-2 service).
- MUST company-bound admin caller scope strictly own company's `mcp`, `timezone`, and `procedures` declarations via `instrukt config --company <name>`, `instrukt docs index`, `instrukt mcp discover`, `instrukt mcp check-ingress`, `instrukt mcp clients` (names/client IDs); NEVER read/write secrets, `--global` or `--agents` config, connectors, members, other companies (`general/principle/agent-boundaries`).
- MUST have company home on this computer and service knowledge from informed person | existing company docs.
- NEVER collect person's login when interactive OAuth available.
- company knowledge = services and uses in company home documents; server declaration (address, description, login mode, `${NAME}` refs only) = committed `company.yaml` (projects Connected Services into `AGENTS.md` and `SKILL.md`); raw secret values = exclusively gitignored owner-only `secrets.env` on this computer.
## Steps
1. Take services
- MUST ask which services and uses | read company docs.
- MUST when first setting up route from selected business messages or documents use `company/procedure/onboarding/document-intake` unless already governing, continue here for services needed.
2. Record knowledge
- MUST write services and uses under `docs/` in separate worktree, serving home checkout stays on reviewed default branch (`general/policy/commits`); follow `general/policy/snippet-value-contract` (self-contained current truth, present tense, no history); run `instrukt docs render` / `instrukt docs render --check`, commit there.
- NEVER write address, login or connection state in docs; company agent uses docs and `instrukt mcp list` (`company/procedure/assistance`).
3. Discover remote server and auth mode
- MUST check `company/procedure/onboarding/services/overview`; read existing service guide alongside procedure for endpoint convention, OAuth client settings, one-time vendor admin handoffs.
- MUST use Official MCP Registry (`https://registry.modelcontextprotocol.io/v0.1/servers`) and current vendor docs to find official remote Streamable HTTP MCP URL; registry discovery lead only, never substitutes vendor docs (`general/principle/grounding`); no remote server -> note why not directly connectable and continue.
- MUST run `instrukt mcp discover <url> --json` against remote URL, probe RFC 9728 / RFC 8414 / OIDC metadata live.
- Bucket A (`registration_supported: true`) = Dynamic Client Registration; MUST declare `speaker_login: sign-in` without client entry.
- Bucket B (`registration_supported: false`) = pre-registered OAuth client; service guide under `company/procedure/onboarding/services/overview` directs company-specific client -> MUST follow it, skip host-client check; otherwise MUST run `instrukt mcp clients --json` for shared global `mcp_clients.<name>` whose pinned `issuer` exactly matches `issuer` that `discover` reports, never `authorization_servers` entry or vendor name alone.
- MUST on exact match reference `sign_in.client_ref: <name>` -- inherit verified host client without vendor registration.
- MUST if no match, operator registers host client once in global `mcp_clients.<name>` (required `issuer` = `issuer` that `discover` reports, `id`, optional `secret` referencing `~/.instrukt/secrets.env`, and `signed_return: true` when `iss_parameter_supported` is `false`, `signed_return_offered` is `true`, and client is registered at vendor for `code id_token`), materializes/reads single shared return address via `instrukt mcp clients`, registers address at vendor applying service guide settings in `company/procedure/onboarding/services/overview`, references via `sign_in.client_ref`.
- MUST company-bound admin caller on no match tell admin operator must register host OAuth client once for authorization server before attachment; NEVER invent secrets or touch global config.
- missing `iss_parameter_supported` with `signed_return_offered: true` = dynamically registered client asks for signed return automatically; declared client (`mcp_clients.<name>` | `sign_in.client`, platform operator only) uses signed return when registered for `code id_token` at provider and declared with `signed_return: true`.
- missing both `iss_parameter_supported` and usable signed return = explicit acceptance of `sign_in.accept_return_without_issuer: true` required.
- `openid_provider: false` requires `sign_in.identity` (platform operator only); MUST company-bound admin caller stop before patch and tell admin operator must connect because operator-trusted identity endpoint required.
4. Verify local callback reachability
- MUST for any `speaker_login: sign-in` run `instrukt mcp check-ingress --json` -- validates local `ingress.url`, cluster NATS endpoint and proves external end-to-end callback via real sign-in return path, never inspect other computer config.
- MUST on failure report local boundary failure; operator resolves on host; company-bound admin caller report sign-in infrastructure unavailable without internal host details.
5. Read schema and current settings
- MUST working inside separate worktree from step 2 (or dedicated company repo worktree off default branch when only config changes, serving home stays on reviewed default branch) run `instrukt config schema --company <name> mcp` (and `members` for operator when stored login needed), then `instrukt config get --company <name> mcp` and `instrukt config get --company <name> --revision`.
6. Declare server
- MUST choose login in order:
  1. `speaker_login: sign-in` (`authorization-code`), no client Bucket A (DCR), `sign_in.client_ref` preferred Bucket B matching pinned `issuer`, | `sign_in.client` operator only when company-specific pre-registered client needed or service guide directs one; operator materializes return address before first sign-in via `instrukt mcp clients --company <name>`.
  2. `speaker_login: stored` only without OAuth sign-in, operator only.
  3. Open server if no login needed.
- MUST company-bound admin caller patch only plain YAML (no YAML tags, no `${NAME}` secret references) under `mcp.<server>` (`url`, `description`, `speaker_login: sign-in`, `sign_in.{mode, scopes, client_ref, accept_return_without_issuer}` | `null` to remove server), `timezone`, and `procedures.<key>` (for chosen routines in step 11).
- NEVER company-bound admin caller set `login`, `credential`, `speaker_login: stored`, `sign_in.client`, `sign_in.identity`, `sign_in.company_account` even as `null`, nor change `url` of existing server carrying any of these fields; operator-only -> route to platform operator.
- MUST operator changing existing choice remove keys new choice does not take via `null`.
- MUST apply `instrukt config patch --company <name> --revision <rev>`; declare exposure `accept_return_without_issuer: true` only after operator/admin informed of exposure accepts it (`general/policy/leadership`).
- company's own login (platform operator only) = what work that runs with nobody asking needs.
- MUST for service with OAuth sign-in declare `sign_in.company_account` with operational account the company designated, beside `speaker_login: sign-in` where people use the service too; without OAuth sign-in declare company `login`.
- who that account is and what it may reach at service = company owner's decision, taken before it is declared; MUST give it the rights routines need and no more.
7. Complete one-time vendor admin approval and secrets
- MUST operator only store host/company values via `instrukt secrets set` (without `--company` for host `mcp_clients`, with `--company <name>` for company-only) from `--from-file` or redirected stdin; NEVER ask in conversation, commit or print.
- MUST complete any one-time vendor admin approval named in service guide under `company/procedure/onboarding/services/overview` -- avoid unverified-app/policy blocks on one-time sign-in.
8. Validate home
- MUST in authoring worktree run `instrukt config validate --company <name>` -- checks worktree config and rendered `AGENTS.md` against this computer's company secrets only, never another computer.
9. Commit, push, and integrate config change
- `instrukt config patch --company <name>` writes config only and runs no git commands.
- MUST once validation (step 8) succeeds stage and commit worktree changes via `instrukt repo commit` (`pre-commit` renders/stages `AGENTS.md`; use `--exempt` for validated config-only commits per `general/policy/commits`, normal review when paired with `docs/`), push branch, and open PR for integration onto `main` -- NEVER commit or push directly to `main` in serving checkout; runner admits company config strictly from committed `main`, wait for integration (or report open PR to admin for merge) before live proof.
10. Prove
- MUST once integrated on `main`: operator outside session runs `instrukt mcp list --company <name>` and if company login or open access exists `instrukt mcp list-tools <server> --company <name>`; returned catalog proves address and non-speaker login; server with `sign_in.company_account` -> first request company's link with `instrukt mcp sign-in` (`-h` for its company form), pass it to person holding that account | have it sent to them, `instrukt mcp list` for that company shows when it is signed in; speaker-only server proven by person's first request to company agent.
- MUST company-bound admin caller run `instrukt mcp list`; `instrukt mcp list-tools <server>` in that conversation carries admin's own speaker login (one-time sign-in for admin on `speaker_login: sign-in`), proves address and admin access, never company login.
- MUST call declaration connected only on returned catalog or proven tool call (`general/principle/grounding`).
11. Offer ready-to-enable service routines
- MUST after connecting service whose domain is published on this computer query deterministic catalog via `instrukt docs index --areas procedure --domain <service-domain>` (or `instrukt docs index --areas procedure` to check available domains); when ready-to-enable routines exist (including advisory `default_schedule` / `default_catch_up` or `default_subscriptions` metadata), present in plain business words with safe default cadences or event triggers and note clearly unattended automated routines use company's own login (step 6) rather than a person's sign-in (`speaker_login: sign-in`).
- MUST enable only routines operator or verified admin chooses; for each read `general/procedure/procedure-composition` to choose entry point; shared ID for choices from company knowledge, different workflow -> verify `visibility: local` procedure and prerequisites published on company computer before enabling; inspect `instrukt config schema --company <name> procedures`, patch `timezone` (when needed) and chosen `procedures.<key>` entries via `instrukt config patch --company <name>`, validate, and commit via step 8-9 worktree flow.
- access for administering a service (platform operator only) = operator also administers service itself beyond what member's or company's own login may do -> MUST declare it once more among MCP servers in global layer of computer that is to hold that access, with `instrukt config schema` and `instrukt config patch`; company with computer of its own keeps it there.
- whose account that is and what it may reach = its holder's decision, taken before it is declared.
- first call made with operator's access presents sign-in link where service has OAuth sign-in; work for company's people is offered neither this declaration nor its login; in a company conversation only operator's own request reaches them (`company/procedure/operator-requests`).
12. Report
- MUST give each service outcome: connected with server name and tool count | declared awaiting person's first request (or one-time vendor admin trust), with how login obtained | declared unproven with failure as given | not connectable with why, along with any out-of-the-box routines offered or enabled in step 11.
- MUST company-bound admin caller use company's words, NEVER disclose host internals or secrets.
## Outputs
- outputs = company docs and validated service declarations (plus any chosen `procedures` entries) in separate worktree (with `pre-commit`-rendered `AGENTS.md`), pushed on branch with PR ready for review/exemption and integration onto `main`, referenced secret values in local gitignored `secrets.env`; step 12 report.
## Recovery
- MUST revision refusal -> rerun step 5 and patch from returned state.
- MUST `list-tools` unreachable -> check address against service docs and correct declaration; still unreachable -> report unproven with failure as given.
- MUST call refusal naming missing value/client/acceptance -> store value (step 7) | correct declaration from schema and service docs (steps 4 to 6) | put acceptance to operator (step 6), have operator list again.
- MUST stored login refusal -> holder gives operator new value (step 7); wrong, expired or insufficient rights.
- MUST signed-in login refusal -> report service reason as given; never store signed-in login value; person signs out in company agent conversation | operator at own terminal uses `instrukt mcp sign-out --company <name> --email <address> <server>` (`instrukt mcp sign-out -h`); next request signs person in again; login rights granted by service.
- MUST company's own sign-in needed again (operator is asked for attention with command to run) -> request new link with it, designated account signs in; last attempt used another account -> `instrukt mcp list` for that company says so.
- MUST company's designated account changes -> declare new account through steps 5 to 9 and request link for it; earlier account's login no longer used.
- MUST service no longer answers as company -> rerun steps 3 to 10 for service -- docs may name new address/login mode.
