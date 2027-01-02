---
name: instrukt-configure
description: Configure or repair instrukt on one computer or a cluster, settle the facts shared across computers, and verify each machine's enabled module infrastructure. Routes coordination through the configured runtime when instructions are available.
license: FSL-1.1-ALv2
---

# Configure instrukt

Configure each participating computer for the developer's intended setup and
report its verified state. Use the installed CLI as the authority for command
availability and current settings. The complete skill directory can be read
from a checkout or supplied directly to an agent on each computer.

## Establish the facts

Read `instrukt -h`, relevant command `-h`,
`instrukt config get --global --json` and, in each participating project,
`instrukt config get --json`. Where instrukt's source specifications are
available, consult these contracts with `instrukt docs get`; on other
computers, use the installed command help for their supported behavior:

- project/instrukt/spec/feature/configuration/layered-configuration
- project/instrukt/spec/feature/configuration/configuration-editing
- project/instrukt/spec/feature/configuration/configuration-skill
- project/instrukt/spec/feature/configuration/agent-selection
- project/instrukt/spec/feature/work/github-apps
- project/instrukt/spec/feature/work/github-record
- project/instrukt/spec/feature/configuration/roles-and-capabilities
- project/instrukt/spec/feature/configuration/owned-files
- project/instrukt/spec/feature/runner/module-installation
- project/instrukt/spec/feature/runner/single-ingress-webhook-termination

If the binary or a required command is unavailable, report that prerequisite
for the affected work. Keep configuration success separate from
infrastructure readiness.

Keep the developer's existing choices unless their requested outcome changes
them. Ask only for unresolved facts or intent instrukt cannot supply. Settle
participating computers, each project's placement, intended module enablement
(project-only default-on `modules.todos` for adopted project repositories —
which also enables blueprint implicitly — and global-only default-on
`modules.history`; events have no separate switch and activate automatically
whenever `runner.runtime` is configured globally or on a receive-only ingress
host), the one ingress computer, the one computer that reacts to external
facts, and the operator-supplied cluster endpoint. Preserve an existing
runtime choice; an unset `runner.runtime` stays unset until the developer
chooses one for runtime-dependent work.

Offer history and todos clearly, explaining both default-on settings and their
single-layer ownership: `modules.history` is global-only and defaults on
(local history needs no NATS, while operator history demands the local NATS
server whose cluster endpoint merged search uses), and `modules.todos` is
project-only and defaults on for adopted project repositories (requiring GitHub,
making `main` integrator-only, and enabling blueprint automatically;
`modules.todos: false` opts out docs-only repos, company homes, or non-SDLC
repos and keeps blueprint off). Events activate automatically whenever
`runner.runtime` is configured in the global layer (or on receive-only
ingress), across adopted projects (including `modules.todos: false` repos) and
company homes, while plain non-runner CLI machines without `runner.runtime`
stay NATS-free. For an explicitly core-only setup, omit `runner.runtime`,
record `modules.history: false` in the global layer, and set `modules.todos:
false` in each opted-out project; existing history remains stored when
disabled. When `modules.todos` is active on an adopted repository and
`instrukt docs validate` flags unknown pending slugs from a legacy TeleClaude
workspace (`pending-slug-unknown`), assess each legacy slug against its real
remaining need before migrating it into an `instrukt` todo or removing stale
pending doc references — never blindly carry dead legacy slugs.

Prepare one brief for the participating agents containing the agreed facts and
each computer's intended result. Read each computer's machine ID, and its own
`ingress.computer` and `ingress.reactions`, from its `instrukt events status`,
and project paths from local project metadata; never invent an ID.

- `ingress.computer` is the same existing stable instrukt machine ID everywhere.
  Runtime environment identity and hostname are separate facts.
- `ingress.reactions` is the same machine ID everywhere for the one computer
  that reacts to external facts, or left out everywhere so the ingress reacts.
  instrukt does not detect computers that disagree, so compare what each
  computer's `instrukt events status` reads.
- `instrukt install` writes each participant's `nats` entry. Every events,
  merged-history, fleet or sign-in participant's `nats.cluster.url` names the
  same cluster NATS server; a computer that names none carries cluster
  messages on its own server only. Equivalent URLs may differ; verify their
  common destination.
- Record project identities and computer-local checkouts as placement facts.
  Ensure the reacting computer holds each project checkout and company home
  that declares a webhook source, with the signing values in that home's own
  secrets file, and those external procedures run in, with their published
  procedures and a chosen runtime. The ingress stores deliveries unread: it
  needs no project, company home or webhook secret, and no runtime when another
  computer reacts. Existing todo claims retain their meaning.
- When the reacting computer is another computer than the ingress, configure
  and install it, with its readers prepared, before the ingress starts
  receiving. Deliveries wait for it, but a reader of events prepared later
  starts at the stream's end and misses the facts published before it.
- After connecting a sender, have it send one delivery and look for the event.
  A sender hears only that its delivery was stored; on the reacting computer
  `webhooks` in `instrukt events status` shows what waits, which sources cannot
  verify, and what was refused with its address and reason.
- Change `ingress.reactions` or `ingress.computer` only while nothing is in
  flight: no webhook delivery waits, no participating computer's procedure consumer has entries from
  before the change left to read or settle, and the computer that reacted so
  far has settled what it accepted. Stopping intake keeps new entries from
  arriving; it does not satisfy that alone.
- Align `ingress.port` with the ingress edge. Keep the local NATS server,
  runtime, credentials, ticks and project overrides specific to each computer.
  Record signing and `llm.*` API key material through `instrukt secrets
  set` or `instrukt secrets generate` on the computer that uses it. References
  resolve only from that machine's owner-only `~/.instrukt/secrets.env`,
  including on ticks; keep secret values out of patches, briefs and reports.

Configuration management outside instrukt distributes these agreements. Each
machine's global layer remains its own; project placement uses existing homes
rather than an added routing setting. Carry credential references and masked
findings in briefs and reports, with secret values resolved only at their
declaring computer.

## Configure GitHub identities

For projects enabling todos, configure the machine's public `github.apps`
inventory and `github.project_app`, and record per-role `github_app` references
in the agents file with `instrukt config get --agents --revision` and
`instrukt config patch --agents --revision <rev>` under the GitHub Apps and
configuration-editing contracts. Reuse the project,
author and reviewer Apps already present on the installation; record their
observed App ids, slugs and stable bot account ids/node ids/logins.
For a new installation, guide the developer through creating and installing
three distinct Apps, using the actual assigned identities. The project App
maintains records, issues, bugs and the board; authoring and native review use
different Apps. Preserve the role's other capabilities and model choices.
Create each App with the permissions its work needs:

- Project App: on repositories, read and write issues, and read contents, pull
  requests, checks and commit statuses; on repositories where projects connect
  to GitHub webhooks, also read and write **Webhooks** (`repository_hooks:
  write`, which lets instrukt confirm active webhooks and redeliver failed
  deliveries, and also allows creating and changing repository webhooks because
  GitHub offers no narrower write scope); on the organization, read and write
  projects. Where instrukt creates company repositories, also read and write
  repository administration. Where a company's agent proposes knowledge through
  pull requests, the App its role selects, this one as shipped, also reads and
  writes pull requests.
- Author App: on repositories, read and write contents, pull requests and
  issues.
- Reviewer App: on repositories, read and write pull requests, issues and
  commit statuses, and read contents.

On Apps that already exist, compare the permissions of the installation itself.
A permission added to an App later takes effect on an installation only after
an owner of that account accepts it there.

Store each private key through `instrukt secrets set NAME`, with redirected
stdin or a protected input file, and put only `${NAME}` in the public profile's
`private_key`. Each computer keeps its own protected key material. Configuration
reports carry public identities and reference names. Verify the configured App
and stable bot identities, the repository installation, permission scopes and
credential issuance through the available App-authenticated operation. Report
missing command/API capabilities or credentials as incomplete setup with their
repair door; verification remains pending until observed. Board setup and repair
run automatically with reflection, including when a project has no `board`
reference yet. Preserve unrelated project fields and existing matching resources.

## Connect a project to GitHub

Follow these steps in order whenever an installation has a public ingress and
connects a GitHub-backed project (or company repository) so GitHub's webhook
messages drive instrukt immediately, failed deliveries are recovered from
GitHub's delivery list, and minute awaited reads stop for that project:

1. **Grant the project App repository Webhooks permission (the one step that
   requires a person).** Open the project App's permissions page
   (`https://github.com/organizations/<org>/settings/apps/<app-slug>/permissions`
   for an organization-owned App, or
   `https://github.com/settings/apps/<app-slug>/permissions` for a user-owned
   App). Under **Repository permissions**, set **Webhooks** to **Read and
   write**, save, and accept the updated permission on every organization or
   account where the App is installed. Tell the person what it allows:
   instrukt uses it to verify the repository webhook, list recent deliveries,
   and redeliver failed ones; because GitHub offers no narrower scope, it also
   allows creating and modifying repository webhooks. Until this permission is
   granted and accepted, instrukt keeps its minute awaited reads for the
   project.
2. **Name the same ingress and reacting computer on every participating
   computer first.** Before committing a project's `webhooks:` declaration,
   ensure every computer that adopts or syncs that project agrees on
   `ingress.computer`, `ingress.reactions` (when another computer reacts), and
   `ingress.url` in its global `~/.instrukt/instrukt.yaml` (`ingress.port` is
   configured on the ingress computer only). A participating computer without
   `ingress.computer` fails `instrukt install` once any project it adopts
   declares a webhook source. Verify agreement by comparing
   `instrukt events status` across computers.
3. **Create the secret, declare the source, and create the repository
   webhook.**
   - On the reacting computer, generate and store a dedicated secret in
     `~/.instrukt/secrets.env` via `instrukt secrets generate <SECRET_NAME>`
     (or `instrukt secrets set <SECRET_NAME>`). Keep secret values out of
     repository files, briefs, and reports.
   - In the project's `instrukt.yaml`, declare the GitHub source with
     `instrukt config patch` (e.g. `webhooks: { github: { verify: github,
     secret: '${<SECRET_NAME>}' } }`), validate with `instrukt config validate`,
     commit/integrate the change, and run `instrukt install` and
     `instrukt install --check` on participating computers.
   - In the repository's GitHub settings (**Settings → Webhooks → Add webhook**,
     or via the GitHub API), create an active webhook pointing to
     `<ingress.url>/hooks/inbound/project/<slug>/github` with content type
     `application/json`, the matching secret from `<SECRET_NAME>`, and the nine
     events instrukt reads: `check_run`, `check_suite`, `status`,
     `pull_request`, `pull_request_review`, `pull_request_review_comment`,
     `pull_request_review_thread`, `issues`, and `issue_comment`.
4. **Confirm delivery and refusal end to end.**
   - Trigger or inspect GitHub's `ping` test delivery for the new webhook and
     confirm on the reacting computer that it became a `github.ping` event,
     that `webhooks` in `instrukt events status` shows zero waiting deliveries
     and zero new refusals, and that the project is no longer listed under
     `learns_github_by_asking`.
   - Send one delivery with a false signature to the exact webhook URL. The
     ingress answers `202` (storing unread without disclosing homes or
     secrets), and the reacting computer refuses it: confirm no event was
     published and `webhooks.refused` in `instrukt events status` records
     `unauthenticated` for that address.

## Route the work

Read the coordinating computer's configured `runner.runtime`. Retrieve
`instrukt docs get general/procedure/ai-to-ai-operations --closure` for its
read-time configured environment discovery, connection and remote-task
instructions. Use those rendered operations to arrange the local work below;
each target retains its own runtime choice. Runtime execution wording lives in
that runtime's configuration entry.

When the runtime is unset, its configured route is unavailable, the procedure
cannot be retrieved or a target cannot be reached, give the developer that
computer's brief and this skill directory's location to run locally there.
Continue independent reachable work and leave that computer pending until its
report arrives. Core configuration can be completed without choosing a runtime.

## Configure agent profiles and readiness

Include this phase in every computer's local assignment. Check `instrukt config get --agents --json` for schema 5
before using these instructions. Match the configuration skill to the installed
release. Inspect `instrukt agents list` for accounts and `instrukt config show
agents` for the effective default, inherited role choices, expanded grants
and GitHub App references. Show the current choices before changing them.
Discover configured ACP instances through the
runtime. Confirm which accounts, models and reasoning settings the developer
wants to use and in what order. A profile identifies an account by `kind`
and `instance`. Put model settings on the role or on `default`.

Read `instrukt config get --agents --revision` before preparing a patch.
A list replaces the entire previous list. For example, with the two accounts
already configured and these models available, a patch can return to the
first account after trying the second.

```yaml
roles:
  builder:
    candidates:
      - {profile: work, model: large, effort: high}
      - {profile: alternate, model: general, effort: medium}
      - {profile: work, model: small, effort: low}
```

Include any choices reserved for companies with `company_only: true`.
When a company specifies profiles it can use only those accounts, in its
own order. Within each account, role order applies. A missing match leaves
the start pending. Changing effort alone cannot bypass an exhausted model.
Keep native settings beside the model, with ACP scalar settings under
`options`. Preserve unrelated roles, grants, App references and account
identities. Apply with `instrukt config patch --agents --revision <rev>
--from-file <patch>`. If stale, reread and recompute. Validate and check
the result with `instrukt config show agents`. A patch validates the full
document and stores only overrides. A changed role applies to
all its future starts, including later task firings.

For a supported harness that is not ready, guide the developer through its login
or key setup in T3 and wait for observed readiness. T3 owns agent runtimes'
provider instances and model-provider credentials. Report an unavailable
discovery or readiness surface, or unfinished setup, as an unmet prerequisite
for that computer.

For untrusted-text screening, set global `llm.screening` to a non-empty list
in the operator's preferred order, even for one endpoint. Replace the whole
list on edits. Every listed endpoint can receive the complete prompt, even
when a local model rejects it for size. Use only local endpoints for local-only
processing. Explain that each attempt can incur a charge and that independent
checks can each repeat the same fallback.

For each entry, record `url` (HTTPS or loopback HTTP, without credentials,
query or fragment) and `model`. Use plain models without built-in search or
browsing. Instrukt cannot verify this. If the endpoint needs a key, store it
with `instrukt secrets set <NAME>` and record only `${NAME}` in `api_key`.
See `instrukt config schema --global llm.screening` for the optional `timeout`
per attempt. Resolve every referenced key before enabling todos.

For voice-message transcription (`llm.transcription` in the global layer of
`~/.instrukt/instrukt.yaml`), macOS needs no manual recording: `instrukt
install` places the local speech-to-text server and writes `llm.transcription`
itself while a company home declares a connector. On Linux and in isolated
company guests, record the public OpenAI-compatible speech-to-text endpoint the
person brings (`url`, `model`, optional `${NAME}` `api_key` stored in
`~/.instrukt/secrets.env` via `instrukt secrets set <NAME>`, and optional
`timeout`; see `instrukt config schema --global llm.transcription` for its
bounds and default). Tell them that pointing `llm.transcription` at a public
endpoint sends members' voice messages off the computer, and when `instrukt`
runs inside an isolated company guest that a speech server on the host machine
is not on the guest's loopback and is reached only at an `https` address.

## Converge and verify locally

The local agent's outputs are the addressed computer's intended configuration,
its infrastructure verification and a report to the coordinating agent or
developer. Route prerequisites and observations outside that assignment back
in the report.

1. Read current global and project settings and use
   `instrukt config get --revision [--global]` for each addressed layer.
   Initialize a missing layer with `instrukt config init [--global]` as needed.
   Compare against this computer's brief and prepare only the required merge
   patch, keeping references unexpanded. Project module overrides determine
   demand independently of global defaults.
2. Apply each difference with
   `instrukt config patch --revision <rev> [--global] --from-file <file>`.
   On a revision conflict, reread and recompute the intended difference so
   concurrent settings survive. After every configuration or secret write, run
   `instrukt config validate --global` (or `instrukt config validate` for a
   project layer), ask again about what is still needed, and read back
   effective values. Keep already matching documents as they are.
3. For active modules and runner setup, use `instrukt install` to converge
   demand across adopted projects. `--module todos` (including implicit
   blueprint `graphifyy`), `--module events`, `--module history`, or
   `--module conversations` can narrow the requested installation/check scope.
   Use full convergence for withdrawal after disabling a module or unsetting
   `runner.runtime` so remaining demand is counted. Let installation own
   resource reuse, repair, ingress placement and retained consumer readiness;
   report its named prerequisites for any incomplete setup.
4. Run `instrukt install --check` with the same scope. Inspect
   `instrukt ticks status` where todos or events need scheduling, and
   `instrukt events status` for event setup or retained event findings.
   Treat matching settings and passing checks as completed work. Reuse the
   same installation command for repair after resolving an unmet prerequisite.

## Report the result

For each computer, return its identity, addressed project paths, configuration
differences or already-matching state, validation and installation/check
results, account profiles and ordered role choices, observed harness
readiness, relevant status findings and remaining repair doors. Include only
masked endpoints and credential references. Existing consumer positions and
durable work are retained by the installation contract.

Compare participating reports for agreement on the ingress, the reacting
computer, the cluster NATS server and project placement. Mark a computer complete only with its own verification;
name inaccessible computers and operator prerequisites as incomplete. Report
configuration-management distribution work separately from instrukt changes.
