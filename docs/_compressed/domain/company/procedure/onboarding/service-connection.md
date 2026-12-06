---
source_sha256: c2579269829fca5e910e99152e48831d31c5f3348fcdb669069c42ab53a3c740
model: gemini-4-neon
---
## Required reads
- [general/policy/commits](../../../../general/policy/commits.md)
- [general/policy/snippet-value-contract](../../../../general/policy/snippet-value-contract.md)
- [general/policy/onboarding](../../../../general/policy/onboarding.md)
## Scope and preconditions
- goal = company agent reaches each service with remote MCP server; company documents name services and uses.
- eligible callers = platform operator agent on host outside company-agent session (initial onboarding | maintenance, full `--company <name>`, global `mcp_clients`, `instrukt secrets` access, operator at hand for host/secret commands outside any session) | company agent answering verified workspace admin in DM with platform-framed envelope `admin=true` and `direct=true`.
- MUST company agent scope strictly own company's `mcp` declarations, `instrukt mcp discover`, `instrukt mcp check-ingress`, `instrukt mcp clients` (read-only names/client IDs); NEVER read/write secrets, global configuration, connectors, members, other companies.
- MUST have company home on this computer and service knowledge from informed person | existing company docs.
- NEVER collect person's login when interactive OAuth available.
- company knowledge = services and uses in company home documents; server address, login acquisition and login value = computer configuration in home settings/secrets file, never company repository.
## Steps
1. Take services
- MUST ask which services and uses | read company docs.
2. Record knowledge
- MUST write services and uses under `docs/` in separate worktree, serving home checkout stays on reviewed default branch (`general/policy/commits`); follow `general/policy/snippet-value-contract` (self-contained current truth, present tense, no history); run `instrukt docs render` / `instrukt docs render --check`, commit there.
- NEVER write address, login or connection state in docs; company agent uses docs and `instrukt mcp list` (`company/procedure/assistance`).
3. Discover remote server and auth mode
- MUST check `company/procedure/onboarding/services/overview`; read existing service guide alongside procedure for endpoint convention, OAuth client settings, one-time vendor admin handoffs.
- MUST use Official MCP Registry (`https://registry.modelcontextprotocol.io/v0.1/servers`) and current vendor docs to find official remote Streamable HTTP MCP URL; registry discovery lead only, never substitutes vendor docs (`general/principle/grounding`); no remote server -> note why not directly connectable and continue.
- MUST run `instrukt mcp discover <url> --json` against remote URL, probe RFC 9728 / RFC 8414 / OIDC metadata live.
- Bucket A (`registration_supported: true`) = Dynamic Client Registration; MUST declare `speaker_login: sign-in` without client entry.
- Bucket B (`registration_supported: false`) = pre-registered OAuth client; MUST run `instrukt mcp clients --json` for shared global `mcp_clients.<name>` whose pinned `issuer` exactly matches authorization server in `discover`'s `authorization_servers`, never vendor name alone.
- MUST on exact match reference `sign_in.client_ref: <name>` -- inherit verified host client without vendor registration.
- MUST if no match, operator registers host client once in global `mcp_clients.<name>` (required `issuer`, `id`, optional `secret` referencing `~/.instrukt/secrets.env`), materializes/reads single shared return address via `instrukt mcp clients`, registers address at vendor applying service guide settings in `company/procedure/onboarding/services/overview`, references via `sign_in.client_ref`.
- MUST company agent in admin DM on no match tell admin operator must register host OAuth client once for authorization server before attachment; NEVER invent secrets or touch global config.
- missing `iss_parameter_supported` = explicit acceptance of `sign_in.accept_return_without_issuer: true` required.
- `openid_provider: false` requires `sign_in.identity` (platform operator only); MUST admin DM stop before patch and tell admin operator must connect because operator-trusted identity endpoint required.
4. Verify local callback reachability
- MUST for any `speaker_login: sign-in` run `instrukt mcp check-ingress --json` -- validates local `ingress.url`, cluster NATS endpoint and proves external end-to-end callback via real sign-in return path, never inspect other computer config.
- MUST on failure report local boundary failure; operator resolves on host; admin DM report sign-in infrastructure unavailable without internal host details.
5. Read schema and current settings
- MUST run `instrukt config schema --company <name> mcp` (and `members` for operator when stored login needed), then `instrukt config get --company <name> mcp` and `instrukt config get --company <name> --revision`.
6. Declare server
- MUST choose login in order:
  1. `speaker_login: sign-in` (`authorization-code`), no client Bucket A (DCR), `sign_in.client_ref` preferred Bucket B matching pinned `issuer`, | `sign_in.client` operator only when company-specific pre-registered client needed; operator materializes return address before first sign-in via `instrukt mcp clients --company <name>`.
  2. `speaker_login: stored` only without OAuth sign-in, operator only.
  3. Open server if no login needed.
- MUST admin DM patch only plain YAML (no YAML tags, no `${NAME}` secret references) under `mcp.<server>` with `url`, `description`, `speaker_login: sign-in`, `sign_in.{mode, scopes, client_ref, accept_return_without_issuer}` | `null` to remove server.
- NEVER admin DM set `login`, `credential`, `speaker_login: stored`, `sign_in.client`, `sign_in.identity` even as `null`, nor change `url` of existing server carrying any of these fields; refused -> platform operator.
- MUST operator changing existing choice remove keys new choice does not take via `null`.
- MUST apply `instrukt config patch --company <name> --revision <rev>`; declare exposure `accept_return_without_issuer: true` only after operator/admin informed of exposure accepts it (`general/policy/leadership`).
7. Complete one-time vendor admin approval and secrets
- MUST operator only store host/company values via `instrukt secrets set` (without `--company` for host `mcp_clients`, with `--company <name>` for company-only) from `--from-file` or redirected stdin; NEVER ask in conversation, commit or print (`sdlc/policy/security-awareness`).
- MUST complete any one-time vendor admin approval named in service guide under `company/procedure/onboarding/services/overview` -- avoid unverified-app/policy blocks on one-time sign-in.
8. Validate home
- MUST run `instrukt config validate --company <name>` -- this computer's own config and secrets only, never another computer.
9. Prove
- MUST operator outside session run `instrukt mcp list --company <name>` and if company login or open access exists `instrukt mcp list-tools <server> --company <name>`; returned catalog proves address and non-speaker login; speaker-only server proven by person's first request to company agent.
- MUST admin DM run `instrukt mcp list`; `instrukt mcp list-tools <server>` in DM carries admin's own speaker login (one-time sign-in for admin on `speaker_login: sign-in`), proves address and admin access, never company login.
- MUST call declaration connected only on returned catalog or proven tool call (`general/policy/grounding`).
10. Report
- MUST give each service outcome: connected with server name and tool count | declared awaiting person's first request (or one-time vendor admin trust), with how login obtained | declared unproven with failure as given | not connectable with why.
- MUST admin DM use company's words, NEVER disclose host internals or secrets.
## Outputs
- outputs = company docs commit in separate worktree naming services/uses, ready for PR/review/integration; home settings declaration per connectable service and referenced values in home secrets file; step 10 report.
## Recovery
- MUST revision refusal -> rerun step 5 and patch from returned state.
- MUST `list-tools` unreachable -> check address against service docs and correct declaration; still unreachable -> report unproven with failure as given.
- MUST call refusal naming missing value/client/acceptance -> store value (step 7) | correct declaration from schema and service docs (steps 4 to 6) | put acceptance to operator (step 6), have operator list again.
- MUST stored login refusal -> holder gives operator new value (step 7); wrong, expired or insufficient rights.
- MUST signed-in login refusal -> report service reason as given; never store signed-in login value; person signs out in company agent conversation | operator at own terminal uses `instrukt mcp sign-out --company <name> --email <address> <server>` (`instrukt mcp sign-out -h`); next request signs person in again; login rights granted by service.
- MUST service no longer answers as company -> rerun steps 3 to 9 for service -- docs may name new address/login mode.
