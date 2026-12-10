---
source_sha256: a6f70e33228e6049c67f884d5018465e72f297c7f30c36106eb0e4a648687019
model: gemini-4-neon
---
- goal = operator's agent onboards every company alike: people address agent where they already talk, answered there from company knowledge and services under each person's own service login; repository holds reviewed knowledge, home = repository checkout on this computer, operator holds proof.
- platform onboarding = `instrukt` cockpit skill, installs instrukt, adopts repositories, sets up runtime, model profiles, GitHub Apps and computer modules; MUST route host-level changes through it.
- company onboarding = runs on existing platform, supplies company home, knowledge, messaging, services and proves business assistance (`company/procedure/assistance`); NEVER raise software building in baseline, only later on operator request (step 11).
- MUST use service's own procedure for prerequisite company setup (accounts, roles, records) where company uses service; this procedure names none.
- MUST work with human per `general/policy/onboarding`: run and verify everything, lead human-only steps one action at a time.
- NEVER pass secrets (token/key/password) through conversation; human uses runtime private secret entry -> file; store with `instrukt secrets set --company <key> <NAME> --from-file <file>`.
- NEVER name service/provider company has not named.
- MUST state only caveat once in step 1; no other claim about computer, isolation or company count.
- MUST after every configuration or secret write run `instrukt config validate` for written global | company layer and ask again what is still needed.
- preconditions = platform onboarding stands: `instrukt status --json` reports `machine.configured: true`, no `machine.findings`, selected `runtime`, `modules.features.standing_agents.available: true`; `instrukt agents list` reports configured profiles; work on target home computer; operator or their named company knower answers intake and is available for their steps.

## Steps

- onboarding or bringing existing setup in line = steps 1-10 in order, skip what stands.
- connecting/repairing onboarded company's services = step 6 -> 7 -> 8 -> 9 for touched services -> 10.
- enabling software building for onboarded company = step 11 -> 7 -> 10.

1. MUST tell operator once in one plain sentence every message company assistant answers uses AI subscription or usage configured on this computer; then ask and take answers as company facts: company name; what it does/how people work; owners, work organizers, operational area owners (business operations, HR, accounts, platform administration) with each canonical email; messaging app and workspace; services used; company's public line (what information can be shared with outsiders such as on a website or help desk vs what stays internal); whether company already has existing material (handbooks, policies, process notes, exports) to take into knowledge; GitHub account caretaker and username.
- MUST choose key from company name (short lowercase letters, digits, dashes naming company on computer), state to operator so correctable; repository = `company-<key>`, not key; key/name -> step 2, work/leadership -> 3, messaging -> 5, services -> 6.
2. MUST run `instrukt init --company <key> --name "<name>" --admin <github-username>` with `--human-involved` per `general/policy/human-involvement-recording`.
- absent repository -> instrukt creates private `company-<key>` in declared company-home GitHub organisation with common skeleton, makes named GitHub admin repository admin, checks out as home/adopted project; existing repository -> checkout only, no GitHub change, name/username unused.
- MUST if no owning organisation declared or declaration not organisation ask operator which GitHub organisation owns onboarded companies; none -> lead to create free GitHub organisation, done when its page opens; set `github.org` via `instrukt config patch --global --revision <rev>` from `instrukt config get --global --revision`, rerun init.
- MUST if project's GitHub App cannot create repositories in organisation (refusal names App, organisation, permission), lead operator one action at a time to install App on organisation | grant installation permission, done when GitHub shows installation with permission; rerun init.
- existing home on computer = no change, step stands -> next unmet step.
- interrupted command -> rerun same key, completes recorded creation.
- automatic review withheld = report names missing prerequisite on computer; correct via platform onboarding | carry open to step 10.
- MUST if repository created and GitHub admin not owning organisation member lead them to accept GitHub invitation (one action from email or GitHub notifications for `company-<key>`), done when repo opens for them; run `instrukt config validate --company <key>`.
3. MUST write company knowledge on branch in separate worktree, serving home stays reviewed default branch (`general/policy/commits`); ordinary project position, index, optional schema per `general/spec/snippet-authoring-schema`; record purpose, work, each person's business function and area ownership, documented service routes and access rules; people's names and canonical emails come automatically from computed Company Capabilities directory in committed `company.yaml`; identify every area owner in company knowledge by canonical email, record business operations, HR, accounts and platform administration owners -- route/escalate directly without duplicating directory or relying on first names.
- MUST record company's public line from step 1 in knowledge and classify each authored snippet's `visibility` under `general/policy/artifact-scope` (`internal` default; `local` computer-only operational notes; `public` only snippets written for outsiders); when company has existing material from step 1, take it in through `company/procedure/ingestion` (`instrukt docs get company/procedure/ingestion --closure`); author company-owned facts/instructions for local project selection, NEVER copy shared manuals; apply `general/policy/snippet-value-contract`, validate documents, render/check root entrypoint, commit reviewed source.
- MUST for existing flat corpus retain current outputs while owner prepares and independently reviews ordinary sources and compatible binary/workflow pins; follow shipping release upgrade guide; no automatic semantic converter or permission change.
4. MUST when company needs profiles other than computer's declare `profiles` as `instrukt config schema --company <key> profiles` shows, names from `instrukt agents list`; otherwise omit.
5. MUST run `instrukt config schema --company <key> connectors` (connector kinds/declaration fields); `instrukt config schema --company <key> connectors.<kind>` gives provider setup and app installed.
- MUST when matching kind exists prepare app from setup, lead workspace administrator one action at a time through creating/installing it with what prepared and visible completion; each provider token entered via private secret entry, store under setup's name; human done when provider shows app installed in workspace and all tokens stored.
- MUST declare connector via `instrukt config patch --company <key> --revision <rev>` from `instrukt config get --company <key> --revision`, supplying required channel `handle` (e.g. `@office`) and optional plain-language `purpose`; Slack bot scopes include `channels:read`, `groups:read`, `im:read`; adding scope to installed app -> administrator reinstalls in workspace and enters newly issued bot token.
- MUST run `instrukt config validate --company <key>`, have named missing/blank tokens entered and stored, validate again; once valid commit `company.yaml` (with `pre-commit`-rendered `AGENTS.md`) and push `main` via normal `git` -- serving checkout stays clean and CI updates `SKILL.md` on push.
- MUST recommend creating `#knowledge` channel (or designating existing channel in company knowledge) and inviting agent's channel handle so non-admin knowledge proposals land in one shared review channel from day one and cloud agents without repo access discover same route.
- MUST on Linux and in company guests (not macOS, where `instrukt install` places local speech-to-text server without asking) ask operator whether to bring public OpenAI-compatible speech-to-text endpoint (e.g. OpenAI's) for company messaging voice messages and state voice message then leaves computer; if brought -> store any API key via private secret entry (`instrukt secrets set <NAME> --from-file <file>`), record `llm.transcription` globally via `instrukt config patch --global --revision <rev>`, run `instrukt config validate --global` and ask again what is still missing; if declined -> leave `llm.transcription` unset and continue.
- no matching kind = company unreachable in messaging yet; report unfinished and continue services.
6. MUST for each used service needing company setup first run its own procedure; read `company/procedure/onboarding/service-connection` and matching guide if any in `company/procedure/onboarding/services/overview`; run for every company-enabled core service (own-procedure provisioned during onboarding and external services named in intake) -> each enabled service declared in company `mcp` config and appears in `instrukt mcp list`; each person signs in per service with own account (`speaker_login: sign-in`), canonical email matching messaging workspace.
7. MUST ensure computer publishes role `company-agent` procedure by reading `company/procedure/assistance`; if absent clone publishing docs repository, adopt with `instrukt init`, run `instrukt sync` there; then `instrukt install` -> `instrukt install --check` and `instrukt events status`; correct named unmet/unconnected items and rerun.
8. MUST in committed docs worktree run `instrukt docs render --check`; correct and commit named stale `AGENTS.md` or refused references before proceeding; push branch/open pull request.
- automatic review admitted for home -> head reviewed automatically, approving verdict wakes company repository integrator automatically; NEVER run `instrukt repo submit` in company home.
- otherwise MUST obtain independent review bound to head (`general/policy/commits`) and hand reviewed pull-request head to company repository integrator.
- integrated -> home holds default branch like any adopted project; remove unsubmitted one-off worktree (`general/policy/shared-machine-resources`); if cannot integrate yet retain reviewed worktree, report open in step 10; step 9 proof on home once it holds knowledge.
- integrator = reproduces/checks root entrypoint only; skill/catalog updates from compatible released shared publication workflow under bounded writer contract in `general/policy/commits`.
- MUST arrange target source conversion/workflow adoption with owner before replacing previous outputs; inspect actual Actions result and installed output after publication; missing identity/source finding remains open in step 10, preserve prior outputs.
- NEVER write other company's repository under this authority; no all-company release gate.
9. MUST with company person present have them address agent where they talk and inspect proof:
- answer arrives same conversation nowhere else.
- capability answer names company's connected services and explains in plain business language it keeps and updates company knowledge as source of truth (helping them use and build on it across channels), claiming no unconnected tools/services and exposing nothing of instrukt's internals.
- each service with person's sign-in: request needing service answered via existing login | DM sign-in link, person signs in, same turn answers | pending sign-in answer, person signs in then asks again and answered; each = success.
- each stored-login service: request under person's login answered.
- person hears only own world/words: unreachable or refusing service, sign-in to complete; no instrukt commands, settings, references or diagnostics.
- MUST correct any other outcome and repeat affected proof before company's people start (`general/policy/grounding`, confirmation only for inspected claims).
10. MUST report to operator in their words: company home/repository and created vs existing, messaging/state, each service outcome from `company/procedure/onboarding/service-connection`, each step 9 outcome, every open step and what it waits on.
11. MUST enable software building only when operator asks for software/apps for onboarded company; skip each part already standing, rerun changes nothing more.
- MUST ask operator which company-owned GitHub organisation software starts in; none -> lead creation of free GitHub organisation, done when page opens. Record in company knowledge per step 3 building enabled, software repository starting organisation and people reach coding assistant via own app in messaging workspace; run step 8; skip if knowledge already says so.
- MUST declare second connector `tech`, same kind as messaging connector, with required channel `handle` (e.g. `@tech`), optional `purpose`, `role: technical-coordinator`, `admit: admins_only`, `session_scope: conversation` (each direct message and channel thread -> own session with coding assistant); prepare/install per step 5, own app in company workspace, one action at a time with workspace admin, own tokens via private secret entry under own names; after `instrukt config validate --company <key>` passes commit `company.yaml` (with `pre-commit`-rendered `AGENTS.md`) and push `main` via normal `git`; skip if `instrukt config get --company <key> connectors.tech` shows declared and `instrukt config validate --company <key>` reports nothing for it.

## Outputs

- private company repository created | existing, checked out as home on this computer, adopted project with validated settings.
- company knowledge including services rendered/reviewed/handed to own repository integrator | reported open.
- messaging connector declared and connected | reported unfinished; services declared.
- step 9 proof and step 10 report; if building enabled, software organisation recorded in knowledge and coding assistant connector declared.

## Recovery

- MUST if message unanswered correct cause named by `instrukt events status`, have person address agent again.
- MUST if person turned away compare connector to kind setup in `instrukt config schema --company <key> connectors.<kind>`, correct differences; if matches report person to operator.
- MUST if service request fails person hears only service unreachable/refusal or pending sign-in; run `instrukt events status`; company's own servers served outside any session only -> lead operator to run `instrukt mcp list-tools <server> --company <key>` in own terminal (one action, prepared command, done when output supplied); act on named issues using recovery in `company/procedure/onboarding/service-connection`, report what neither names as open; sign-in not kept -> repeat with account whose address messaging workspace shows.
- instrukt diagnostic reached person = affected proof fails; MUST report to operator with exact words person given.
- MUST if rendering check fails correct named file/reference, commit and rerun step 8.
