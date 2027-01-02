# Upgrading instrukt

## 0.1.0

### Immediate GitHub webhook reactions and lost-delivery recovery

Projects connected to GitHub by a confirmed active repository webhook now act
on incoming GitHub messages within seconds (coalescing bursts), recover failed
deliveries from GitHub's own delivery list every few minutes using uncharged
conditional requests, and stop making minute awaited reads. Unconnected
projects keep their minute awaited reads unchanged, and the half-hour safety
sweep remains active.

1. **Grant the project GitHub App the Webhooks permission.** Open your project
   App's permissions page
   (`https://github.com/organizations/<org>/settings/apps/<app-slug>/permissions`
   or `https://github.com/settings/apps/<app-slug>/permissions`), set
   **Repository permissions → Webhooks** to **Read and write**, save, and
   accept the updated permission on each organization or account where the App
   is installed. GitHub requires this permission to list and redeliver webhook
   deliveries (and because GitHub offers no narrower write scope, it also
   allows creating and modifying repository webhooks). Until it is granted and
   accepted, projects keep their minute awaited reads without failing CI
   observation.
2. **Connect projects and align ingress settings across computers.** Follow
   **Connect a project to GitHub** in `skills/instrukt-configure/SKILL.md` so
   every participating computer agrees on `ingress.computer`,
   `ingress.reactions`, and `ingress.url` before declaring `webhooks.github`,
   then confirm both GitHub's `ping` delivery and a false-signature refusal.

### Webhooks are verified on the computer that holds their project or company

The ingress now stores every webhook delivery unread, and the computer that
reacts to external facts (`ingress.reactions`, or the ingress when that is left
out) verifies it. A sender always hears that its delivery was stored. What was
refused, and why, shows under `webhooks` in `instrukt events status` on the
reacting computer. `instrukt install` migrates `state/instrukt.db` to schema
version `82`. An installation without `webhooks:` and without an ingress has
nothing to do.

1. **Name the verification scheme in every source, before you update.** `verify`
   is now required, and a source has to fit one of these forms. The earlier
   version accepts them too. A document that still has an earlier form is
   invalid as a whole after the update: a company's chat stops with it.

   | Earlier declaration | Write |
   | --- | --- |
   | No `verify`, or `verify: native`, without `name` and `name_from` | `verify: native` |
   | No `verify`, or `verify: native`, with `name` or `name_from` | `verify: hmac-sha256` and `header: X-Hook-Signature`, the rest unchanged |
   | `verify: hmac-sha256` without `name` and `name_from` | Add `name`, or `name_from` with the field that names the event. The sender's whole document then is the event's data |

2. **Adapt procedures that read events of a source with a fixed `name`.** Their
   data is no longer the sender's JSON object. It has `content_type` and the
   body as it was sent, in `body`, or in `body_base64` when it is not text. A
   source that also declares `subject_from` keeps the object.
3. **Bring the homes to the reacting computer.** Each project or company that
   declares a source has to be there, with the source's secret in
   `~/.instrukt/secrets.env` for a project and in the company's own
   `secrets.env` for a company. If the ingress reacts itself, they are already.
4. **Update the reacting computer first, then the ingress**, each with
   `instrukt install`. Until the ingress is updated it verifies as before with
   what it holds. Once it is, deliveries wait for the reacting computer for up
   to a week. Installation names a source that cannot be verified, and a
   cluster NATS server whose `max_payload` is below the default of 1 MiB. A
   larger delivery is answered `413`; it never became an event before either.
   Where that server limits what each computer's key may use, allow the ingress
   and the reacting computer to provision and use the stream `INSTRUKT_INBOUND`
   with its subject `instrukt.inbound.deliveries`.
5. **Send one delivery from each source and look for its event.** On the
   reacting computer, `webhooks` in `instrukt events status` shows no waiting
   delivery and no new refusal.
6. **Clear the ingress.** When it is not the reacting computer, remove the
   webhook secrets from it, and each project or company that was there for its
   webhooks alone. Replace a secret that should never have been on it.

### Dependency updates settle through `runner.dependency_update_waiting`

The runner now emits state event `runner.dependency_update_waiting` (reasons
`failing`, `held`, and `stalled`) per dependency branch in place of
`runner.dependency_failing`. `sdlc/procedure/lifecycle/integrate` subscribes to
both event names during rollout so mixed-version computers continue waking the
integrator without interruption.

1. **Label held updates with `needs-agent` in bot configuration** (such as the
   shared Renovate preset in `InstruktAI/workflows`) when breaking or held
   dependency pull requests should wake the integrator immediately on green
   checks instead of waiting for the 7-day stall safety net.
2. **Grant `pull_requests: read`, `issues: read`, and `contents: read` to the
   project GitHub App** (the `Operation::ReviewRead` permission set) on
   repositories without `review.automatic` enabled if you want `held` and
   `stalled` PR detection; CI-only installations satisfying `Operation::Observe`
   already have `contents: read` and need `pull_requests: read` and
   `issues: read` added. Without them, dependency-branch CI failure detection
   continues unchanged.
3. **Declare `project/<slug>/spec/dependency-update-focus`** in any repository
   where specific dependency-update branches or groups belong to a dedicated
   project procedure (such as a custom image upgrade procedure).

### A build computer uses the home computer's todo list

A computer with `runner.build_computer: true` now works with the todo list of
the developer's home computer, for every project that one has. Todos such a
computer recorded for the same project before are no longer listed or started.
They stay in its record.

1. **Update every computer of the developer.** A computer on an earlier version
   does not answer the new questions, and commands on the list are refused
   until it does.
2. **Run `instrukt install --check` on each build computer.** It names open
   todos that are only there. Create anew on the list what is still wanted.

### A build computer takes a todo without a check first

A computer with `runner.build_computer: true` now takes todos of every project
whose code it has, and fetches a missing project through its runtime and
publishes it automatically before taking todos for it. Nothing finds out first
whether it can do the work. A result of not ready no longer keeps todos away
from it. `instrukt fleet readiness`, `check`, `ready` and `not-ready` are gone.

1. **Remove an override of `roles.build-preparer`** from `agents.yaml` if you
   have one. It stays valid, but the role is no longer shipped and no procedure
   uses it. The thread of that agent can be archived.

### The runner service on a Mac runs without launchd's throttle

The runner's launchd definition now names a process type, so macOS no longer
holds the runner and its self-update build below other work. A self-update
does not replace a changed definition of the service it runs in: the runner
restarts on the new version, still throttled, and the update is reported as
failed because the definition changed. On each Mac that keeps the runner
service, once this version is installed:

1. **Run `instrukt install`.** It writes the definition and restarts the
   runner under it.
2. **Verify** with `instrukt install --check`, which then reports nothing
   unmet for the runner service.

### Catalog entries install the skill's folder alone

A skill's entry in `.claude-plugin/marketplace.json` now names
`./skills/<name>` as its source. Earlier renderings named the repository's
root, and Claude's client then installed every file of the repository,
documents marked `visibility: local` included. For each repository that
already publishes a skill:

1. **Render its skills with this version.** The entry changes and its version
   rises by one, also when no document changed. Until that rendering is on the
   default branch, new installations still receive the whole repository.
2. **Have members update the plugin**, with `claude plugin update
   <name>@<catalog>` where it does not update by itself. The update installs
   the narrowed plugin beside the earlier copy, which the client marks as
   unused in its plugin cache. Remove that copy where it holds a document that
   should not be there.

### The company's agent can check off a Slack message

On request, the agent now places a reaction, by default a check mark, on one
Slack message (`instrukt company react`). The app needs the bot scope
`reactions:write` for it. A newly created app has it. An existing connector
keeps serving; until its app is granted the scope, `instrukt events status`
names what is missing and a requested reaction fails. For each Slack app that
already exists:

1. **Prepare the change.** `instrukt config schema --company <name>
   connectors.slack` shows the current manifest and setup.
2. **Have a person who may manage the workspace's Slack apps grant the scope.**
   They open the app on `api.slack.com/apps`, add `reactions:write` to the bot
   token scopes under **OAuth & Permissions** and reinstall the app to the
   workspace.
3. **Replace the bot token only when Slack shows a different one.** Its holder
   enters it with `instrukt secrets set <NAME> --company <name>`, using the
   name that `bot_token` refers to. Do not send it in a message.
4. **Verify.** The finding clears by itself once Slack reports the scope. Then
   have the agent check off a test message and look at that message in Slack.
   A check mark in the agent's reply does not show that it worked.
### The company's agent can write first in Teams

The agent now finds members and channels in Microsoft Teams and writes to them
on its own account: a greeting, an alert, a question whose answer comes back.
An existing connector keeps answering without any change. What needs a new
consent is refused and names it until the consent is there. For each Teams
connector that already exists:

1. **Prepare the change.** `instrukt config schema --company <name>
   connectors.teams` shows the current app package and setup.
2. **Have a tenant administrator grant `Chat.Read.WhereInstalled`** as a
   Microsoft Graph application permission on the bot's Entra application. It
   lets the app read the chats it is installed in, its own personal chats
   included. A first message (`--first`) and a question whose answer comes back
   (`--reply-to-me`) need it.
3. **Publish the new app package and renew it in each team.** It adds the
   `ChannelSettings.Read.Group` consent, which a team owner gives. Channels are
   found only in teams that have renewed it. Private and shared channels stay
   out of the agent's reach.
4. **Install the app for the people the agent is to reach.** A Teams
   administrator can install it for everyone. Without it the agent cannot write
   to someone first.
5. **Verify.** `instrukt company channels --company <name> --connector
   <connector>` lists the channels. Have the agent send a test question with
   `--reply-to-me` to a colleague who agreed to it, and check that their answer
   comes back.

### The company's agent can set up a channel per customer

On request, the agent creates or adopts one public channel per customer in the
company's Slack workspace and invites the company's own people
(`instrukt company customer-channel`). It is off until a company wants it, and an
existing app needs no change until then. For a company that wants it:

1. **Let the company decide.** Every full member can find and read a public
   channel. The company chooses who is invited: everyone, or the people it names.
2. **Grant the scopes.** A person who may manage the workspace's Slack apps opens
   the app on `api.slack.com/apps`, adds `channels:manage` and `channels:join` to
   the bot token scopes under **OAuth & Permissions** and reinstalls the app. When
   Slack then shows another bot token, its holder enters it with `instrukt secrets
   set <NAME> --company <name>`.
3. **Turn it on** with `connectors.<name>.customer_channels` in the company's
   settings: `[members]` for everyone, or a list of email addresses.
4. **Verify.** `instrukt events status` names no missing scope.

### Company guest applications run an installed manager

The service of a company guest application now runs a root-owned copy of
`hosting/guest-app.sh`, and the manager works in the company home as the
company account. On a guest where an application was already deployed:

1. **Hand the applications directory to the company account.** Earlier versions
   left `<company-home>/.instrukt/apps` owned by root. Stop work in the company
   home, confirm that `.instrukt` and `.instrukt/apps` are directories and not
   links, and run `sudo chown -h company:company <company-home>/.instrukt/apps`.
   Adding or retiring an application needs this.
2. **Deploy each application again** with its current archive and digest
   (`ops/procedure/guest-applications`), so its service uses the installed
   manager.

### The company's agent welcomes a person who joins the Slack workspace

The Slack app has to receive the notice that a person joined. A newly created
app does. For each Slack app that already exists, a workspace administrator
opens it on `api.slack.com/apps`, adds the bot event `team_join` under **Event
Subscriptions** and saves. The app keeps its scopes and tokens. Until then the
welcome starts as before: when an administrator asks for it, or when the person
writes to the agent.

### Native `cloudflared` tunnel service and global schema v19

Outbound Cloudflare Tunnel supervision (`ingress.tunnel`) now runs the native
`cloudflared` binary under `systemd --user` (Linux) or `launchd` (macOS)
through `instrukt install`, retiring the Docker container supervisor and the
`ingress.tunnel.image` key. Global `~/.instrukt/instrukt.yaml` advances from
schema `18` to `19`, stripping `ingress.tunnel.image` automatically during
`instrukt install` and `instrukt backup restore` while preserving
`ingress.tunnel.token` and `ingress.tunnel.metrics_port`. In `instrukt events
status --json`, `ingress.tunnel` replaces Docker-specific `container`,
`container_running`, and `image` fields with `service`, `scheduler`, and
`service_running`.

On any machine that previously ran the Docker `cloudflared` tunnel container:

1. **Install native `cloudflared` (`2025.4.0` or later)** onto an absolute
   directory on `PATH` so `--token-file` is supported.
2. **Stop and remove the previous owned Docker tunnel container** before
   converging the native service so the old container does not hold a duplicate
   tunnel attachment or bind-mounted metrics port. Confirm the container has
   labels `instrukt.managed=true`, `instrukt.resource=tunnel` and an
   `instrukt.home` value matching the absolute path of the home being upgraded.
   Remove only that container with `docker rm -f <verified-container-id>`.
3. **Converge and verify:** run `instrukt install`, then confirm
   `instrukt install --check` and `instrukt events status` report the native
   tunnel service running and ready (`ready: true`).

### Host-scoped `ops` domain and `installation.guest`

Host-operator playbooks (`hosting`, `migration`, `onboarding`, `security-officer`,
`fleet-operations`, and `suspend-and-offboard`) now live in the in-repo `ops`
domain (`publish: host`), and installation maintenance procedures
(`installation-inspector` and `breaking-release-upgrade`) moved from `sdlc` to
`general/procedure/maintenance/installation/`. Standard host installations
require zero flags and publish `ops` automatically. On **already-provisioned
company guest VMs**, set `installation.guest: true` once in
`~/.instrukt/instrukt.yaml` (`instrukt config patch --global` with
`installation: {guest: true}`) and run `instrukt install` (or `instrukt sync` if
a local checkout owns platform domains) so `ops` is retracted and stays excluded
across future installs and self-updates.

### Agent CLIs receive long documentation reads whole

Agent CLIs cut long command output, so agents could miss part of a
documentation read. Every `instrukt docs get` now opens with the size of its
text. Raising the limit is a setting of each agent CLI, which an upgrade
leaves as it is. On each existing computer, ask your agent to open the instrukt skill of
this release and carry out "Let agents receive whole documents". A script that
reads `instrukt docs get` output finds one more `# ` line at its start.

### Rebased `0.1.0` `edge` schema floor

Pre-1.0 historical migration towers below the `0.1.0+edge.759bb97e1b24` fleet
baseline are retired. Any store or configuration document older than the
rebased floor fails closed rather than migrating in place:

| Owned surface | Minimum supported floor | Current schema |
| --- | --- | --- |
| `state/instrukt.db` | `62` (retains migrations `63`–`71`) | `71` |
| Global `~/.instrukt/instrukt.yaml` | `17` | `19` |
| Project `instrukt.yaml` | `8` | `9` |
| Company `company.yaml` | `7` | `12` |
| Dedicated help-desk store `state/helpdesk.db` | `1` (retains migrations `2`–`4`) | `4` |
| Agents `~/.instrukt/agents.yaml` | `5` (overrides-only) | `5` |
| Published docs index `state/index.yaml` | `4` | `4` |

1. **Hosts already on `0.1.0+edge.759bb97e1b24` or later** (state DB `>= 62`,
   global config `>= 17`, agents `v5` or absent, index `v4`) upgrade cleanly in
   place through the normal installer and `instrukt install`.
2. **Hosts below the floor** must first step through the pre-rebase
   bridging commit (`8d18b7c61eba3c83de1412b0ac803296f454a4fb`): install that
   build, run `instrukt install`, confirm `instrukt install --check` is clean,
   and then upgrade to current `edge` (or reinstall fresh if no local state
   needs preserving).
3. **Stale `state/index.yaml` below v4:** remove `~/.instrukt/state/index.yaml`
   and re-run `instrukt sync` in adopted repositories.
4. **Committed repository documents below the floor** (`instrukt.yaml` `< 8` or
   `company.yaml` `< 7` in other repositories or older branches) are now
   refused without automatic conversion; migrate them with the bridging commit
   or update them directly to the current schema.
5. **Retired satellite stores and orphan bookkeeping files:** automatic
   consolidation/removal of `state/review*.db`, `state/requested-review.db`,
   `state/history-requests.db`, `state/thread-retention.db`,
   `state/company-replies.db`, `state/connector-read-back.sqlite`, and
   per-company `.instrukt/knowledge-proposals.db` is retired. Any leftover
   `state/agents-deployment.json`, `state/runner-service.json`, or retired
   satellite files remaining on already-migrated hosts are inert and may be
   deleted safely. Earlier `backups/pre-migrate-*` copies that still hold
   pre-v56 plaintext credentials continue to be detected and encrypted in place
   by `instrukt install`.

### Inbound shared-mailbox email responders and `state/helpdesk.db` v4

Company homes gain optional `email_responders` configuration in `company.yaml`
(no `company.yaml` schema version bump), and standalone company service MCP
`login` entries are admitted without `credential`, `speaker_login: sign-in`, or
`allow_in_jail: true`. `state/helpdesk.db` migrates forward additively from v3
to v4 during `instrukt install` (adding `email_responder_messages` keyed by
`(company, mailbox, provider_message_id)` and `email_responder_cursors` keyed
by `(company, mailbox)`), with an automatic pre-migration backup under
`backups/pre-migrate-*`.

1. **Stop automatic sending.** Set `mode: draft` or `enabled: false` on the
   responder in committed `company.yaml`. The host checks these settings
   immediately before sending. A configuration change cannot recall a send
   already submitted to the mailbox provider. Completed draft-only replies
   remain drafts if you later enable automatic sending.
2. **Plan for rollback.** A v3 binary refuses the v4 store, including existing
   visitor help-desk operations. Keep a v4-capable release to preserve current
   data. If a downgrade is necessary, stop the runner and preserve newer work
   before restoring the matching pre-migration snapshot. Remove
   `email_responders` and check that MCP login settings are compatible with
   the older binary. Restoring a snapshot also rolls back local delivery
   receipts. Reconcile mailbox activity before re-enabling automatic sending.

### Company `company.yaml` v12 and `state/helpdesk.db` v3 (public visitor assistance)

Company schema v12 adds `admit: public_visitors`, optional per-connector
`procedure` overrides on `public_visitors` connectors, and visitor-assistance
settings under `helpdesk` (`assistant_name`, `owner_name`, `daily_message_cap`,
`quiet_window`, `verification_ttl`, `procedure`, `handover`,
`customer_lookup`). Existing v7–v11 `company.yaml` documents convert forward in
memory without manual edits. `state/helpdesk.db` migrates forward cleanly from
v1/v2 to v3 during `instrukt install` (adding `helpdesk_channels`,
`helpdesk_verification_tokens`, `helpdesk_email_throttles`,
`helpdesk_daily_usage`, and `helpdesk_processed_messages`).

### Shipped Claude choices move to Opus 5.6 and Sonnet 5.6

Every shipped `claude` profile candidate now names Claude Opus 5.6 where it
named Opus 5.5, and Claude Sonnet 5.6 where it named Sonnet 5.5, at the same
effort and in the same place in its order. The company-only `kiro` and
`opencode` candidates stay on their 5.5 models. An `agents.yaml` of your own
keeps the candidates it sets.

1. **Check that your runtime offers both models.** Update T3 Code and Claude
   Code if `claude-opus-5-6` or `claude-sonnet-5-6` is missing from its models.
2. **Check data retention.** Claude Opus 5.6 requires 30-day data retention
   unless your organization is eligible to use it with zero data retention.
   If it is not, keep Claude Opus 5.5 by naming it in your own
   `roles.<role>.candidates` with `instrukt config patch --agents`.

### Shipped roles no longer list Claude Fable 5.2

Shipped roles that listed Claude Fable 5.2 now list Claude Opus in its place.
An `agents.yaml` of your own keeps the candidates it sets. To keep Fable 5.2 in
a role, name it in your own `roles.<role>.candidates` with
`instrukt config patch --agents`.

### Review the thread retention window before upgrading

Check `runner.purge_finished_after` in the global configuration before the
upgraded runner starts. A duration left in the file after an earlier release
rejected it can now enable deletion. Set it to `off` if you are unsure.
An omitted setting stays off.

Use `instrukt config schema --global runner.purge_finished_after` to check
the units and `instrukt config validate --global` to check the chosen value.
The same window applies to dialogue and background work. A short window
can allow deletion of existing threads on the next maintenance pass.
Keep an independent runtime backup if you need to resume those threads.

To stop further selection or before returning to an older release, set
the window to `off` and validate the global configuration. Changing the
setting or reverting the binary cannot restore deleted runtime threads.
Captured dialogue preserves text only.

### Feature intake by the todo owner

The `todo-owner` role handles feature intake and continues through design
and build. It keeps its starting model throughout the todo. Its shipped
Claude candidate is Opus 5.6 at high effort.

1. Check `roles.todo-owner.candidates` with `instrukt config show agents`.
   Existing overrides under the retired `roles.todo-orchestrator` key apply
   to `roles.todo-owner`. If your file names both keys, instrukt refuses it.
   Combine your settings under `roles.todo-owner` before upgrading.
2. Use `instrukt config patch --agents` to change the owner's candidates.
   The separate `intaker` role is no longer shipped. You can remove a local
   `roles.intaker` entry. It remains valid, but no procedure uses it.

### Bug diagnosis by the todo owner

The `todo-owner` writes the diagnosis and records an independent peer's
challenge and the answers in the `diagnosis` artifact. Existing stamps remain
readable without a database migration.

1. Remove calls to `instrukt todo stamp --diagnosis-settled` from local
   automation. The `diagnosis_settled` field is gone from the JSON ledger.
   Consult the diagnosis for the outcome. Use `--diagnosis-unresolved` only
   when the cause remains unresolved and the todo needs a hold.
2. Check any `roles.diagnoser` entry in `agents.yaml`. The shipped workflow
   no longer dispatches that role. A local entry still loads, but omitted
   class, grants and candidates now come from `default`. Remove the entry
   if unused, or check its effective grants with `instrukt config show agents`.

### Disk headroom for unattended work

1. After completing the pre-upgrade checks for this release, install the
   published binary through the installer and run `instrukt install` on
   each computer (global configuration must already be at schema version `17`
   or newer; hosts below the floor step through the bridging commit above
   first). Existing settings survive. No project or company document needs
   editing.
2. Check `instrukt config get --global runner.disk_headroom_floor` for the
   effective floor in GiB. To override it, use `instrukt config patch` on
   the global layer. The runner can defer new unattended work immediately
   after upgrade, including on computers without remote backup.
3. For push alerts, check event transport and the notification route in
   `instrukt events status`. Match a disk alert's occurrence to the latest
   stall on the emitting computer before using its directory references.
   Pickup resumes automatically when all monitored volumes reach the
   recovery mark.

For a downgrade, preserve subsequent changes and restore a global document
compatible with the older binary from the pre-migration backup. Reconcile
later edits before resuming the service. Keep the local event history.

### MCP requests use the speaker's own access

The `--obo` option is retired from `mcp list-tools` and `mcp call`. Both
commands reject it before contacting the service, including for workspace
administrators. Existing audit records and saved logins remain in place.

1. At workspace version `0.1.0`, `edge` is the only release tag. No stable
   release has exposed `--obo`. Announce the removal to script and agent
   maintainers in the delivery PR and release notes. Keep the option
   available from that notice through the last compatible edge build.
   Confirm affected callers have migrated before shipping this removal
   in the next edge build.
2. Stop requests that depend on a colleague's connection. Have that person
   make a fresh request with their own access. Simply dropping the option
   can run the action under the wrong login. For role checks, sign in with
   a dedicated test account and sample data.
3. If rollback is necessary, pause affected automation first. The previous
   release can use another member's connection again. Keep those requests
   disabled until the corrected release is in place.

### Machine MCP access for custom focused roles

Before upgrading, review the effective grants in `instrukt agents list`,
including the bundles each focused role uses. A focused role bound to the
platform with `mcp-access` at `own` gains access to machine servers, including
existing static logins, without a new consent prompt. Remove unintended
grants or disable the affected servers before activation. The shipped
focused roles receive no new grants.

For containment, stop affected callers and withdraw their access. Before
reverting, use the upgraded CLI in machine scope to run
`instrukt mcp sign-out <name>` for each affected interactive login. This
also cancels pending sign-in. Revoke provider access or rotate static
credentials and review activity at the provider. Remove global server
`sign_in` settings before running an older release. Revocation cannot
recall data already returned or undo completed operations.

### Breaking edge transition to explicit role models

**Before release.** Publish this deprecation and migration notice in the
delivery PR. Serve the existing flags and format from that notice through
the last compatible green edge build. Before merging, the release owner
records that build identity and confirms in the release communication that
known script, editor and agent consumers have migrated or handle both
formats. Extend the window on the old build if consumers need longer.
Green main can reach unattended edge installations immediately. If a
stable version ships the old interface first, keep serving it for a
documented deprecation window and reserve removal for a major release.

1. Remove `--agent` and `--tier` from `todo create` and `todo update` now.
   After cutover either flag fails. Drop the optional agent line and agent
   preference field from todo display parsers. There is no replacement
   task flag. Previously pinned tasks, including scheduled work whose
   instructions name a provider, use the applicable role for new starts,
   worker assignments and future firings. Instructions stay intact. Review
   scheduled work and company routes before deliberate rollout. A role edit
   affects every user of that role.
2. Follow the normal installer and `instrukt install` path. On deliberate
   upgrades use `instrukt install --check` to inspect pending work first.
   Hosts still carrying agents schema 4 or a database below schema 62 must
   first step through the pre-rebase bridging commit documented above; direct
   v4 agents conversion is retired past the `0.1.0` `edge` floor.
3. Branch automation on `schema_version` from `instrukt config get --agents
   --json`. In `config show agents` and `agents list`, replace `default.order`,
   `default.tier`, `roles.<role>.order`, `roles.<role>.tier` and
   `profiles.<profile>.<light|standard|strong|premium>` lookups with
   `default.candidates` and `roles.<role>.candidates`. Each item carries
   `profile`, `model`, optional `effort`, native settings and optional
   `company_only`. Profiles retain `kind` and `instance`. Read literal
   dotted paths such as `roles.builder.candidates.0.model`, fetch
   `config get --agents --revision` and replace complete lists via
   `config patch --agents --revision <rev> --from-file <patch>`.
   Confirm inherited lists with `config show agents`. Refresh both
   `instrukt` and `instrukt-configure` skills and the agents editor schema
   from the matching release before editing.
4. For `events bind --reserve --json`, retain the token and key, respect
   `start_allowed` and read `selection` instead of `preferences`. The
   selection fields are unchanged on reservations and native attempts.
   Historical captures may lack a selection. Never infer permission to
   start from that absence.

**Recovery.** If backup or validation fails, repair the reported cause and
rerun installation. A committed database migration can precede a failure
converting a file. Keep the backup and completed-step notices and prefer
forward repair. For rollback, stop dispatch, preserve newer work separately
and restore a matching pre-upgrade home, protected secrets and compatible
release together. Reconcile later work, claims, outstanding native keys and
role routes before restarting. Never run the earlier reader against the new
database, downgrade encrypted records in place or replay an uncertain start.
An alternate-directory archive extraction checks bytes only. Restoring to
the live home runs the upgrade boundary.

### Workspace source records (`.meta.yaml` schema v2) and retirement of `--promoted`

Living-workspace envelopes (`~/.instrukt/workspaces/{global,project/<slug>}/<name>/.meta.yaml`,
including retained removals under `.removed/`) advance from `schema_version: 1`
to `schema_version: 2`, replacing the flat `promoted` breadcrumb list with the
structured `sources` record written by `instrukt workspace record` (`--note`
for extractions or `--repo` + `--revision` for repository reads). The
`instrukt workspace update --promoted` flag is removed.

1. **Upgrade through `instrukt install`.**
   Before any other command reads a version 1 workspace envelope, run
   `instrukt install`. `instrukt install --check` reports any pending version 1
   workspace envelopes; `instrukt install` copies them into
   `~/.instrukt/backups/pre-migrate-<time>/` alongside any other pending state
   and converts each live and retained envelope once to `schema_version: 2`.
   Any non-empty `promoted` list is carried forward losslessly as one
   unknown-source extraction entry (`handled_at` unknown).
2. **Use `instrukt workspace record` for future extractions and repository reads.**
   Replace any automation or habits invoking `instrukt workspace update --promoted`
   with `instrukt workspace record <slug> --note <path> --produced <id>...`.

### Event-driven GitHub observation, outside-call accounting, and `runner.sweep` (state v55, global config v16)

GitHub CI observation, automatic pull-request review and co-review observation,
company proposal opening, todo reflection inbound reads, and verdict
publication no longer poll GitHub for everything every minute. They ask about
what a next step waits for with requests GitHub does not charge while nothing
changed, and read the rest when a webhook names it or at a slower safety sweep
(`runner.sweep`, default `30m`, minimum `1m`). Every call is counted
(`outside_calls` in `instrukt status`), and an allowance with a fifth or less
remaining raises one alert per window.
This release advances `state/instrukt.db` from schema version `54` to `55`
(adding `outside_call_counts`, `outside_allowance_marks`, `read_heads`,
`review_publications`, and `wakeups.last_sweep_at`) and global
`~/.instrukt/instrukt.yaml` from schema version `15` to `16` (adding global
`runner.sweep`).

Complete these steps in order for each serving host and GitHub-backed project:

1. **Upgrade the host through the authorized release and install path.**
   Install the published release binary through the installer and run
   `instrukt install`. `instrukt install` writes a pre-migration backup under
   `~/.instrukt/backups/pre-migrate-<time>/`, migrates `state/instrukt.db`
   from `54` to `55`, migrates global `~/.instrukt/instrukt.yaml` from `15` to
   `16`, and restarts the runner service onto the new binary.
2. **Optional: let GitHub send its changes, with a repository webhook per project.**
   No project needs this. The runner service asks GitHub about once a minute
   for what it is waiting for: the CI of a waiting integration candidate, the
   CI of the newest commit on main, and the open pull requests. While nothing
   changes that costs a few requests an hour of GitHub's allowance. Everything
   else, such as an edited issue or a review comment, it learns at the sweep.
   A webhook makes both faster, and it needs an ingress GitHub can reach:
   - Declare a `webhooks.github` entry in project `instrukt.yaml` (using
     `instrukt config patch`) with `verify: github` and `secret: '${<SECRET_NAME>}'`
     (storing `<SECRET_NAME>` via `instrukt secrets set <SECRET_NAME>`).
   - In GitHub Repository Settings → Webhooks, point the webhook at your
     ingress URL for `/hooks/inbound/project/<project>/github` with content
     type `application/json`, the matching secret, and subscribe to these nine
     GitHub events:
     `check_run`, `check_suite`, `status`, `pull_request`,
     `pull_request_review`, `pull_request_review_comment`,
     `pull_request_review_thread`, `issues`, `issue_comment`.
   - Run `instrukt sync` in the project checkout to register the updated
     project configuration, then run `instrukt install` so the host provisions
     and activates the webhook receiver route and the `change-notices` durable
     consumer.
3. **Keep `runner.sweep` at its default of `30m`.**
   It decides only how soon the runner learns what it is not waiting for when
   no webhook tells it. If that is too slow for you, declare a shorter global
   sweep (for example `10m`; minimum `1m`) in
   `~/.instrukt/instrukt.yaml` by reading the current revision with
   `instrukt config get --revision --global` and applying
   `instrukt config patch --global --revision <rev> --yaml 'runner: {sweep: 10m}'`.
4. **Verify call counts and source coverage.**
   - Run `instrukt status` (or `instrukt status --json`) and inspect the
     `outside_calls` section to confirm that charged GitHub calls stay near
     zero between sweeps while nothing changes, and that no
     `nearing_allowances` entry appears.
   - Run `instrukt events status`. `learns_github_by_asking` says which
     projects GitHub's events do not reach, why, and how long a change can
     take to be noticed there. With a webhook configured, confirm that the
     `change-notices` cluster consumer is healthy.

### Verified MCP issuer-proof profiles and signed-return relay (schema v54)

MCP speaker OAuth sign-in (`speaker_login: sign-in`) now pins one issuer-proof
profile (`named_return`, `signed_return`, or `accepted`) on every pending
sign-in and supports negotiated OpenID Connect hybrid signed returns
(`response_type=code id_token`) relayed from the browser fragment via
same-origin `POST` on the ingress sign-in receiver
(`project/instrukt/spec/feature/runner/mcp-access`).

Complete these steps in order across a multi-computer fleet:

1. **Upgrade the ingress computer first.**
   Install the published release binary through the installer and run
   `instrukt install` on the computer serving `instrukt webhooks serve` before
   upgrading runners that initiate signed-return sign-ins. An older ingress
   receiver answers the browser relay's `POST` with `405` (fail-closed, no
   exchange) until upgraded. `SignInReturnEntry` on `INSTRUKT_SIGN_IN` is
   additive: entries written by an older receiver deserialize as `query`
   returns without an `id_token`.
2. **Upgrade remaining runner hosts through `instrukt install` (schema v54).**
   `instrukt install` writes a pre-migration backup under
   `~/.instrukt/backups/pre-migrate-<time>/`, migrates `state/instrukt.db`
   forward to schema version `54` (adding `mcp_registrations.signed_return` and
   `mcp_sign_ins.{issuer_proof, issuer, key_set, id_token_algorithms}`), closes
   any pre-migration `open` or `exchanging` sign-in rows as `expired` with
   stored `code_verifier`/`nonce`/`link` values cleared, and restarts the
   runner service. Any in-flight sign-in from before the upgrade simply needs
   to be started again.
3. **Opt declared OAuth clients in only after configuring the provider.**
   `signed_return` on `mcp_clients.<name>` and `mcp.<name>.sign_in.client`
   defaults to `false`. For a server whose OpenID Provider does not advertise
   RFC 9207 `authorization_response_iss_parameter_supported: true` and does
   advertise `signed_return_offered: true` in `instrukt mcp discover <url>`:
   - Dynamic registrations ask the authorization server for `code id_token`
     with `implicit` automatically (re-registering once when an earlier
     non-asking dynamic registration is active).
   - Declared clients stay refused unless the operator first enables
     `code id_token` (hybrid / implicit grant) on that client at the provider
     and then sets `signed_return: true` via `instrukt config patch` (or
     explicitly accepts issuerless returns with
     `sign_in.accept_return_without_issuer: true`).

### Always-on `docs/system/` bootstrap position and on-demand `docs/domain/general/`

The always-on documentation position moves from `docs/general/` to
`docs/system/` (carrying only the minimal bootstrap policies and per-runtime
`agents` entries), and `general` becomes an ordinary on-demand domain under
`docs/domain/general/` (`skill: false`). Reserved domain folder names change
from `general` and `project` to `system` and `project`, and the generated
editor schema renames from `.instrukt/schemas/general-index.schema.json` to
`.instrukt/schemas/system-index.schema.json`.

There is no automatic forward migration or compatibility reader for pre-cutover
`~/.instrukt/docs/general/index.yaml`. Complete this one-time ordered manual
cutover on each computer:

1. **Install the new release binary and run `instrukt install`.**
   Upgrade the host through the authorized release path so the installed binary
   recognizes `docs/system/` and `docs/domain/general/`.
2. **Pull `main` and sync the `docs/system/` owner repository first.**
   In the repository that publishes `docs/system/` (such as `instrukt`), pull
   `main` and run `instrukt sync` first so `~/.instrukt/docs/system/` is
   published, `~/.instrukt/docs/general/index.yaml` is replaced with the new
   `DomainIndex`, and each configured runtime's global instruction file is
   re-rendered cleanly under the `# System` bootstrap heading.
3. **Sync other adopted repositories as normal.**
   Once the `docs/system/` owner repository has synced, run `instrukt sync` in
   every other adopted repository on the computer.

### Pull-request co-review, owner gate, and GitHub App permission updates (schema v53)

Pull-request co-review observation, reviewer replies (`instrukt review reply`),
on-demand admitted input reading (`instrukt review read`), pre-merge verdict
revisions, and pull-request owner gates (`review.owner_approval`) add four
tables to `state/instrukt.db` at schema version `53` (`review_gates`,
`review_owner_approvals`, `review_pull_heads`, and `review_input_cursors`) and
expand the GitHub App repository permissions required for review observation
and publication (`project/instrukt/spec/feature/work/github-apps`).

Complete these steps in order for each serving host and opted-in repository:

1. **Upgrade the host through the authorized release and install path.**
   Install the published release binary through the installer and run
   `instrukt install`. `instrukt install` writes a pre-migration backup under
   `~/.instrukt/backups/pre-migrate-<time>/`, migrates `state/instrukt.db`
   forward to schema version `53`, and restarts the runner service onto the new
   binary.
2. **Add newly required repository permissions to your GitHub Apps.**
   - **Reviewer App** (configured under `roles.build-reviewer.github_app` /
     `roles.commit-reviewer.github_app`, e.g. `instruktai-reviewer`): grant
     **`Issues: Read and write`** alongside existing `Pull requests: Read and
     write`, `Commit statuses: Read and write`, and `Contents: Read-only`. This
     is newly required by `Operation::Review`, `Operation::ReviewPublish`, and
     `Operation::ReviewReply` so the reviewer bot can post pull-request
     conversation replies and owner questions without human credentials.
   - **Project App** (configured under `github.project_app`, e.g. `instruktai`):
     confirm **`Issues: Read and write`** and **`Contents: Read-only`**
     alongside existing `Pull requests: Read-only`, `Commit statuses: Read-only`,
     and `Checks: Read-only`. Installations using only automatic review
     (without `modules.todos`) previously needed only `Pull requests: Read-only`
     on `Operation::ReviewObserve` and now require `Issues: Read and write` and
     `Contents: Read-only` for co-review observation, collaborator permission
     checks, and fixed non-collaborator/screening replies (and `Operation::ReviewRead`).
3. **Accept the updated App permissions on every GitHub installation.**
   In GitHub Settings for each organization or repository installation of the
   Reviewer App and Project App, review and accept the pending permission
   update request. Until accepted, GitHub refuses token issuance for
   `Operation::ReviewObserve`, `Operation::ReviewPublish`, and
   `Operation::ReviewReply`.
4. **Verify host health and App readiness.**
   Run `instrukt install --check` on the host and `instrukt config validate` in
   each opted-in project checkout. Projects that want every pull request to
   wait for an owner's approval before integration may additionally set
   `review.owner_approval: true` in project `instrukt.yaml` via
   `instrukt config patch`.

### Voice-message transcription (`llm.transcription`) and Slack `files:read` scope

Company conversations now transcribe voice messages automatically through an
optional OpenAI-compatible audio transcription endpoint (`llm.transcription`)
and surface non-audio message attachments to the agent by filename and media
type.

1. **Reinstall existing Slack apps to grant `files:read`.** The Slack app
   manifest printed by `instrukt config schema --company <name> connectors.slack`
   now includes the `files:read` bot scope so `instrukt` can download voice
   message audio from Slack. Existing Slack connectors stay connected and keep
   serving typed messages without interruption while `files:read` is missing;
   `instrukt events status` surfaces the missing-scope finding and voice
   messages are delivered as untranscribable until the app is reinstalled in
   Slack with the updated manifest, after which the connector detects the grant
   in the background and clears the finding automatically.
2. **Optionally configure global `llm.transcription`.** To transcribe incoming
   voice messages, add `llm.transcription` beside `llm.screening` in the global
   layer (`~/.instrukt/instrukt.yaml`) using `instrukt config patch --global`
   with `url` (`https://...` or loopback `http://...` with no embedded
   credentials, query, or fragment), `model`, optional `${NAME}` `api_key`
   stored via `instrukt secrets set <NAME>` (omitted for local servers that need
   no key), and optional `timeout` (see `instrukt config schema --global
   llm.transcription`). When `instrukt` runs inside an isolated company guest
   while the speech server runs on the host machine, expose the endpoint over
   `https` so the guest can reach it (loopback `http` applies only when the
   speech server shares `instrukt`'s own loopback interface). Cloud endpoints
   receive raw spoken audio; operators with strict voice-privacy requirements
   should configure a local self-hosted OpenAI-compatible speech endpoint.

### Committed `company.yaml`, connector handles (schema v8), and computed Company Capabilities

`company.yaml` is committed alongside `instrukt.yaml` in each private company
repository (`company-<key>`). Schema version `8` introduced connector handles.
Version `9` added optional outbound `email` settings. Version `10` added
optional `jailed_runtime` settings. Version `11` added optional `helpdesk`
retention settings. Version `12` adds `admit: public_visitors`, optional
per-connector `procedure` overrides on `public_visitors` connectors, and
visitor-assistance settings under `helpdesk`. Instrukt reads versions `7`
through `11` in memory and writes version `12` on the next configuration edit.
Existing companies can upgrade without configuring these features.

`secrets.env`, `projects/`, and `.instrukt/` remain strictly machine-local
and gitignored. Every `connectors.<name>` entry
requires a non-blank single-line `handle` (such as `@office` or `@tech`) and
accepts an optional non-blank `purpose`. Both root `AGENTS.md` and CI-published
`skills/<company-key>/SKILL.md` now project a computed `## Company Capabilities`
section directly from committed `company.yaml`, and fail closed without mutating
existing outputs when `company.yaml` is absent, invalid, or a symbolic link.

Because automatic conversion deliberately never invents workspace channel
handles and `instrukt install` no longer mutates git-tracked `company.yaml`,
complete these steps in order for each serving host and existing company home:

1. **Upgrade the host through the authorized release and install path, and align the rendering release.**
   Install the published release binary through the installer and run
   `instrukt install` on each serving host (`instrukt install` writes a
   pre-migration backup, migrates machine-owned `~/.instrukt/instrukt.yaml` and
   host stores, restarts the runner service, and leaves git-tracked
   `company.yaml` untouched). Pin the company repository's CI skill-publication
   workflow (`InstruktAI/workflows`) to the matching released `instrukt` version
   that reads schema version `12` of committed `company.yaml`.
2. **Confirm local secrets and runtime paths stay excluded.** In each company
   home (`~/.instrukt/companies/<name>/`), verify that `/secrets.env`,
   `/projects/`, and `/.instrukt/` remain ignored and untracked in git, and that
   `company.yaml` holds only `${NAME}` secret references (never literal secrets)
   resolved from that host's local `secrets.env`.
3. **Remove `/company.yaml` from `.gitignore`.** Edit
   `~/.instrukt/companies/<name>/.gitignore` to remove the legacy
   `/company.yaml` entry while keeping `/secrets.env`, `/projects/`, and
   `/.instrukt/`.
4. **Supply each connector's real workspace `handle` (and optional `purpose`) and convert `company.yaml` to schema version `12`.**
   - For companies declaring any `connectors.<name>` entry, add each connector's
     real single-line workspace channel handle (and optional `purpose`) through
     `instrukt config patch --company <name> --revision <rev> --yaml ...`, which
     validates the document and converts `company.yaml` to schema version `12` in
     the checkout.
   - For companies with no connectors, run
     `instrukt config init --company <name>` (or let the installed `pre-commit`
     hook convert `company.yaml` on commit) to bring `company.yaml` to schema
     version `12`.
5. **Stage `company.yaml` and `.gitignore`, validate, commit with regenerated `AGENTS.md`, and push `main`.**
   Stage `.gitignore` and `company.yaml` in `~/.instrukt/companies/<name>/`, run
   `instrukt config validate --company <name>` to confirm zero findings (tracked
   and unignored `company.yaml`, untracked local-only paths, and valid
   `AGENTS.md` rendering), commit (letting the installed `pre-commit` hook
   regenerate and stage `AGENTS.md` with the computed `## Company Capabilities`
   section), and push `main`.
6. **Sync secondary hosts and verify CI skill publication.** On any secondary
   computer serving the same company, pull `main` (preserving that host's local
   `secrets.env`) and confirm `instrukt config validate --company <name>`
   succeeds; confirm the company repository's CI skill-publication run publishes
   the updated `skills/<company-key>/SKILL.md` cleanly.

### Review stores consolidated into `state/instrukt.db` (schema v50)

Review evidence, derived approvals, review requests, and conditional-request
validators now live in `state/instrukt.db` and the runner's NATS JetStream
event spine instead of four separate per-feature SQLite stores
(`state/review.db`, `state/review-publication.db`,
`state/review-observation.db`, and `state/requested-review.db`).

On upgrade, run `instrukt install`:

1. `instrukt install` backs up the existing home (including all legacy review
   databases) into `~/.instrukt/backups/pre-migrate-<time>/` before changing
   any state.
2. `state/instrukt.db` migrates forward to schema version 50, creating the
   consolidated review evidence tables (`review_settlements`, `review_versions`,
   `review_exemptions`, `review_derived_approvals`) and `events_name_project`,
   dropping `review_asks`, and transferring leadership of any pre-v50 mixed
   `runtime_inputs` delivery group whose leader was a retired `review_ask` or
   `verdict` row onto its earliest surviving member before removing those
   retired rows.
3. Durable review evidence from legacy `state/review.db` and derived approvals
   from `state/review-publication.db` are imported transactionally into
   `state/instrukt.db` (preserving all verdict versions, exemptions, standings,
   and derived approvals), and the four retired review databases, their SQLite
   sidecars, and their `.lock` files are removed once committed.

### GitHub `@mention` todo collaboration replaces `/instrukt` slash commands

Collaborators with repository write access now talk directly with a todo's
`todo-owner` on GitHub by mentioning the configured author App handle
(for example `@instruktai-author`) on the reflected issue, linked pull request,
pull request review, or inline review thread. The runner hands admitted mentions
to the todo-owner with bounded thread context (screening outside/external-bot
context comments through `llm.screening`), and the todo-owner replies as the
author App via `instrukt todo reply` and records plain-language owner decisions
via `instrukt todo stamp ... --github-comment <comment-key>`. The legacy
`/instrukt approve` and `/instrukt request-changes` comment commands are
retired and apply no decisions.

On each computer where `modules.todos: true` is active, complete these four
steps in order:

1. **Grant `issues: write` on the configured author GitHub App.** Update the
   author App (`instruktai-author`, or whichever App is mapped to authoring /
   `todo-owner`) in GitHub App settings to include **Issues: Read and
   write** (`issues: write`) alongside `contents: write` and
   `pull_requests: write`, and accept the updated permissions on every
   installation. `instrukt todo reply` uses this App to answer on issues and
   pull-request conversations, and `Operation::Author` requires it.
2. **Configure global `llm.screening` before upgrading.** Whenever
   `modules.todos` is on, instrukt requires a valid global `llm.screening`
   declaration (with `url`, `model`, and optional `api_key: ${NAME}` resolved
   from `~/.instrukt/secrets.env`) so outside comments in GitHub thread context
   are screened fail-closed before entering an agent session. Until
   `llm.screening` is configured and valid, `instrukt config validate` reports
   `TodosNeedScreening`, `instrukt todo ...` commands refuse, and the runner
   withholds todo dispatch.
3. **Install this release and run `instrukt install`.** As with every schema
   upgrade, `instrukt install` writes an owner-only pre-migration backup under
   `~/.instrukt/backups/pre-migrate-<time>/`, migrates `state/instrukt.db`
   forward from schema version 48 to 49 (retiring `inbound_commands` and
   `reflections.comments_since`, replacing `stamps.source_comment` with
   `stamps.source_comment_key`, adding `runtime_inputs.dispatch_command_id` and
   partial index `runtime_inputs_github_mention_id`, and creating the compact
   `github_mention_cursors` table while reusing `request_validators` for
   per-surface conditional ETags), and restarts the runner service onto the
   migrated home.
4. **Switch GitHub approval workflows from `/instrukt` commands to `@<author_slug>` mentions.**
   Comment with `@<author_slug>` in plain language on the todo's issue or pull
   request to ask questions, steer work, approve a waiting PRD or task plan, or
   request changes. Gate decisions are admitted only when both the triggering
   mention and the cited comment address `@<author_slug>` in visible text and
   every writer across their complete GitHub edit history is a non-bot project
   owner (a repository admin or a listed `github.approvers` collaborator with
   write access). Existing `/instrukt approve` and `/instrukt request-changes`
   comments are ignored.

### Unified company and domain skill publication

This release serves companies from the ordinary company model. Prepare a
target's conversion through its own reviewed branch; keep its committed
entrypoint, skills, catalog and previous publication until its ordinary
sources validate. There is no automatic semantic converter.

1. Pin a released instrukt containing the source and consumer capability and a
   compatible released `InstruktAI/workflows` publisher. These are per-target
   adoption steps, not a condition that every company migrate before this
   release ships.
2. Convert that company's authored knowledge to ordinary project snippets,
   index and optional schema, with its committed company identity. Keep shared
   base instructions in the rendering release and preserve settings/secrets.
   Review this semantic conversion in the owning company repository.
3. Validate ordinary company-project sources and check the root entrypoint
   with the pinned binary before replacing output. Normal company generation,
   instructions, publication, reads and unit inspection use those project
   sources through their ordinary paths. The embedded base is only a CI
   company-skill input and an explicit skill-target validation input; it is
   absent from normal baselines and discovery. CI validates the complete
   company-skill target before replacing its skill output.
4. Replace former local/integrator plugin calls with entrypoint rendering and
   checking. Adopt the released shared CI publisher for skill/catalog output;
   configure its App and ruleset under the bounded exception in
   `general/policy/commits`, including generated-path confinement and withdrawn
   check/review coverage for its mechanical commits. Check the target's actual
   Actions result and generated output after integration/publication.

For repositories that own a domain position:

- **Default on:** domain positions are skill-enabled by default (`skill` in
  `docs/domain/<domain>/index.yaml` defaults to `true`).
- **Validation:** `instrukt docs validate` applies the standalone reference and
  configured-value boundary to every skill-enabled domain and reports
  `skill-source-invalid`, `skill-reference-invalid` and
  `skill-config-unresolved` findings (for example, a Required read or See Also
  entry naming something outside the domain's own body).
- **Opting out:** set `skill: false` in a domain's `index.yaml` to keep it
  local-only; it is neither published as a skill nor checked against the
  standalone reference and configured-value boundary (as this repository's
  `sdlc` domain does).
- **Who writes output:** CI alone writes skill and catalog output under the
  bounded exception in `general/policy/commits`.

The shared-workflows and ERPNext adoption of this model is owned by those
repositories.

### Upgrading a home is an explicit `instrukt install`

After installing a new release, run `instrukt install` on each computer
before anything else. Until it has run, every other command refuses owned
state and machine configuration an earlier release left behind, naming the
file, its version and `instrukt install`; nothing converts on first use any
more. The diagnostic reads (`instrukt status`, `instrukt events status`,
`instrukt ticks status`, `instrukt config validate` and
`instrukt install --check`) report what is pending, and `--check` exits
nonzero while anything is. `instrukt install` first writes an owner-only
backup of what it is about to migrate under
`~/.instrukt/backups/pre-migrate-<time>/`, then migrates, and only then
restarts a registered runner service onto the migrated home. Remove a
backup yourself once the upgrade is verified; instrukt never reads or prunes
them. `instrukt backup restore` into the live home does the same for what it
restored.

Development builds — every build not made by CI release automation — refuse
the live home `~/.instrukt` and never write into it or into the installed
`~/.local/bin/instrukt`; run a checkout through `scripts/dev-instrukt` or an
isolated `INSTRUKT_HOME`.

### Messaging on NATS; Redis is gone

Events, fleet queries, history's merged search and sign-in returns travel over
NATS: a local NATS server on each computer, and the cluster server
`nats.cluster.url` names, which computers that share them name alike. NATS
keeps the event delivery bookkeeping, so the state database drops the six
tables that held it. instrukt no longer uses, installs or configures Redis.

On each computer, in this order:

1. With the earlier build, let pending event retries and parkings settle:
   `instrukt events status` shows no activation failure in progress. The new
   build refuses to bring the state database to version 47 while
   `event_attempts` or `event_parking` hold rows, naming their counts.
2. Export the dead letters you want to keep with the earlier build
   (`instrukt events dead-letters --json`); they stay in Redis and the new
   build reads dead letters from NATS only.
3. Remove `redis` from the machine layer: the new build reports a `redis` key
   as unknown. On computers that share events, set the same
   `nats.cluster.url` everywhere.
4. Install this release and run `instrukt install`. Wherever history, events
   or a sign-in server needs messaging, it writes the `nats` entry, places the
   NATS server, writes its address and this computer's key, and prepares the
   event streams and this computer's readers on both endpoints before any
   producer runs. A reader new to a stream starts at its present. A computer
   whose `nats.local.url` already names a NATS server of its own keeps that
   server: install places none and checks that it answers this computer's key.
5. Installation no longer knows the private Redis it placed: withdraw that unit
   yourself (`launchctl bootout` and its plist, or `systemctl --user disable
   --now` and its unit file). Its data under `state/redis/` stays, and home
   backup still leaves it out.

### Approvals are a human's

Only a human approval satisfies the PRD gate and the task-plan gate, and
`instrukt todo stamp --prd-approved|--task-approved` takes `--by human` only.
The project settings `approvals.prd` and `approvals.task` are gone: a project
layer that still declares `approvals` reports it as an unknown key, with
what any unknown key brings, and it no longer changes who approves. Remove
it. A peer approval recorded earlier stays in the record as history,
satisfies neither gate and is not carried; such a todo waits for a human
approval of its current PRD or task plan.

### Cold dialogue and destructive runtime retention

This release separates retained dialogue from temporary runtime detail and
requires explicit enablement for destructive retention.

1. Install the release binary through the installer
   (`project/instrukt/policy/deployment-authority`; development builds refuse
   the live home `~/.instrukt`), after the messaging steps above. Keep
   `runner.purge_finished_after` off while checking the upgrade. You may run
   `instrukt install --check` and `instrukt config validate --global` first to
   inspect pending upgrades and see the explicit-enablement diagnostic if
   `runner.archive_finished_after` was previously enabled without mutating
   anything.
2. Run `instrukt install` in each operator and company environment before other
   commands. The upgrade boundary first writes an automatic owner-only
   pre-migration backup under `~/.instrukt/backups/pre-migrate-<time>/`, then
   converts global configuration from schema 9 to 10 (retiring
   `runner.archive_finished_after` to `runner.purge_finished_after: off`,
   preserving unrelated settings, and surfacing the explicit-enablement
   diagnostic if it was previously enabled), migrates `state/history.db` (and
   reclaims the space schema migration freed) alongside any existing
   `state/history-requests.db` and `state/thread-retention.db`, reconciles
   periodic history wake-up and operator-only NATS demand (history-only
   installations use the shared wake-up unless `ticks: off`; no company history
   search responder or shared history bus is required), and restarts any
   registered runner service only once every migration completes. Until
   `instrukt install` finishes, ordinary commands refuse behind state and older
   machine configuration directing to `instrukt install`. A current
   configuration rejects the retired archive key; use `instrukt config schema`
   and `instrukt config validate --global` for the current setting contract
   owned by `project/instrukt/spec/feature/configuration/layered-configuration`.
   Remove the pre-migration backup once the upgrade is verified.
3. Request owner maintenance with `instrukt history extract --json` (and
   inspect receipts with `instrukt history extraction <receipt> --json` if
   pending), or wait for periodic maintenance. On a current-schema store,
   history maintenance alone runs bounded resumable dialogue-selection A2A
   pruning and post-pruning space reclamation. On a large store this can take
   substantial time; compatible reads remain read-only, and a store with
   unfinished dialogue-selection pruning or pending post-pruning reclamation
   reports the owner-maintenance door (`instrukt history extract`) rather than
   migrating or compacting on read. Dialogue-selection pruning removes
   positively established automated-only history and preserves legacy imports
   and unknown provenance. Dialogue capture and pruning are distinct from
   runtime deletion.
4. Check retained dialogue through `instrukt history search` and
   `instrukt history show`. Host administrators use `--hosted-companies` for
   company-attributed read-only search. An unavailable company is reported
   individually, keeping owner-side `instrukt install` and owner-maintenance
   doors distinct. Optional `--computer` search is confined to the operator's
   private nodes. Company containers do not join that transport.
5. Before explicitly enabling `runner.purge_finished_after`, independently
   evaluate the selected T3 release through the existing isolated contract
   suite. The verified pin is `crates/instrukt-runtime-t3/t3.version`;
   `project/instrukt/spec/feature/runtime/t3-contract` owns the check. The
   installed CLI's version and inspected source do not prove running-server
   compatibility. This build qualifies native purge for that release on
   Darwin arm64 only; elsewhere retention reports itself unsupported. An
   incompatible realization leaves retention unsupported;
   never bypass it by modifying native SQLite tables. Configure only the
   policy admitted by configuration's typed retention declaration. There is
   one shared window across thread categories.

Enabling retention authorizes native deletion, not sidebar archiving. Latest
durable dialogue capture and the separate behavioral extractor's matching
completion are independent conditions. Missing or incomplete extraction keeps
runtime content; it does not require installing the collector to finish this
upgrade. The collector and activity/evaluation stores belong to the separate
behavioral-extraction delivery. Protected work and insufficient observations
continue to defer deletion. Acceptance, deletion and content cleanup are
reported separately; database-file shrinkage can lag native cleanup.

To contain an issue, set destructive retention off; this prevents new deletion
commands but does not undo accepted native effects. Instrukt keeps no local
record of its deletion commands: T3's own command record holds each one, and
later retention passes read accepted deletions and their cleanup from the
runtime. A rollback to an older binary can require restoring the pre-migration
backup under `~/.instrukt/backups/pre-migrate-<time>/` (or an earlier offsite
home backup): older builds refuse forward-migrated stores. Do not run the old
writer against the new stores or overwrite them while maintenance is active.
Native deletion is irreversible through Instrukt; restoring cold text does not
restore runtime execution. Native provider transcript homes and their retention
settings remain outside this upgrade, and the backup protocol is unchanged.

### Living workspaces and the plain-git clone cache

After installing the release that supplies `instrukt workspace`, durable
research, brainstorms, designs and handoffs use its global or project scope.
They live in the Instrukt home across checkout removal. External source clones
use `~/.instrukt/cache/git/<host>/<owner>/<repo>/`; plain git manages them,
and home backup excludes that cache. Home backup includes living workspaces
instead of legacy `git/` and `explore/` research roots. Existing material is
not relocated automatically.

Relocate existing material in this order:

1. Inventory your old project scratchpads and home `explore/` and `git/`
   directories. Separate authored notes from reproducible repository clones,
   and keep a verified copy of the notes before moving anything. Leave
   tracked project files and work's task-execution directories alone.
2. Read `instrukt workspace --help`, choose project scope for project-bound
   work or global scope for cross-project work, and list existing workspaces.
   Join the relevant workspace or initialize one with a title and summary.
   Copy only authored documents into its reported directory using native file
   tools; preserve its CLI-owned metadata and reconcile its entry map with
   existing content. Use `instrukt workspace update` for metadata changes.
3. For each clone, verify repository identity and local changes before moving
   it to the fixed cache location. Preserve an occupied destination and resolve
   the duplicate with its owner. Use `git worktree move` for a linked worktree;
   an ordinary clone may be moved as a whole after checking its worktree list.
   Notes and research files beside a clone belong in the selected workspace.
4. Verify the relocated notes and the next backup's workspace inclusion before
   removing their old copies. Preserve any unresolved files for their owner.
   Backup of an earlier generation remains available under its existing
   retention contract.
5. Update links to generated eval HTML: `instrukt eval report` now defaults to
   `.instrukt/eval/index.html`. Regenerate the report there; an explicit
   `--out` still selects its destination.

Shipped capability bundles gain workspace read/write grants. Existing explicit
bundle overrides keep their meaning: inspect effective grants and add the
workspace actions at the intended scope if an overridden bundle needs them.
Company-assigned sessions remain refused all workspace commands.

### Thin live runtime boundary and universal explicit company frontstage

Live runtime operations now run exclusively over the runtime adapter's live
control/read surface (authenticated `orchestration.getThreadProjection` on T3)
with zero live operational reads of T3's internal `statev2.sqlite`. Only
non-live cold-source and purge observations remain read-only users of T3's
internal database. Native deletion and cleanup use runtime commands.

- **Stored formats start from their baselines:** a `company.yaml` below
  `schema_version: 7`, or a `state/instrukt.db` below schema 45, is refused
  with an error naming the file and its version; nothing below them is
  brought forward.
- **Universal explicit frontstage and curated status:**
  - Every company connector and role now replies exclusively via
    `instrukt company reply [--conversation <id>] --text <text>` (persisted in
    write-isolated `state/company-replies.db` under `state/company-replies.lock`,
    never waiting on `state/writer.lock`).
  - Agents working on an active addressed company turn may optionally publish
    short single-line progress updates (`<= 256` UTF-8 bytes) via
    `instrukt company status [--conversation <id>] --text <text>` (persisted in
    single-writer `state/company-turn-status/<digest>.json`).
  - Unrecovered failed turns after bounded retries (`FAILED_RETRY_MAX_ATTEMPTS = 3`)
    and confirmed addressed turns that finish idle without queuing an explicit
    reply settle atomically with a standard sanitized member-facing error reply
    and an operator status/anomaly record.
- **Automatic demand-driven rollover for pre-upgrade `turn_output` sessions:**
  - Pre-upgrade bindings flagged with `needs_explicit_rollover = 1` continue
    draining any in-flight turn and roll over automatically on demand when
    unanswered or newly arrived messages are ready, retiring the old generation
    into `runtime_generations` and opening a successor session with fresh
    explicit-frontstage instructions. No manual session reset is required.

### Ephemeral project working directories move under `.instrukt/`

All instrukt-owned ephemeral project working directories now live under the
single gitignored `.instrukt/` namespace instead of top-level repository
folders:

- task workspaces: `.instrukt/workspace/<slug>/`
- generated `instrukt eval report` output: `.instrukt/eval/index.html`
- persistent integration worktree: `.instrukt/trees/_integration/`

Adopting repositories require only `.instrukt/` in `.gitignore`, which
`instrukt init` already writes. Any in-flight `withdrawal_intents` row
recorded before upgrading finishes against its stored `workspace_path` without
manual intervention.

For an existing checkout that still holds untracked instrukt-created root
directories, move them in this order (run `git worktree list` to check
whether an integration worktree exists):

1. Verify each candidate root directory is not tracked by git before moving it:
   `git ls-files <dir>` must print nothing. Leave any tracked project directory
   untouched.
2. Relocate an existing integration worktree:
   `mkdir -p .instrukt/trees && git worktree move trees/_integration .instrukt/trees/_integration && rmdir trees`.
   If left in place, the standing integrator also relocates an existing
   `integrate` worktree with `git worktree move` on its next wake.
3. Relocate existing task workspaces so recurring tasks retain checkpoints and
   ranked lists:
   `mkdir -p .instrukt/workspace && mv workspace/* .instrukt/workspace/ && rmdir workspace`.
4. Relocate active research and shared working material using the living
   workspace steps above. Regenerate disposable eval HTML at its current
   output destination.
5. Once every checkout on the machine has moved its root directories, remove
   any manual `/workspace/`, `/scratchpad/`, or `/trees/` lines added to
   `.gitignore`, keeping `.instrukt/`.

### Requested review delivery check and reply changes

- **`instrukt review start` Delivery admission check:** When invoked from a
  resolved agent session, `instrukt review start` now checks that a runner
  wake-up serves this computer so recorded verdicts can be delivered back to
  the asking session. Any of the following satisfies Delivery:
  - the shared minute wake-up registered via `instrukt install`,
  - operator scheduling (`ticks: off`), or
  - the owned runner service (`instrukt run`).

  When Delivery is unmet, the command refuses before starting or waking a
  reviewer and names its door: `instrukt install` when the shared minute
  wake-up registration is missing or broken or a demanded runner service
  (including on a conversations-only computer) is unmet, or enabling the
  `todos` or `events` module of a project on this computer and then running
  `instrukt install` when neither has demand. Callers outside a session and
  computers already running `todos` or `events` need no action.
- **`instrukt review start --json` reply:** `reached` renames `"sent"` to
  `"woke"`, and replies gain `asker`, `wakeup_stale`, and (for re-reviews)
  `re_review`.
### Retired discussion links, control wrappers, bare NOOP suppression, and proxy review recording

The following legacy surfaces have been retired:

- **`instrukt discuss` and `runtime.discuss`:** Peer thread conversation links
  and the `instrukt discuss` subcommand have been removed. Company-connected
  conversation relay (Slack connectors) continues unchanged. Existing
  `instrukt.yaml` machine overrides carrying `runtimes.t3.discuss` and existing
  `agents.yaml` files carrying the `conversation-link` action continue to parse
  and admit without failing startup; remove those retired keys when you next
  edit those files. Existing `state/instrukt.db` databases at the current schema
  open unchanged.
- **Global `[Instrukt Assignment]` and `[Instrukt Notification]` wrappers:**
  Runner deliveries and agent launch briefs now arrive as plain structured text
  without `[Instrukt Assignment]` / `[Instrukt Notification]` wrappers. Only
  company connected-conversation messages retain `[Member (... · boundary)]`
  and `[Instrukt Conversation Context (boundary)]` framing. In-flight
  conversation rollovers, unaccepted requested-review retries, and open manual
  standing reservations stored before upgrade continue to match their legacy
  wrapped payloads until they complete.
- **Bare `NOOP` suppression:** Connected company conversations no longer drop a
  turn whose output is literally `NOOP`; it is posted as ordinary turn output.
  Empty/whitespace turns remain unposted.
- **`instrukt review record --reviewer`:** Proxy verdict entry on behalf of
  another session has been removed so every standing verdict is recorded
  directly by the independent reviewing session that produced it. Historical
  verdicts that recorded an `entered_by` session remain readable and exportable.

**Transition & rollback:** Upgrading requires no database reset or config edit
for existing `runtimes.t3.discuss` / `conversation-link` keys, and in-flight
standing/review/conversation records finish cleanly. Scripts or agent
instructions invoking `instrukt discuss`, `instrukt config get runtime.discuss`,
or `instrukt review record --reviewer` must be updated to native runtime
delegation/messaging and direct reviewer-session `instrukt review record`
calls. To roll back, let any open new-format manual standing reservations
complete or clear them before restoring the previous `instrukt` binary:
although this release performs no destructive SQLite schema migration, manual
standing reservations opened on this release store plain (unwrapped) briefs
that older binaries cannot resume because older builds require exact matches
against the legacy `[Instrukt Assignment]` wrapper.

### A company repository declares its company identity

A company repository's committed project layer now declares which company it
is: the key its `project` carries after `company-`, and the name people write
the company by in the new project-only key `company_name`. `instrukt init
--company <key> --name <name>` writes it into a new company's skeleton. An
existing company repository has no `company_name` yet: add it with `instrukt
config patch` on its project layer, through a reviewed change like any other
change to the repository. Until then `instrukt config validate` reports the
missing identity against `modules.events`, the home's event responses are
withheld, other patches of the layer are refused, and its plugin does not
render. No migration can supply the name, since it cannot be derived.

`instrukt docs plugin` no longer takes `--key` or `--name`: it reads the
company identity from the repository's committed project layer, so a home, a
clone and an integration candidate render the same bytes. A script that still
passes them gets a usage error; drop both flags. A repository without a
company identity is refused with that finding and nothing is written.
`instrukt docs render --plugin` renders the repository's whole agent material
as one operation, the entrypoints and in a company repository the company's
plugin, and `instrukt docs render --plugin --check` checks it.

### A company's settings and skill move

A company home keeps its settings in `company.yaml`, beside the project
layer its repository commits as `instrukt.yaml`. A root `instrukt.yaml` is
never read as the company's settings.

`instrukt docs plugin` now renders the company's skill at `skills/<key>/` and
makes its entry in `.claude-plugin/marketplace.json` the plugin's manifest,
creating the catalog where the repository holds none. It no longer renders a
`plugins/<key>/` folder or a `plugin.json`, and it never writes or removes
one. A repository it rendered before keeps its release series: the first
rendering reads the version of `plugins/<key>/.claude-plugin/plugin.json` and
carries it, raised by one, into the catalog entry. Once `skills/<key>/` is
rendered and committed, remove `plugins/<key>/` from the company's repository
unless another publisher still renders it.

New companies are added with `instrukt init --company <key>`, after declaring
the owning GitHub organisation once with `instrukt config patch --global` and
`github.org`.

### This repository's commit check

For developers of instrukt itself. The pre-commit hook runs the checks the
staged files need, as `.pre-commit-config.yaml` assigns them, through the
pre-commit framework; the functional suite runs in CI. Install the pinned
framework once, `uv tool install pre-commit==<version>` with the version in
`scripts/test-tools.env`, and keep `make hooks` as the way to enable the hook:
the framework's own `install` refuses while `core.hooksPath` is set. A
`core.hooksPath` set to the relative `.githooks`, as `make hooks` sets it,
lets each linked worktree run its own checkout's hook. The Python lint and
type check are the framework's own hooks for ruff and mypy at pinned commits.
`make hooks` installs them into `~/.cache/pre-commit`, which needs network
access. A commit made before that, or after a pinned tool changes, installs
what it needs itself. A newly installed tool's first run is slower too, once
per installation and not once per checkout, so a commit takes longer that one
time. A clone that enabled the hook before this change needs nothing done. A live stable release run on `main` builds and publishes release binaries only
after the checks `main` requires pass on the judged revision.

The hook directory also holds instrukt's own sections
(`project/instrukt/spec/feature/repository/hook-sections`): in `pre-commit`
before the framework call, and as `post-commit`, `post-merge`, `post-rewrite`
and `post-checkout`, so that documents are published from main without a
command. They run the installed `instrukt` from the path; without it a commit
goes through unchanged. An existing checkout has nothing to install for them
beyond `instrukt` itself. Publication they start needs this computer's global
agent files to be instrukt's; until then `instrukt hooks status` reports the
refused sync, and git's result is unchanged.

### Agent instructions are committed, and reach the runtimes you configured

A repository's `AGENTS.md` files are now committed. instrukt's `pre-commit`
section renders them from what the commit holds and stages them into it; a
sync no longer writes them and a checkout no longer renders them. Each
rendering opens with a line naming it as generated, and is written over
whatever the `AGENTS.md` beside its master held. A committed rendering holds
only the repository's own content: a required read of doctrine another
repository publishes becomes a line naming `instrukt docs get <id>
--closure`, and a `@config` directive in a master or in a document a
rendering holds in full is a finding. In each adopted repository, in this
order:

1. Run `instrukt hooks install` (or add the line `instrukt hooks status`
   prints to the hook manager), so the `pre-commit` section renders.
2. Clear the Codex override. instrukt no longer writes Codex's
   `AGENTS.override.md`, which Codex reads in place of `AGENTS.md`, so a copy
   left behind would hide every committed update; instrukt deletes none, and
   the hook and `instrukt docs render --check` report one beside a root
   master as a finding. Delete each copy an earlier release rendered, beside
   the primary checkout's root master and in each linked worktree, and the
   `instrukt-entrypoints.json` checkout rendering kept in each worktree's git
   directory (`git rev-parse --git-dir`). If an `AGENTS.override.md` holds
   instructions you wrote yourself, move them into the project's
   documentation first (a project snippet with its entry in
   `docs/project/index.yaml`), then delete the file.
3. Prepare every source: for the root master and
   every nested master, remove each `@config`, `@exec`, `@include` and each
   reference left for an agent program to resolve from the master and from
   every document its rendering holds in full — the root `AGENTS.md`'s
   `expanded` snippets and their closure, and each nested master's required
   reads and their closure. Move such a snippet from `expanded` to `listed`,
   or drop the directive. Run `instrukt docs render --check` until it reports
   no finding; it reports the existing files as differing, which step 5
   resolves.
4. Remove the `AGENTS.md` lines `instrukt init` wrote to `.gitignore`.
5. Commit through the hook: the commit carries the new renderings, written
   over the untracked `AGENTS.md` beside each master.
6. Add `instrukt docs render --check` to the repository's CI, so a commit made
   without the hook (a web editor, a cloud agent) fails naming the stale file;
   repair with `instrukt docs render` and a commit. Pin the instrukt release
   CI installs to the one the hooks run.

A company home is now the checkout of the company's repository, and its
`AGENTS.md` is committed there; the runner no longer renders it before a
start. A repository renders as a company home when its root holds
`AGENTS.master.md` and no `instrukt.yaml` at all, as a clone of the company's repository does, or when
its root project layer declares `company_repository: true`, as a company's
repository generated by `instrukt init --company` does; any other root
project layer renders as a project. For an existing company home that
is a plain folder, in this order:

1. In the home, run `instrukt config init --company <name>`: it writes the
   home's ignore lines for the settings document, the secrets file,
   `projects/` and local state. Leave all of them where they are.
2. Put the company's knowledge in place in the home: the master at its root
   and the company's documents in its `docs/` folder. The master and the
   documents reference only the company's own documents, by relative path:
   remove every required read or reference to `general`, a domain or other
   doctrine, and every `@config`, `@exec` and `@include`. Run
   `instrukt config validate --company <name>` until it reports no finding.
3. Make the home folder, in place, the working tree of the company's
   repository, so that its main is checked out there. The local-only material
   stays in the folder, untracked and ignored; nothing of it is moved or
   committed. Where the repository already holds knowledge, the home's
   documents and the repository's are reconciled into one master and one
   `docs/`.
4. Confirm that the repository tracks none of the local-only material:
   `instrukt config validate --company <name>` reports none of it, and the
   repository's status lists none of it.
5. Run `instrukt docs render` in the home, which writes the rendering over
   any `AGENTS.md` the home held, and commit the master, the documents, the
   ignore file and the rendered `AGENTS.md` together; deliver that commit to
   the repository's main.
6. Have the company repository's workflow run `instrukt docs render` on main
   and commit when the rendering changed.

The operator ends with: the home at its usual location, the checkout of the
company's repository on main, holding the master, the documents, the ignore
file and the rendered `AGENTS.md`; the settings document, the secrets file,
`projects/` and local state in the same folder and out of git. The company's
agent may then change the company's documents in its home and commit them.

The global agent files go to the agent runtimes the selected runtime reports
as configured, in each one's own home, instead of to every agent program
whose user directory exists. With `runner.runtime: t3`, or with it unset,
which selects T3, these are T3's enabled provider instances; T3 must be
running when the `docs/general/` owner syncs, or that sync writes no global
file and says so. Antigravity's file moves from
`~/.gemini/antigravity-cli/AGENTS.md` to `~/.gemini/AGENTS.md`, which
Antigravity reads without a settings key; the old file and the key instrukt
set in `~/.gemini/antigravity-cli/settings.json` stay until you delete them. Each file is written whole by every sync
that publishes it, over whatever the destination holds, a file you or
another program wrote included: move instructions you want to keep into
documentation before the first sync of this release that publishes. instrukt
removes no global file: the file of a runtime no enabled instance uses any more,
DeepSeek's among them unless the runtime reports it, stays until you delete
it. The record of written files an earlier release kept under
`~/.instrukt/state/publication/outputs/` is deleted by the first sync that
publishes.

Every sync now converges: it writes what is missing or different whether or
not main has moved, so a file deleted or edited by hand comes back at the next
sync. `instrukt sync` no longer takes `--force`; remove it from scripts and
aliases. A symbolic link at one of instrukt's destinations, such as a global
agent file linked into a dotfiles repository, is replaced by the file and the
sync names it; the file the link pointed to is left as it was. Keep what that
file held in documentation.
`agents` keys in `docs/general/index.yaml` name the runtimes instrukt deploys
to; `instrukt docs validate` names them when a key is not one. Two keys are
retired. In a `docs/general/index.yaml` you publish, rename `agents: gemini`
to `antigravity` (its file was Antigravity's, so the same sessions read it)
and remove `agents: deepseek` or move its snippets to a runtime that remains;
then validate and sync. Until then `instrukt docs validate` and the sync
report `index-agent-unsupported` for each of the two keys, naming the runtimes
instrukt deploys to, and the sync publishes nothing.

Hook-run outcomes recorded before this release are not carried over: the
first hook run removes `~/.instrukt/state/hooks/`, and `instrukt hooks status`
shows each hook's outcome again after its next run, now for the repository
and all its worktrees.

### One computer reacts to external facts; watched refs are repository refs

`runner.upstream_changed` and `runner.main_failing` now name their ref with a
`repository_ref` subject; an older instrukt named it with the `inbound_source`
kind, which now marks an external fact and is selected only on the computer
that reacts to external facts. An older entry of either event that is still
unread when a computer is upgraded is therefore treated as an external fact:
on a computer that is not the reacting computer, or where no ingress is named,
it is settled without activating anything, and since the ref's observation is
already recorded, the same revision is not reported again; only the ref's next
change wakes the agent. On the reacting computer it can activate for a project
another computer emitted it for, and fails there when that project is absent.
An activation already accepted before the upgrade is delivered as before.

Upgrade every participating computer together, in these steps:

1. **End every older producer, a tick already running included.** On every
   computer stop what starts ticks and the runner, and keep it stopped until
   all computers are upgraded: on macOS
   `launchctl unload ~/Library/LaunchAgents/ai.instrukt.tick.plist` (and
   `ai.instrukt.runner.plist` where it exists), on Linux
   `systemctl --user stop instrukt-tick.timer instrukt-tick.service instrukt-runner.service`,
   or the `instrukt tick` line in the crontab where the wake-up is cron; also
   stop any `instrukt run` started by hand. Then run `instrukt tick` by hand:
   while a tick or run started earlier still holds the runner lock, it prints
   `the runner is busy; this wake-up was skipped` and does nothing. Repeat
   until it no longer prints that line; from then on, no earlier tick or run
   is still working, and ticks run only by hand.
2. **Let the consumers catch up.** The older build has no command that shows
   entries it has recorded but not yet published. Run `instrukt tick` by hand
   on every computer until `instrukt events status` shows no pending entries
   and no lag for every procedure-activation consumer. This reduces what is
   left; it does not prove that nothing is. An older entry still unpublished
   or unread at the upgrade is treated as described above, and the ref's next
   change raises a new one.
3. **Upgrade every computer** without running another tick in between, then
   run `instrukt install` on each; it registers the stopped wake-up and runner
   service again.

On Linux every owned unit that has to run without a login (the runner service,
the receiver's socket and service, the private local Redis service and the
minute timer) needs the user's service manager to start at boot.
`instrukt install --check` now reports one finding naming
`loginctl enable-linger` when it does not; instrukt never changes it. Run
`loginctl enable-linger` once for the user that runs instrukt, then
`instrukt install --check` again.

### Dependency-update failure routing

Instrukt's own project selects the `renovate/` dependency-branch prefix. On a
computer running its failure responses, converge the existing event
prerequisites with `instrukt install --module events` and verify them with
`instrukt install --check --module events`. Publish the integrator subscription
and run the normal participant; CI detection alone cannot file assessed bug work.
The observation App retains its existing check/status/content read permissions.
Only current dependency heads are observed, so a failure replaced before
observation may be missed.

### Committed files change only in a commit

instrukt no longer rewrites a repository's committed `instrukt.yaml`, or the
editor modelines of its committed files, from sync, hooks after a commit or
checkout, installation, ticks or board reflection. Its new `pre-commit` hook
section corrects the modelines of the files being committed and stages them
into that commit. A project layer below its kind's baseline is refused with an
error naming the file and its version. A board instrukt set up or found is
recorded on the computer. In each adopted repository run
`instrukt hooks install` (or add the line `instrukt hooks status` prints to the
hook manager) so the `pre-commit` section exists.

To catch a project layer that is invalid, names a newer schema or names none,
add `instrukt config validate` to the repository's own CI, run inside the checkout with a throwaway machine layer
that makes the project's configuration valid, written from outside the checkout
(`scripts/check-committed-config.sh` is instrukt's own).

### Dependency-update CI observation

Configuration schema 5 adds the project-only `ci.dependency_branch_prefixes`
list. An absent
selection follows the configuration owner's default. Run the project's existing
runner with events enabled and publish the updated integrator subscription so
failed dependency check runs reach its ordinary activation path. The integrator
assesses bug evidence and deduplicates work; this installs no webhook bridge.

### Blueprint tool and checkout instructions

For projects with blueprint enabled, make `uv` available on the computer, then
run `instrukt install --module blueprint` followed by `instrukt install --check
--module blueprint`. The shipped adapter now uses the release-pinned Graphify
inside the selected instrukt home. A host `graphify` on PATH no longer supplies
the shipped adapter; existing configured `blueprint.engine` commands retain
their command behavior.

Run `instrukt hooks install` in each adopted repository so its sections are
current. A checkout renders no agent instructions: every checkout, linked
worktrees included, holds the `AGENTS.md` files committed at its revision
(see “Agent instructions are committed, and reach the runtimes you
configured” above).

### GitHub App identities

Existing installations using `GITHUB_TOKEN`, `GH_TOKEN` or `gh auth token`
need App setup before remote work reflection and CI observation:

1. Reuse existing project, author and reviewer Apps when available, or
   create three distinct Apps and install them for each intended repository.
   Keep the observed App ids, slugs and stable bot id/node-id/login tuples.
2. Grant the project's record App issues write and contents/pull-requests read;
   grant the author App contents/pull-requests write, and the reviewer App
   contents read/pull-requests write. Board maintenance also needs organization
   Projects write on the repository's installation; CI observation needs checks,
   statuses and contents read. Resolve missing installation/permission support
   before treating remote setup as complete.
3. On each computer, store keys with `instrukt secrets set NAME --from-file
   /protected/input-file` or redirected stdin. Keys live only in owner-only
   `~/.instrukt/secrets.env`; model-provider keys remain with T3.
4. Configure machine-global `github.apps` public profiles with their actual
   `app_id`, `slug`, `bot: {id, node_id, login}` and `private_key: ${NAME}`
   references; select `github.project_app`. Set `roles.<role>.github_app` in
   `agents.yaml`, using different author/reviewer identities. Omitted mappings
   use the project App. Preserve existing capabilities and model choices.
5. Validate global/project configuration and verify observed actor facts during
   setup. Confirm an authorized remote reflection and CI observation authenticate
   as the configured Apps with usable scoped credentials. Missing verification
   stays incomplete; local accepted work remains pending and retryable.
6. Retire the former token environment/gh credential integration for instrukt.
   It supplies no fallback. Raw runtime-owned git/gh use keeps its own credential
   integration. Local bot-attributed commits consume configured verified actor
   facts and require no installation access to the current repository.

### Automatic review of pull requests and integration candidates

Nothing changes until a project opts in: `review.automatic` is absent, so its
pull requests are not observed, no review is asked for and nothing is
published. To switch it on for a project, in this order:

1. Install this release on the computer that serves the project.
2. On the repository's App installations, grant the reviewer App (the one the
   `commit-reviewer` role selects) write access to pull requests and to commit
   statuses, and the project App read access to pull requests. No other
   credential changes.
3. Publish the documentation that holds the delivered
   `sdlc/procedure/lifecycle/work/review-commits`, which subscribes to
   `runner.review_needed` under the `commit-reviewer` role and is the only
   procedure subscribed to it. Admission requires that route.
4. Record the approval of every head reviewed before the cutover that is not
   on the canonical branch yet from its reviewing session with `instrukt review
   record`. A head whose approval is not recorded is reviewed as part of its
   candidate.
5. Set `review: {automatic: true}` in the project layer through a reviewed
   commit. `instrukt config patch` refuses it while a finding stands, and
   `instrukt install --check` reports any readiness finding of the two
   identities.
6. Observe that an integration candidate carries the reviewer bot's
   `instrukt/review` status.
7. Only then require `instrukt/review` on the canonical branch, with the
   reviewer App as its expected source. Requiring it earlier blocks the
   integrator's fast-forward until candidates carry the status.

Review evidence is kept on the serving computer in `state/review.db`. When
another computer starts serving the project, move it with `instrukt review
export --to <file>` there and `instrukt review import <file>` here; a computer
that starts without an import recognises what the reviewer bot already
published and asks for every other owed head.

### Conversations without a switch, people known from Slack

A company that declares a connector has conversations. The machine's
`modules.conversations` key no longer exists and is removed from older
settings, whatever its value: a company whose connector was declared while that
switch was off is served once the runner runs.

Nobody is listed for the agent any more. A full member of the company's Slack
workspace is answered; guests, people from other organizations, bots and
deactivated accounts are not. A company's `members` now hold only a person's
own tool logins and are found by email address. Before upgrading, give each
member entry that carries logins the person's `email`, and remove entries that
only named a Slack identity. An entry without an address is a validation
finding and its company is not served until the address is added.

An existing Slack app needs the permissions of the connector's manifest
(`docs/project/spec/feature/company/slack-connector.md`), reading users and
their email addresses among them. Add the missing ones in the app's settings
and install the app to the workspace again, before upgrading; Slack grants new
permissions only on a new installation. Store the bot token again when Slack
issues a new one.

Name the company's Slack app and its bot `agent`; the status line Slack shows
while the agent works starts with that name.

### Signing in to a company's MCP servers

A company home's MCP server can be declared with `speaker_login: sign-in`
(`docs/project/spec/feature/runner/mcp-access.md`). A declaration that names
`credential` keeps its stored logins and needs nothing.

Before declaring a server with sign-in:

- Set `ingress.url` in the global layer of every participating computer to
  the public `https` address at which the operator's edge forwards
  `/hooks/inbound` to the receiver, keep events enabled on the ingress
  computer, and keep cluster Redis reachable from the ingress computer and
  the company's computer. Then run `instrukt install` on both.
- For a server registered with a client beforehand (`sign_in.client`),
  register the return address `instrukt mcp list --company <company>` shows
  with the server's authorization server.

The Slack app needs no new permission: the sign-in link is posted to the
person's direct messages with the bot's existing `chat:write`.

### A company's agent starts from its procedure

A conversation's session now starts from the published procedure that
declares the role `company-agent`. instrukt ships no doctrine: the docs
repository the computer adopted publishes that procedure (instrukt's own
publishes it as `general/procedure/company-assistance`).

On a computer that serves conversations, in this order:

1. Bring the adopted docs repository to a commit that holds a delivered
   procedure declaring `company-agent`, and let its sync publish it
   (`instrukt sync` in that repository, or its hook when main moves).
2. Replace the program, then run `instrukt install` so the runner restarts on
   it.

Until a delivered procedure declares the role, a conversation's first message
waits: no session starts, nothing is replied, and `instrukt events status`
names the missing role. Once one is published the message starts without
being sent again. Sessions started earlier keep the opening they started with.

### The project coordinator stands and is woken by fleet attention

The project's coordinator is now `sdlc-coordinator`, a standing role woken by
`runner.attention.*` events, and agents can raise a condition about their
project's active todos with `instrukt events raise`.

The two-name conflict applies only to explicit schema 4 overrides. If that
source names both `roles.coordinator` and `roles.sdlc-coordinator`, the
upgrade leaves it intact until one is removed. Schema 5 treats the custom
role and the standing role independently, each with its own choices, grants
and GitHub App reference.

The shipped `technical-coordinator` role now selects at `tier: strong`. A kept
agents file that sets its own tier for that role keeps it.

The shipped `orchestrate` bundle grants `attention-raise` at `own`. A kept
agents file that defines its own `orchestrate` bundle replaces the shipped one
whole; add `{action: attention-raise, scope: own}` to it so orchestrating
roles can raise.

### Protected secrets and owned files

Existing development installations need machine-local secret setup before using
webhook intake or authenticated Redis with this build:

1. Store each referenced value with `instrukt secrets set NAME --from-file
   /protected/input-file`, or provide it through redirected standard input.
   `instrukt secrets generate NAME` creates a new random value when rotation is
   intended. These commands never print values; terminal input is refused to
   prevent terminal echo.
2. Keep `${NAME}` references in webhook and Redis configuration. Distinct values
   for different projects require distinct names. Project `.env` files and process
   environment variables no longer supply signing or Redis credentials. Coordinate
   signing-key rotation with the sender before replacing a current signing value.
3. Run `instrukt config validate --global` and validate each project on its ingress
   computer. Required material must be readable only by its owner in the normal
   machine home's `secrets.env`.

Model choices live in `agents.yaml`; non-bot git authors remain in
`instrukt.yaml`. Procedures take project checks from project documentation. An
`actions` declaration is an unknown-key finding.

Project documentation now lives in `~/.instrukt/docs/project/<slug>/`, copied from
committed canonical main. Index schema 1 is upcast to schema 2 on read; its former
checkout paths become store paths. For each previously published project, run
`instrukt sync` once after upgrading to populate its store, whether or not main
has changed. A missing store file reports the project and republish command;
retrieval never reads a checkout as a fallback. Source headers retain the real
checkout address for authoring.

Procedure frontmatter no longer accepts `dispatch`. Configure its role's order
and tier in `agents.yaml`. Model names are open; use `instrukt config show agents`
to inspect effective mappings and `instrukt agents availability` for local
capacity restrictions. T3 retains model-provider credentials.

Development of instrukt itself uses `scripts/dev-instrukt <arguments>` or
`make dev ARGS='<arguments>'`. The wrapper builds this checkout, copies its binary
under the shared build lock, then runs it from `.instrukt-home/bin/` with a private
`.instrukt-home`. First use initializes default configuration and publishes this
worktree's committed HEAD there. Subsequent configuration edits are retained;
`sync` through the wrapper refreshes from the development worktree's HEAD.
Generated user-scope files and logs remain within the development home. The
normal protected secrets file is shared; secrets commands still deliberately
write that one machine file.

Installed instrukt in ordinary project worktrees uses the shared machine home.
Entering a linked project worktree does not redirect claims or todos. This
repository has no worktree-removal hook: remove its ignored `.instrukt-home`
when cleaning up a development worktree (before removing that worktree). No
machine home needs removal or reseeding.

The provider snapshot unattended starts select from requires the adapter's
supported WebSocket protocol and readiness response shapes. CLI/server release
strings are diagnostic; a different compatible release remains usable. The runner
obtains one read-scoped session when it starts, renews it before it expires, and
refreshes the snapshot in the background; a start uses the last known snapshot.
An unknown protocol or response shape, or a T3 CLI that is slow or fails, makes
a refresh fail, shown in `instrukt events status`; it never refuses a start. Quota restrictions now come from
reported usage windows, with a recorded one-hour expiry when no reset is reported;
launch-error text supplies no quota or no-start evidence.

Every harness uses the same neutral `effort` input; only the adapter emits native
option identifiers.

### Prerequisites are checked where they enter; outside failures are retried

In this order:

1. Update each company's Slack app from the manifest in
   `docs/project/spec/feature/company/slack-connector.md`: it now also requires
   `channels:read`, `groups:read` and `im:read`, which reading back missed messages
   needs. Reinstall the app to its workspace so its bot token carries them; a
   connector missing a required scope is withheld with a finding naming it.
2. Make sure every secret a company's connector references has a value in that
   home's `secrets.env` (`instrukt secrets set NAME --company <name>`, which now
   asks at a terminal with echo off). A missing or blank one now withholds that
   connector.
3. Make sure the procedure declaring the role `company-agent` is published on each
   computer that serves a company; without it the company's connector is withheld
   with a finding.
4. Install this release and run `instrukt install` once. It writes every service
   definition under instrukt's names and restarts the services, and deletes
   `~/.instrukt/state/installation/owned.json` and the runner service's identity
   record. A second instrukt home on the computer (an `INSTRUKT_HOME` other than
   `~/.instrukt`) now has units with its own suffix: run `instrukt install` from
   that home too, which withdraws its earlier units that carried no suffix.

Then:

- Switching on event responses now needs a `nats` declaration in the machine
  layer: `config patch` refuses it without, and a project whose committed layer
  switches them on is not admitted for event responses on a computer without it
  (its todos and history run as before). Declare it and run `instrukt install`
  (see "Events on NATS").
- `agents.yaml` now holds only your overrides; the defaults are in the program.
  An unedited copy an earlier release wrote is removed by the first writing
  command. An edited one is kept and overrides everything it names: delete the
  entries you never changed to receive new defaults.
- `runner.runtime` may be left unset: it is then the one runtime compiled in.
- A home or `state/` folder reached through a symbolic link works. A link at
  `state/instrukt.db` itself is refused; link the home or `state/` instead.
- `instrukt sessions resolve-start` stays the operator's way to settle a start
  whose confirmation was lost; such starts, key conflicts and archived threads now
  also appear in `instrukt events status`.
- Messages written to a company's agent while it was offline are read back and
  answered when they are less than a day old; older ones are listed in
  `instrukt events status` for the operator.
- Configuration and agents files below their kinds' baselines are refused with
  an error naming the file and its version; nothing below them is converted.

Defects of the system an agent works through are reported through one front
door, `instrukt bugs report '<description>'`: without `--approved` it files
nothing and prints the questions to face; with `--approved` it files a bug in
the owning project, named with `--project <slug>`. `instrukt todo create
--kind bug` is refused and names that door. The capability catalog gains the
action `bug-report`: the `record` bundle carries it at `own`, the new `report`
bundle at `any`, and `company-agent` holds `read`, `tools` and `report`. An
`~/.instrukt/agents.yaml` that an earlier release wrote and its deployment
record recognises as unedited is removed by the first writing command, and
every role then takes these defaults. Any other file is kept as your
overrides: every role, bundle and field it leaves out takes these defaults,
and what it names stays as written. A `company-agent` whose `can` the file
lists holds the union of the scoped grants that list expands to, across its
explicit grants and the bundles it names. As a standing role it still sees
`instrukt bugs report` in command help; its usual-capabilities summary and
conversation briefing offer cross-project defect reporting (`bug-report:any`)
only when those grants supply it, for example by naming the shipped `report`
bundle where the file does not redefine it. Focused roles using a `record`
bundle the file defines report into their own project once you add
`{action: bug-report, scope: own}` to it. A role naming `report` in a file
that defines no such bundle receives the shipped one.

### One root AGENTS.md, rendered from an index.yaml

No entrypoint is rendered from an `AGENTS.master.md` any more. A repository
carries one rendered instruction file, the `AGENTS.md` at its root, rendered
from its entry index: `docs/project/index.yaml` in a project,
`docs/index.yaml` in a company home. Nothing below the root is rendered. This
replaces every step above that puts content in a master. A former master is
an `AGENTS.master.md` kept at a repository's root or in a subfolder as the
source of the `AGENTS.md` beside it; a document under `docs/` that the entry
index selects is not one, whatever its name, and is left where it is. In this
order:

1. Before the first commit through the new hook, in each project, move the
   root master's purpose into a project snippet (a `concept` is the usual
   type) and name it first in `expanded` in `docs/project/index.yaml`; move
   each nested master's content into project snippets the index selects. What
   stays in a master reaches no agent once the new release renders, and
   instrukt never deletes a master, so nothing is lost if this step comes
   later — but the commit made before it carries a root `AGENTS.md` without
   that content.
2. Install the release. The next commit through the hook carries the one root
   `AGENTS.md`, opening with the new generated line, and removes every
   `AGENTS.md` an earlier release rendered in a subfolder; an `AGENTS.md`
   there that you wrote stays. A project without `docs/project/index.yaml`
   has no rendering, and an earlier rendering at its root is removed. Once
   nothing reads a former master as a source, delete it.
3. In each company repository, create `docs/index.yaml` with `expanded` and
   `listed`, each a list of document paths relative to `docs/` ending in
   `.md`, and move the master's own text into a document it selects. A
   `listed` document needs a `description` in its frontmatter: the rendering
   names it by one line with that description. Run
   `instrukt config validate --company <name>` until it reports no finding.
   The company's workflow publishes its `AGENTS.md` and skill with the shared
   workflows repository's publisher (`InstruktAI/workflows`,
   `scripts/company-skill/render.py`), which still reads `AGENTS.master.md`
   at its released version: in the same change, take a publisher release
   that reads `docs/index.yaml` (`expanded` in full with their required
   reads, `listed` as one line with the description) and delete the master.
   Until that release exists, keep the master for the publisher; it means
   nothing to instrukt.
4. The editor schema for a company index is `company-index.schema.json` in
   any project's `.instrukt/schemas/`. Nothing writes schemas or a modeline in
   a company home; point an editor there at it by hand. The domain index
   schema now requires `description`, as validation already did.

### History keeps only human dialogue

Follow `Upgrading a home is an explicit \`instrukt install\`` and
`Cold dialogue and destructive runtime retention` above: `instrukt install`
writes the pre-migration backup under
`~/.instrukt/backups/pre-migrate-<time>/`, brings `state/history.db` to the
current schema in place and reclaims the space schema migration freed while
ordinary history commands refuse immediately directing to `instrukt install`.
Once the schema is current, owner maintenance (`instrukt history extract` or
periodic maintenance) removes positively established automated-only history and
reclaims post-pruning space while preserving unknown and legacy imported human
history. Search and lookup never catch up, migrate or compact stores.

### Worktree reclamation: declared regenerable output

instrukt now reclaims the disk todo worktrees hold itself: the runner removes
a project's declared regenerable output from idle todo worktrees and releases
a delivered todo's worktree and work branch, and `instrukt repo reclaim`
reclaims a working session's own worktree. What may be removed from a todo
worktree that stays is only what a project declares under the project-layer
key `regenerable`; a project that declares nothing loses no files from it. A
delivered todo's clean worktree is removed whole, with everything git ignores
in it, whatever the project declares.

This repository declares `regenerable` in its `instrukt.yaml`. On a computer
whose installed instrukt predates this release, that key is an unknown key in
this repository's layer: the layer does not validate there, which withholds
history extraction for the project on that computer until instrukt is
upgraded. Upgrade instrukt on each computer that serves this repository.

### One thread-finishing action: `retire_thread` is removed

The runtime action `retire_thread` is gone; `finish_thread` is now the only
action that ends a thread, for a resting conversation and for the todo-owner
of a delivered or withdrawn todo alike.

The machine layer, `~/.instrukt/instrukt.yaml`, moves to global schema 7.

Project layers and company homes keep their schema version, so no
repository, this one included, needs a commit for this change.

Once an instrukt of this release has written a computer's machine layer, an
instrukt from before it on the same computer refuses that layer as newer
than it supports. Upgrade every instrukt on a computer together.

### The work record lives on this computer only

GitHub no longer carries a copy of the work record: the issue, its labels,
the board, the native artifacts, the pull request and its reviews show the
todo one way, and the state database holds the only copy. `instrukt todo
refresh` is gone, and a computer no longer lists, picks up or reads todos
another computer created. Existing record comments on issues are left where
they are.

A todo this computer holds can carry artifact versions whose content only
GitHub has: versions another computer recorded, taken in by an earlier
build's pickup listing without their bodies. The new build reads artifacts
from the local record alone, so it cannot fetch them later. Before installing
it, restore them with the build you have. List the versions without content:

    sqlite3 ~/.instrukt/state/instrukt.db "SELECT t.project, t.slug || '@' || substr(t.id, 1, 8), v.name, v.digest FROM artifact_versions v JOIN todos t ON t.id = v.todo_id WHERE v.content IS NULL"

The list covers every todo this computer retains — live, delivered and
withdrawn ones alike — and names each by its exact address. In a checkout of
each project listed, read each version once with the installed build, which
fetches its content from GitHub, checks it against its digest and keeps it in
the record:

    instrukt todo artifacts diff <address> <name> <digest> <digest>

A version the command reports GitHub no longer serves stays without content.

### Evaluation reports cover the computer fleet; a shared cluster Redis grants the fleet query

`instrukt eval report` now covers every computer that shares this computer's
cluster Redis, unless `--computer` narrows it. Each computer's `instrukt run`
or `instrukt tick` keeps its entry on the fleet membership record and answers
evaluation requests over that cluster connection. The cluster Redis user
therefore needs the fleet query's permissions. A computer without
`redis.cluster.url` is unaffected and still reports on itself alone.

Where the cluster Redis is instrukt's own, the next `instrukt install`
rewrites its access list with these permissions and restarts it. Nothing else
is needed.

Where the cluster Redis is supplied by an operator, its access list is not
instrukt's to change. Before installing the new build on any computer that
configures `redis.cluster.url` there, in this order:

1. Grant the cluster Redis user these commands on instrukt's keys: `HSET` and
   `HGETALL` on `instrukt:fleet:members`; `RPUSH`, `BLPOP`, `LPOP`, `LLEN` and
   `EXPIRE` on `instrukt:eval:requests:*` and `instrukt:eval:reply:*`; and
   `MULTI` and `EXEC`. A user already scoped to `~instrukt:*` needs only the
   commands added, for example
   `ACL SETUSER <user> +hset +hgetall +lpop +llen +rpush +blpop +expire +multi +exec`.
2. On each such computer, run `instrukt install --check`. While any of these
   permissions is still denied, it reports a `fleet Redis` finding telling you
   to grant the fleet query's permissions to the cluster Redis user, then run
   `instrukt install`.
3. Run `instrukt install`.

Until a computer's user is granted these permissions, reports covering it list
it among their limitations, and its runner records the denial in its
`computer-fleet` worker state.
