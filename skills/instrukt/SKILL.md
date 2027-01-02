---
name: instrukt
description: Install, set up, extend or change instrukt, or inspect what instrukt is doing on this computer, including before it is installed or configured. Read current state first; instrukt -h lists commands.
license: FSL-1.1-ALv2
compatibility: Requires the instrukt binary (installed below when absent) and a POSIX shell; skill installation uses npx.
---

# Instrukt cockpit

Start every visit with `instrukt status --json`. If the binary is absent,
install the latest stable release for this computer, then read the state:

```sh
curl -fsSL https://github.com/InstruktAI/instrukt/releases/latest/download/install.sh | sh
```

Use `instrukt -h` and the relevant command's help to discover its current
surface. If a required command is unavailable, report that prerequisite and
keep the unfinished part pending.

Guide the human's request from the observed state:

- **Adopt a repository:** work in the repository they name. If adopted, report
  what it publishes. Otherwise run `instrukt init` and show the files and claims.
  If init retained `.instrukt/adopted/AGENTS.md`, review it with the human
  before the first commit: move its purpose into a project snippet named first
  in the index's `expanded`, and each instruction into a project snippet of
  its type with its index entry, using `instrukt docs schema docs/project`.
  Remove the kept copy after that review. When adopting an existing codebase or
  repository with docs outside `docs/project/` and `sdlc` is published, run
  `sdlc/procedure/project-analysis`
  (`instrukt docs get sdlc/procedure/project-analysis --closure`) to harvest
  existing docs and conventions into `docs/project/` and `docs/project/index.yaml`.
  The first commit to main starts publication; leave that commit pending until
  the human directs it.
- **Configure or switch a module:** two switches remain: project-only
  `modules.todos` (default `true` for adopted project repositories, which also
  enables blueprint implicitly; set `modules.todos: false` on company homes,
  docs-only repos, or non-GitHub/core-only repositories without an integrator)
  and global-only `modules.history` (default `true` machine-wide). Event
  transport and standing procedure activation have no `modules.events` toggle
  — they are active automatically whenever `runner.runtime` is configured in
  the global layer (or on a dedicated receive-only ingress host), while plain
  non-runner CLI machines without `runner.runtime` remain NATS-free. For
  todos, establish from status whether the project's code is on GitHub; for a
  non-GitHub or core-only repository without an integrator, opt out explicitly
  with `modules.todos: false` via `instrukt config patch`. Establish the chosen
  runtime's required adapter capabilities; report absent prerequisites and keep
  the module off until they are met. When `modules.todos` is active (by default
  or explicitly enabled) and `instrukt docs validate` flags unknown pending
  slugs from a legacy TeleClaude workspace (`pending-slug-unknown`), assess
  each legacy slug against its real remaining need before migrating it into an
  `instrukt` todo or removing stale pending doc references — never blindly
  carry dead legacy slugs. Ask only for module values the computer cannot
  supply. Write the owning layer with revision-checked `instrukt config patch`,
  validate, then run `instrukt install`, `instrukt install --check` and
  relevant `ticks status` or `events status` for runner modules.
- **Let agents receive whole documents:** do this when setting up a computer
  and when an agent CLI is added. An agent CLI hands its agent only part of a
  command's output once that passes a limit, and documentation is often
  longer. These settings files belong to the human: with their agreement,
  back up each file in the home that agent CLI runs with and set its key,
  keeping a higher value already there. Claude Code 2.1.261 or later:
  `"bashOutputMaxChars": 128000` in `settings.json`. Codex:
  `tool_output_token_limit = 50000` at the top level of `config.toml`; its
  agents also ask for that room on each read, as their rendered instructions
  say. Confirm it in a new session of each agent CLI: with `sdlc` published,
  `instrukt docs get --domain sdlc` reaches the agent whole, matching the size
  its first line states.
- **Reconfigure:** read current settings and revision, patch the owning layer,
  and validate. For account profiles, role candidates, classes, capabilities,
  GitHub Apps, and connecting a project to GitHub webhooks (project App
  webhook permission, cluster ingress agreement, source declaration, repository
  webhook creation, and delivery/refusal checks), read the configuration skill
  at
  `https://raw.githubusercontent.com/InstruktAI/instrukt/<ref>/skills/instrukt-configure/SKILL.md`,
  using `v<version>` from the installed stable binary in `instrukt status --json`
  (or `main` when running `edge` or a development build).
  It discovers existing ACP instances and guides provider login. Keep agent
  runtimes' provider creation with T3 and their model-provider keys with their
  harness. Reuse configured GitHub Apps or guide creation/installation of the
  distinct project, author and reviewer identities. Store instrukt-owned secrets
  (including webhook signing, GitHub App keys, and `llm.*` endpoint API
  keys) through `instrukt secrets set/generate` in the protected machine-local
  secrets file.
- **Other requests:** use `instrukt -h` and `instrukt docs` to find the owning
  command or contract. This cockpit covers platform setup on the computer
  (binary, adopted repositories, runtime, models, GitHub Apps, modules); to
  onboard a company (company home, members, connectors, and business services),
  load
  `instrukt docs get company/procedure/onboarding/overview --closure`
  once platform setup stands.

Ask for human-owned choices: runtime, which documentation repository to adopt
when none publishes, role model choices and git authors, modules, and required
module values. Obtain discoverable machine facts through status and help.
After every configuration or secret write, run `instrukt config validate` (for
the written layer) and ask again about what is still needed.
Use the CLI to edit each configuration file. Read `instrukt config get --agents --json` to confirm the installed schema
and `instrukt config show agents` for effective choices. On schema 5 use the
configuration skill's complete role candidate lists and `instrukt config patch
--agents --revision <rev>`. Keep model choices off todos. Keep this skill stateless and unchanged during setup.

Finish by reading `instrukt status` and report the result and any unmet
prerequisites. To install this cockpit for the computer's agent CLIs:

```sh
npx skills add InstruktAI/instrukt@v<version> --skill instrukt -g -y
```

An agent CLI loads an installed skill in its next session. The release installer
prints the matching pinned skill command for the installed release, and
self-update keeps the installed binary current on its channel.
