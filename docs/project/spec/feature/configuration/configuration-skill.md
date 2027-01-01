---
description: One runtime-neutral agent skill configures participating computers through local instrukt commands, with runtime-specific coordination and verification.
---

# Configuration Skill — Spec

## What it is

The `instrukt-configure` Agent Skill guides a developer through configuring
one computer or a cluster. Its runtime-neutral entry settles the desired
outcome, reads existing state, assigns each computer its local configuration
work and verifies the result. Runtime-specific instructions coordinate local
agents; instrukt configuration and installation commands remain local.

## Canonical fields

### Skill package and entry

The package entry is `skills/instrukt-configure/SKILL.md`. The entry's Agent Skills frontmatter
uses `name`, `description` and optional `license`, `compatibility`, `metadata`;
the description is at most 1024 characters. Runtime actions are configuration
values retrieved through the shared native-operation procedure, not packaged
runtime-specific Markdown.

The developer supplies a checkout or a copy of this complete skill directory
to the configuring agent on each participating computer. This is a source
artifact entry, independent of a plugin, package distributor or release
installer. An absent instrukt binary or required command is a reported
prerequisite, not an installation mechanism supplied by this skill.

### Configuration facts and agreement

Each computer owns its global layer, `~/.instrukt/instrukt.yaml`. Projects own
their project layers. There is no shared instrukt layer, fleet state service
or new project-owner-machine routing key. Configuration management outside
instrukt distributes agreed facts, including any operator-managed dotfiles.

<!-- planned-change:webhook-verification-at-consumer -->

| Fact | Agreement and scope |
| --- | --- |
| `ingress.computer` | All participants use the same existing stable instrukt machine ID for the one ingress. A runtime environment ID or hostname does not substitute for it. |
| `nats.cluster.url` | All event, fleet, merged-history and sign-in participants name the same cluster NATS server. URL spellings may differ when they resolve to that same server. |
| Project identity and placement | The coordination brief records which computer holds each participating project and its local checkout. Project `project` identity and source declarations identify the same project wherever needed. This is a configuration-management fact, not a new YAML key or a replacement for todo claims. |
| `ingress.reactions` | All participants use the same existing stable instrukt machine ID for the one computer that reacts to external facts, or all leave it out so the ingress reacts. |
| Ingress source homes | Every project declaring inbound sources has its adopted checkout on ingress, and every company home declaring them has its `company.yaml` there; their signing references resolve in the owner-only secrets file of the declaring home on the ingress computer. |
| Reacting homes | The homes external procedures run in exist on the reacting computer: the project checkouts and company homes the facts' origins name, with their published procedures and a chosen runtime. They need not exist on the ingress when it is not the reacting computer (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). |
| `ingress.port` | The receiver and its local edge agree on this port; other computers need not share it. |

<!-- change:webhook-verification-at-consumer -->

| Fact | Agreement and scope |
| --- | --- |
| `ingress.computer` | All participants use the same existing stable instrukt machine ID for the one ingress. A runtime environment ID or hostname does not substitute for it. |
| `nats.cluster.url` | All event, fleet, merged-history and sign-in participants name the same cluster NATS server. URL spellings may differ when they resolve to that same server. |
| Project identity and placement | The coordination brief records which computer holds each participating project and its local checkout. Project `project` identity and source declarations identify the same project wherever needed. This is a configuration-management fact, not a new YAML key or a replacement for todo claims. |
| `ingress.reactions` | All participants use the same existing stable instrukt machine ID for the one computer that reacts to external facts, or all leave it out so the ingress reacts. |
| Webhook homes | Every project or company home declaring inbound sources exists on the reacting computer, and its signing references resolve there in the declaring home's owner-only secrets file. The ingress holds neither (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). |
| Reacting homes | The homes external procedures run in exist on the reacting computer: the project checkouts and company homes the facts' origins name, with their published procedures and a chosen runtime. They need not exist on the ingress when it is not the reacting computer (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`). |
| `ingress.port` | The receiver and its local edge agree on this port; other computers need not share it. |

<!-- /planned-change:webhook-verification-at-consumer -->

For product feedback the option to omit the reacting computer applies
only to installations without collection. For a collector, agree on
distinct ingress and reacting identities and a TLS-first cluster with
storage off ingress. Keep public listeners off the reacting computer.
Check the receiver edge limits, broker permissions, authorized screening
providers, private runtime links and explicit administrator route before
enabling collection. Prepare the reader before enabling intake. Verify
each side with `instrukt install --check`. Sending is an independent
machine opt-in. Keep destinations and credential references in the
global layer alone
(`project/instrukt/spec/feature/configuration/layered-configuration`,
`system/policy/information-boundaries`).

These are the cross-computer and edge-local agreements in
`project/instrukt/spec/feature/configuration/layered-configuration` and
`project/instrukt/spec/feature/runner/module-installation`. The local NATS server,
the key's seed, runtime selection, tick policy and project-specific module
overrides remain local. Secret material stays at its declaring computer;
coordination carries references and verification findings.

### Runtime-neutral configuration work

The skill reads configuration before asking questions and asks the developer
only for unresolved intent or facts instrukt cannot answer: participating
computers, runner runtime selection (`runner.runtime`, which enables event
transport and standing procedure activation automatically), desired module
enablement (project-only `modules.todos`, default on for adopted repositories
and implicitly enabling blueprint; and global-only `modules.history`, default
on), ingress and reacting computer choice, operator-supplied cluster endpoint
and project placement. Existing choices are kept unless the requested outcome
changes them. The agent's host does not select a runtime, and an unknown name is
a finding.

The selected `runner.runtime` chooses the configured action values rendered
by `general/procedure/ai-to-ai-operations`, retrieved on demand by the skill. Each target still retains its own runtime
choice. Without an available route, the developer runs the same skill locally
on each computer with the agreed facts. Local core configuration remains usable
without a runtime; runtime-dependent enablement follows capability validation.

On each computer the agent uses `instrukt -h` and command `-h` to discover the
installed surface, `instrukt config get [--global] [--json]` and
`instrukt config get --revision [--global]` to read settings and revisions,
then `instrukt config patch --revision <rev> [--global] --from-file <file>`
and `instrukt config validate [--global]` to record and check only the intended
differences. Missing layers use `instrukt config init [--global]`. A stale
revision requires a fresh read and recomputed difference.

Explain both default-on modules and their single-layer ownership:
`modules.history` is global-only and defaults on (demanding the local NATS
server on operator computers for optional merged search over the cluster NATS
endpoint; local history search needs no NATS), and `modules.todos` is
project-only and defaults on for adopted project repositories (requiring GitHub,
making `main` integrator-only, and enabling blueprint automatically). Event
transport and standing procedure activation require no separate toggle and run
automatically whenever `runner.runtime` is configured. A plain non-runner
core-only setup leaves `runner.runtime` unset, sets global `modules.history:
false`, and sets project `modules.todos: false` per repository. When
`modules.todos` is active on an adopted repository and `instrukt docs validate`
flags unknown pending slugs from a legacy TeleClaude workspace
(`pending-slug-unknown`), assess each legacy slug against its real remaining
need before migrating it into an instrukt todo or removing stale pending doc
references — never blindly carry dead legacy slugs.

Only enabled modules authorize their infrastructure. After recording desired
settings, the local agent uses `instrukt install` with the module scope
supported by `project/instrukt/spec/feature/runner/module-installation`
(`todos`, `events`, `history`, or `conversations`; `todos` or bare `instrukt
install` converges blueprint's `graphifyy`) to converge demanded infrastructure,
then `instrukt install --check` with the same scope and relevant `instrukt ticks
status` / `instrukt events status`. Disabled-module withdrawal uses the
installation contract's full demand read. Reruns preserve matching settings and
working resources, and repair differences through the same commands.
Installation findings remain distinct from valid configuration; they retain
their named repair doors.

### Agent profiles and readiness

Read the effective selection with `instrukt config get --agents [--json]` and
its revision with `instrukt config get --agents --revision`, and show the
effective role candidates with `instrukt config show agents` before changing
model selection. Detect ACP
instances already configured in T3, ask where the developer wants them in that
order, and record their profiles and the affected roles’ complete candidate
lists, preserving account routing and unrelated settings, with
`instrukt config patch --agents --revision <rev>`. A stale revision requires a
fresh read and recomputed difference. For a supported harness not ready, guide
login or key setup and wait for readiness. Keep agent runtimes' model-provider
keys with T3. instrukt creates no T3 provider instance and implements no ACP.
Selection and upgrade semantics belong to
`project/instrukt/spec/feature/configuration/agent-selection`; editing the
agents file belongs to
`project/instrukt/spec/feature/configuration/configuration-editing`.

For untrusted-text screening, the skill records the operator's chosen
endpoints in priority order under global `llm.screening`
(`project/instrukt/spec/feature/configuration/layered-configuration`).
It explains who can receive the full prompt, the cost of additional attempts
and how to keep processing local. It asks for plain models without built-in
search or browsing because the client cannot enforce that property
(`project/instrukt/spec/feature/screening/capability-free-calls`).

For voice-message speech-to-text (`llm.transcription` in the global layer,
`project/instrukt/spec/feature/configuration/layered-configuration`), macOS
needs no manual recording: `instrukt install` places the local speech-to-text
server and writes `llm.transcription` itself while a company home declares a
connector (`project/instrukt/spec/feature/runner/module-installation`, Local
speech-to-text server). On Linux and in isolated company guests, record the
public OpenAI-compatible speech-to-text endpoint the person brings (`url`,
`model`, optional `${NAME}` `api_key`, and optional `timeout`); tell them that
pointing `llm.transcription` at a public endpoint sends members' voice messages
off the computer, and in a company guest that a speech server on the host box
is not on the guest's loopback and is reached only at an `https` address.

Write instrukt-owned signing and `llm.*` API key secrets only through
`instrukt secrets set` or `instrukt secrets generate`, without echoing values.
Every computer's interactive and scheduled paths read its one protected
machine-local file (`project/instrukt/spec/feature/configuration/owned-files`).

### Roles and GitHub Apps

Read the effective role map, classes and scoped bundles together with model
selection. Preserve the shipped event-handler/default fallback and validate
changed action and bundle references under
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.

GitHub setup follows `project/instrukt/spec/feature/work/github-apps`: reuse the
three Apps an installation already has, otherwise guide their creation
and installation, verify the actual App/bot identities and repository/board
permissions, and record machine-global public profiles plus per-role App
references in the existing `roles` map. Write App keys only through
`instrukt secrets set`. Verify installation-token issuance and distinct author/
reviewer actors without exposing keys or tokens. A missing permission or failed
identity/issuance check leaves setup visibly incomplete with its repair door.

### Runtime coordination

The shared operation procedure renders `runtime.discover_environments`,
`runtime.connect_environment` and `runtime.dispatch_remote` through `@config`.
Their entries carry native or capability-gap route instructions; the skill and
workflow contain no runtime-specific call or packaged runtime route. The names,
required inputs and T3 values are owned by layered-configuration.

The coordinating agent assigns one local brief per participating computer,
including local work. Each agent receives agreed facts, intended settings,
project paths, the skill package and a report destination. Each performs its
own computer's configuration and verification and returns completed changes and
unmet prerequisites. The coordinator compares reports for agreement and retains
partial success; inaccessible computers stay incomplete. Runtime environment
addresses and instrukt machine IDs remain separate observed facts; each
computer's machine ID is read from its `instrukt events status`.

The rule that retained readers are prepared before their producers
(`project/instrukt/spec/feature/runner/module-installation`) includes the
reacting computer when it is another computer than the ingress: it is
configured and installed, with its consumer prepared, before the ingress starts
receiving. A consumer prepared later starts at the stream's end and misses the
facts published before it.

## Use cases

<!-- planned-change:webhook-verification-at-consumer -->

#### UC-CS1: Configure a two-computer cluster

```gherkin
Given a developer wants two linked computers to use instrukt events
And has selected one ingress and one reacting computer and supplied the cluster connection and project placement
When the developer runs the configuration skill using T3's configured action values
Then one local configuration task per computer records and verifies its intended settings
And both computers agree on ingress identity, reacting computer identity, the logical cluster store and project placement
And only ingress installs the demanded receiver with its declaring source homes
And the developer receives each computer's configuration and infrastructure verification results
```

<!-- change:webhook-verification-at-consumer -->

#### UC-CS1: Configure a two-computer cluster

```gherkin
Given a developer wants two linked computers to use instrukt events
And has selected one ingress and one reacting computer and supplied the cluster connection and project placement
When the developer runs the configuration skill using T3's configured action values
Then one local configuration task per computer records and verifies its intended settings
And both computers agree on ingress identity, reacting computer identity, the logical cluster store and project placement
And only ingress installs the demanded receiver, and only the reacting computer holds the declaring source homes and their secrets
And the developer receives each computer's configuration and infrastructure verification results
```

<!-- /planned-change:webhook-verification-at-consumer -->

#### UC-CS2: Repair one computer that drifted

```gherkin
Given a developer's cluster has one computer whose configuration or owned infrastructure differs from the agreed setup
When the developer reruns the configuration skill to repair that computer
Then the agent reads its current configuration and repairs only the intended differences
And matching settings, working resources and retained consumer progress are preserved
And verification reports any remaining unmet prerequisite separately from completed changes
```

#### UC-CS3: Configure a computer without a runtime route

```gherkin
Given a developer has a participating computer without an available runtime coordination route
When the developer asks the skill to configure the cluster
Then the skill supplies the agreed facts and local instructions for that computer
And the developer can run the same skill there to configure and verify it locally
And cluster completion remains pending until that computer's verification is available
```

#### UC-CS4: Keep module infrastructure tied to the developer's enablement

```gherkin
Given a developer wants only core configuration on a computer
When the configuration skill records and verifies that setup
Then it keeps module enablement at the developer's chosen settings
And it installs no module infrastructure for that core-only project
But when the developer enables a module
Then the local agent records that choice and installs and checks only the infrastructure demanded by enabled projects
```

#### UC-CS5: See incomplete cluster setup when a computer is unavailable

```gherkin
Given a developer requests configuration across participating linked environments
And one environment is unreachable or lacks permission to run a local task
When the configuration skill collects the results
Then it reports completed configuration and verification for reachable computers
And it names the incomplete computer and the prerequisite for continuing there
And it offers the local skill path for that computer without claiming cluster completion
```

## Known caveats

- Distribution and binary installation are outside this package's contract.
  The skill directory must already be readable where an agent runs it.
- Agreements are checked from participating agents' observations, not an
  atomic cluster transaction. Concurrent changes require rereading revisions;
  partial completion is reported per computer.
- There is no dedicated project-owner-machine configuration key. Project
  placement follows existing adopted homes and intake/claim contracts.
- Local command availability can lag this pending specification. Missing
  commands leave the relevant work incomplete.
- Linking, authentication, edge TLS/provider registration and provision of
  the cluster NATS server remain operator prerequisites.

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](layered-configuration.md)
- [project/instrukt/spec/feature/configuration/configuration-editing](configuration-editing.md)
- [project/instrukt/spec/feature/runner/module-installation](../runner/module-installation.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](../runner/single-ingress-webhook-termination.md)
- [general/policy/agent-facing-text](../../../../domain/general/policy/agent-facing-text.md)
