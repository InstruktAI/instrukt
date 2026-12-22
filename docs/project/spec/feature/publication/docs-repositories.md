---
description: Docs repositories — adoption, publication and ownership of doctrine positions, the release boundary and bringing an alternative doctrine source.
---
# Docs Repositories — Spec

## What it is

An adopted docs repository supplies doctrine through its `system` and domain
positions. Anyone may fork it, change it or bring a repository of their own;
instrukt publishes the adopted source and enforces its format, without
depending on its wording. The release-supplied company base follows
`project/instrukt/spec/feature/publication/company-plugin`.

## Canonical fields

### A docs repository

- A docs repository is an adopted project whose committed main holds
  ordinary documentation positions: `docs/system/`, one or more
  `docs/domain/<x>/` (including `docs/domain/general/` when present), or both.
  Publication's source admission decides which
  positions enter ordinary publication
  (`project/instrukt/spec/domain/publication`, Company-only source admission).
  No setting declares those ordinary positions. A domain that defines a
  workflow carries it in `docs/domain/<x>/workflow/`
  (`project/instrukt/spec/feature/workflow/workflow-definition`).
- A domain is a body of knowledge one publisher is the authority on,
  published as one unit — its own schema, its own index, optionally its own
  workflow — named after what it is about, never after a category it belongs
  to. `system` and `project` are reserved and never a domain's name. Agents
  find a domain by its `description` and its procedures' activation
  triggers; there are no tags.
- A computer obtains a docs repository by cloning it and adopting it. Its
  own sync publishes its positions into `~/.instrukt/docs/`, triggered like
  any project's. The company-base release source follows
  `project/instrukt/spec/feature/publication/company-plugin`; it imports no
  other doctrine into the release.
- Each domain, and `docs/system/`, has one owner on a computer. A second
  repository claiming either is refused and the refusal names the current
  owner (`project/instrukt/spec/feature/publication/project-publication`).
  Ownership is recorded internally under `~/.instrukt/state/`; no repository
  authors it.
- The repository that owns `docs/system/` renders the global agent files
  (`project/instrukt/spec/feature/publication/agent-entrypoints`).

<!-- planned:ops-domain-and-host-publication -->
- A domain whose `index.yaml` sets `publish: host` (default `all`) is validated
  and checked for units and runtime budgets like any other domain, and is
  published by default on standard host installations (zero flags required).
  When the machine's global configuration sets `installation.guest: true`
  (`project/instrukt/spec/feature/configuration/layered-configuration`), both
  checkout publication (`instrukt sync`), release-carried platform
  documentation (`instrukt install` and `instrukt install --check`), and
  adoption claims preview (`instrukt init`) exclude `publish: host` domains,
  retracting any previously published copy and omitting it from global agent
  files; toggling `installation.guest` back to `false` restores publication
  cleanly.
<!-- /planned:ops-domain-and-host-publication -->

### What a project takes from a docs repository

| Need | Comes from |
| --- | --- |
| Always-on bootstrap in every agent's global file | the `docs/system/` owner's `index.yaml` selection |
| A domain's core set in its own docs | a required read naming the domain by its bare name, meaning that domain's `expanded` set, or a required read naming a snippet id (`project/instrukt/spec/domain/docs`) |
| Its workflow, when `todos` is on | the published domain named by `workflow.domain` (default `sdlc`) |
| The roles its workflow dispatches | that domain's `workflow/workflow.yaml` `roles:`; subscribed procedure roles are independent |
| Its starting `docs/project/schema.yaml` | the published `sdlc` domain's `schema.yaml`, copied once by `instrukt init` (`project/instrukt/spec/feature/repository/project-initialization`) |
| Retrieval during work | `instrukt docs index`, `instrukt docs get <id>` and `instrukt docs get --domain <x>` over everything published on the computer |

A project's `docs/project/` is authored beside its code and published from
committed main to `~/.instrukt/docs/project/<slug>/…`. It may reference doctrine
but never claims that doctrine's `system` or domain namespace.

### The boundary

- instrukt validates what a docs repository publishes: the snippet format,
  each position's `index.yaml` and `schema.yaml`, the workflow format and its
  roles, and the structure of its compressed units
  (`project/instrukt/spec/feature/publication/compressed-units`). A repository that does not fit — including one written for a newer
  instrukt — is refused at sync with its findings, and the previous
  publication stays.
- Docs name instrukt's commands; an agent reads a command's contract from the
  installed binary with `instrukt <command> -h`. instrukt reads a docs
  repository only through its declared formats — frontmatter, required reads,
  `index.yaml`, `schema.yaml`, configured-value directives, workflow files
  and the frontmatter of its compressed units
  (`project/instrukt/spec/feature/publication/compressed-units`) — never
  through its prose.
- Published documentation runs nothing on the computer that reads or publishes
  it (`project/instrukt/spec/feature/docs/progressive-retrieval`).
- A project that needs a domain no adopted repository publishes on the computer
  — a required read into it or naming it, or a `workflow.domain` naming it —
  is told which domain is missing and that a docs repository publishing it
  must be adopted.

### Bringing your own

A developer replaces a domain by forking the repository that publishes it, or
by authoring their own. To switch owners on a computer, the current owner
removes the position from its main (its retraction releases the claim) and
the new repository then publishes it. A docs repository may also publish
domains under names of its own; a project selects such a workflow with
`workflow.domain`.

### instrukt's own repository

instrukt's repository is a consumer like any adopting project: it carries
`docs/project/` and takes its doctrine from whichever docs repository
publishes it on the developer's computer.

## Use cases

### UC-DOR1: A developer gives their computer its doctrine

```gherkin
Given a developer has instrukt and a docs repository holding always-on doctrine and doctrine domains
And the repository also holds company-only release knowledge for separate company-skill publication
When they clone that docs repository and adopt it
Then its doctrine is published on their computer
And every supported agent on the computer starts with the always-on doctrine and a line for each published domain
And the company-only release knowledge is absent from ordinary publication and agent instructions
And agents in the developer's other projects read that doctrine
```

### UC-DOR2: A developer brings their own doctrine

```gherkin
Given a developer's computer publishes a domain from one docs repository
When they adopt their own docs repository holding the same domain
Then its publication is refused and names the current owner
When the first repository removes that domain and their own repository publishes it
Then their projects read their own repository's version of the domain
```

### UC-DOR3: A project needing doctrine the computer lacks is told what to adopt

```gherkin
Given a developer's project needs a domain that no adopted docs repository publishes on their computer
When they validate or publish the project
Then they are told which domain is missing
And that a docs repository publishing it must be adopted
```

<!-- planned:ops-domain-and-host-publication -->
### UC-DOR4: Host-scoped domains publish on hosts and stay excluded on company guests

```gherkin
Given a docs repository or release bundle carries a domain whose index sets publish to host alongside default domains
When installation or publication runs on a standard host without guest mode enabled
Then the host-scoped domain is published, claimed, indexed, and advertised in global agent files
When the machine enables installation.guest in global configuration and installation or publication runs again
Then the host-scoped domain is excluded and retracted from published docs, claims, index, global agent files, and adoption previews while default domains remain published
And read-only installation checks pass without expecting the excluded host-scoped domain
And document validation still validates the host-scoped domain and fails on findings inside it
When installation.guest is turned back off and installation or publication runs again
Then the host-scoped domain is published and advertised again
```
<!-- /planned:ops-domain-and-host-publication -->

## Known caveats

- Until our docs repository is split out of instrukt's repository, instrukt's
  repository is that docs repository and carries `docs/system/`,
  `docs/domain/general/` and `docs/domain/sdlc/` itself.

## See Also

- [project/instrukt/spec/domain/publication](../../domain/publication.md)
- [project/instrukt/spec/feature/publication/project-publication](project-publication.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](agent-entrypoints.md)
- [project/instrukt/spec/feature/workflow/workflow-definition](../workflow/workflow-definition.md)
