---
description: 'Sources/ownership: global files & root AGENTS.md; `index.yaml` is sole authored source; never hand-edit generated entrypoints/runtime homes; knowledge in snippets.'
visibility: 'public'
---

# Agent Artifact Governance — Policy

## Rules

- Authored sources and generated output never share a location. A directory that is written by the platform is not also read as input.
<!-- planned-change:domain-skill-publication -->
- A repository has at most one generated instruction file: the `AGENTS.md` at its root, rendered from the repository's entry `index.yaml` — `docs/project/index.yaml` in a project, `docs/index.yaml` in a company home. It is committed with the repository, rendered at each commit from the repository's committed content alone, and opens with a line naming it as generated and where a change goes. That file is instrukt's own: each rendering writes it whole, whatever it held. No `AGENTS.md` below the root is generated. One there, or one at the root of a repository without its entry index, is removed only while its first line is exactly a line instrukt writes, or wrote when it rendered from a master.
<!-- change:domain-skill-publication -->
- A repository has at most one generated instruction file, its committed root `AGENTS.md`. Ordinary projects select it through their project index; company composition and release sources follow `project/instrukt/spec/feature/publication/agent-entrypoints`. Source findings retain the prior entrypoint. Generated-file identity and below-root removal follow that same owner; author sources rather than editing the output.
<!-- /planned-change:domain-skill-publication -->
- The project's root `AGENTS.md` is the rendering of `docs/project/index.yaml`: its `expanded` snippets in full with their closure, then its `listed` snippets as one line each, then the project's procedures carrying an `activation_trigger`. What the project includes is decided only by `docs/project/index.yaml`. The project's purpose is a snippet like any other, by convention the first `expanded` entry.

- Each configured agent runtime's user-scope instruction file — one for each agent runtime the selected runtime reports as configured, in the home it runs with — is computed from what is published on the computer: `general`'s section first — its `expanded` snippets in full, then its `listed` lines, then its triggered procedures and configured responsibilities — then one group per other published domain, carrying only its `index.yaml` `description` with the command `instrukt docs get --domain <x>`, then that CLI's `agents` snippets from `docs/general/index.yaml`. Expanded snippets sit under a heading naming their domain, with their own headings one level down. It opens with the same line naming it as generated. Whichever sync publishes `docs/general/` writes these files. No addendum or other authored source exists for them: a correction for one agent runtime is a `policy` snippet that `docs/general/index.yaml` names under `agents`.

- `instrukt docs get --domain <x>` renders a domain's `index.yaml` in the same shape — `expanded` in full with closure, `listed`, then its triggered procedures and configured responsibilities — `general` included. For an on-demand domain this rendering is the full content its line in the global file reaches.

- Each user-scope instruction file is instrukt's own. The sync that publishes `docs/general/` writes it whole every time, whatever it holds, keeps no record of what it wrote, and never removes one. Rules a person wants an agent runtime to read go into docs — a snippet `docs/general/index.yaml` selects, or an `agents` snippet for that runtime — never into the file, which the next sync overwrites. Before anything is published, `instrukt init` in a repository carrying `docs/general/` or `docs/domain/*` reports which domains it will claim and which global agent files the sync will write.

- No generated entrypoint is meant to leave an import in a runtime's import syntax outside code spans and fenced blocks; rendering inlines or names every reference instead, because an agent runtime reading `AGENTS.md` directly resolves an import outside its working directory only under an approval it may never have been given. A reference a rendering would leave is a finding, never left silently: a committed `AGENTS.md` with one keeps its previous content in the commit, which proceeds; a global file with one, reachable only through a domain's description line another project published, which the sync does not validate again, is written as rendered and named, and the sync goes on. A user-scope entrypoint inlines every required read from what is published on the computer. A committed `AGENTS.md` inlines what its repository holds and names doctrine another repository publishes by its id and the `instrukt docs get` command that reads it, and carries no configured value.
<!-- planned-change:domain-skill-publication -->
- A company's knowledge stands alone: its index and its documents reference only the company's own documents, never `general`, a domain or any other body. The index selects which documents the rendering holds in full and which it names by one line. The passage that frames a company rendering is fixed by instrukt and is no part of the index. The company's agents receive `general` through their baseline and instrukt's own procedure through their role.
<!-- change:domain-skill-publication -->
- A company's declared authored body and its reference boundary follow `general/policy/referencing-doc-snippets`. Authored company-specific instructions come from the release base; generic reading/navigation text is a separate publication asset. Neither is authored as a complete instructional Rust literal or duplicated into company-owned starters.
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
- A company's repository also carries the company's skill, in `skills/<key>/` at the repository's root, `<key>` being the company's key: the selection its `docs/index.yaml` makes, held as a skill outside any vendor's folder for people and agents who work for the company without a checkout, and carried to Claude as the company's plugin. It is generated output and no instruction file: no agent runtime loads it as one from a checkout, and it reaches its readers by being installed from the repository. It is rendered with the company's repository when the repository is created and whenever a caller asks for it, never at a commit, and the plugin's version is raised exactly when its rendering changes. The folder is instrukt's own: each rendering writes it whole, whatever it held. Never edit it; author the company's documents and the index that selects them.
<!-- change:domain-skill-publication -->
- A company's repository carries its generated installed skill under the unified publication contract `project/instrukt/spec/feature/publication/domain-plugin`. CI is its sole output writer; generation, hooks and integration write entrypoints only. Author company project knowledge and its index; never edit generated skill output.
<!-- /planned-change:domain-skill-publication -->
- The plugin catalog of a company's repository, `.claude-plugin/marketplace.json`, is the repository's and not instrukt's. A rendering of the company's skill sets the company plugin's entry there, which is that plugin's whole definition, and leaves every other entry and every other part of the file as it was. Where the repository holds no catalog, the rendering creates one listing the company's plugin alone.

- No rendering of instrukt's has a master. An `index.yaml` is the only authored source of a rendering, and it carries selection only: all knowledge lives in documentation under `docs/`, and developer-experience prose lives in the README. An `AGENTS.master.md` kept at a repository's root or in a subfolder as the source of the `AGENTS.md` beside it is a former master: instrukt renders nothing from it and never removes it. Knowledge agents need that sits only in a former master moves into documentation the entry index selects, or to the README, and the former master is deleted once nothing reads it as a source. The file's name decides nothing by itself: a document under `docs/` that the entry index selects is documentation, whatever it is called, is rendered as such, and is never moved, renamed or deleted on account of its name.

- The sync that writes the global agent files merges into each agent runtime's user settings exactly the keys that make that agent load its entrypoints, and touches no other key.

- No runtime-specific instruction file is generated in a repository. A runtime with an instruction file of its own reads the generated `AGENTS.md` directly, alongside any such file in its directory or above, under the setting publication merges into that runtime's user settings. A runtime-specific instruction file in a repository is that repository's own authored file and publication never writes it; an `AGENTS.override.md` at the root of a repository whose root `AGENTS.md` is rendered is reported as a finding of the committed rendering, because Codex reads it in place of `AGENTS.md`, and is never deleted.

- Generated entrypoints are build outputs — never edit them directly. They are a repository's root `AGENTS.md` and each agent runtime's user-scope entrypoint in its deployed runtime directory, under the one name that runtime reads user-scope instructions from. Author the source artifacts; new instruction text belongs in a snippet and the `index.yaml` that selects it, never in a generated file.
- Deployed runtime directories (`~/.{agent}/`) are also build outputs — never create or edit files there directly. Always author in source. This applies to every agent runtime, current and future: its runtime directory is always a deployment target, never a source.
- The generated documentation index is written by publication and the generated `AGENTS.md` by instrukt at each commit; do not hand-edit them. Author the documentation and the `index.yaml` they are rendered from.

Every rendering that holds a snippet or a company document in full — each user-scope instruction file, a repository's root `AGENTS.md`, and the skill of a company's plugin — holds that source's current compressed unit in its place, under the source's name, and the source's prose wherever its unit is stale or missing, deciding per source; a rendering that holds a unit carries the notation's legend once. A source's unit is committed in the repository that holds the source, under `docs/_compressed/` at the source's path relative to `docs/` (`general/spec/snippet-authoring-schema`), outside every position and named by no index. `instrukt docs get` and the domain read always return prose.

A user-scope instruction file lists its `listed` snippets and its triggered procedures under headings that carry the read command once. One that holds a unit names, near its top, the uncompressed copy publication keeps of it in the home — the same rendering with every source in prose, under a name no agent runtime loads — and how to read any snippet in full.

## Rationale

- One rendered file per repository, from one index, reaches every agent runtime the same way. Agent runtimes load an instruction file in a subfolder differently, and some not at all, so a rendering there reaches some agents and not others; the root file, with on-demand reads for what it lists, does not depend on how a runtime treats subfolders.
- A committed `AGENTS.md` reaches every agent that checks the repository out, including one on a computer or in a cloud where instrukt is not installed; an untracked one reaches only computers that render it. Rendering it from the repository's committed content alone makes it the same on every computer, so a commit never carries one computer's published doctrine or configuration, and no other computer's commit undoes it.
<!-- planned-change:domain-skill-publication -->
- A company's knowledge is consumed by the company's own agents, wherever its repository is checked out; a reference into doctrine published elsewhere would bind it to a computer that publishes that doctrine, and the agents already carry `general` in their baseline.
<!-- change:domain-skill-publication -->
- A company's declared body has to serve both checkout readers and installed-skill readers. The explicit release-base boundary supplies shared company knowledge without depending on an ambient doctrine installation.
<!-- /planned-change:domain-skill-publication -->
<!-- planned-change:domain-skill-publication -->
- A fixed company passage tells every company's agents the same thing about where the knowledge lives and how a change reaches them, whatever the company wrote. A passage a repository could replace would let one edit misdirect the agents that maintain that repository's knowledge.
<!-- change:domain-skill-publication -->
- Release-owned authored company instructions keep source/discovery and maintenance guidance consistent without turning runtime strings into a competing documentation owner.
<!-- /planned-change:domain-skill-publication -->
- A person or an agent working for a company through Claude without a checkout has no `AGENTS.md` to load. A plugin rendered from the same index brings them the same knowledge, and leaves the index the one place where that selection is decided.
- An installation takes a new copy of a plugin by its version. A version that changes without the rendering makes every installation fetch again; a rendering that changes without the version reaches none. The version is raised against the plugin one working tree holds, so rendered at each commit, two branches that are later merged would carry one version for different content.
- A plugin catalog lists plugins other tooling maintains and carries the repository's own name and owner. Changing only the company's entry leaves the rest as its owners made it.
- One generated entrypoint per repository serves every agent runtime. A per-runtime companion is a second generated file that can drift from the first, and for a runtime with an instruction file of its own, such a file in a directory or above it would otherwise stop `AGENTS.md` from loading at all; the both-files setting, honoured only in user settings, removes that shadowing without asking any repository to give up its own file.
- An agent's user settings belong to its user; changing only the keys that load the entrypoints leaves every other setting as the user made it.
- One authored selection per body of documentation — its `index.yaml` — means each rendering is decided in one place, reviewed like any other source. A second authored file beside it, however thin, is a second place a rendering is decided and a place where knowledge accretes outside documentation.
- Computing the global files from what is published, with no addendum of their own, leaves nothing to drift from the snippets: a correction for one agent CLI is an ordinary snippet with ordinary review and pending markers.
- The global agent files and a repository's root `AGENTS.md` are instrukt's. What a person writes into one by hand is replaced at the next sync or commit. A person's own instructions belong in documentation, from which the file is rebuilt every time. Reporting claims at adoption lets the owner see what a repository will take over before it does.
- instrukt renders nothing from a former master and never removes one: rendering from it would make a retired file a second source of a rendering, and removing it could destroy words a person wrote or a source another tool still reads.
- A file is judged by the part it plays, not by its name: the same name can be a former master at a repository's root and a selected document under `docs/`, and an instruction keyed on the name would move or delete knowledge that is already where it belongs.

- Reading authored input from a directory the platform also writes makes a file's provenance unreadable from its location: an author cannot tell their own work from generated output, and a regenerating deploy is free to overwrite something a human wrote. Keeping the source root out of every delivery location is what makes that class of loss unrepresentable rather than merely avoided by convention.

Agent runtimes cut or demote an instruction file past a size limit, dropping its last rules without saying so; holding each source as its current unit lets every runtime receive the whole selection. Deciding per source by the digest the unit was written from means a changed source reaches agents at once in prose, a unit that no longer matches its source never reaches one, and one change stales one unit. Units committed beside their sources make every checkout render the same bytes offline, and the uncompressed copy lets a person read exactly what agents were given.

## Scope

- Applies to every project that publishes with instrukt.

## Enforcement

- A repository's generated `AGENTS.md` is re-rendered at each commit, and the repository's CI catches one a commit left stale; user-scope entrypoints and the keys publication owns in deployed runtime directories are overwritten on each publication.
- Adoption and project analysis (`sdlc/procedure/project-analysis`) move what a former master holds into documentation the entry index selects; commit review catches knowledge left there and a selected document under `docs/` moved, renamed or deleted on account of its name.
- The `pre-commit` section removes an `AGENTS.md` instrukt rendered below a repository's root at the next commit, and `instrukt docs render --check` names one a commit left.
<!-- planned-change:domain-skill-publication -->
- `instrukt docs plugin --check` names each file of a company's plugin that is behind the company's documents; a file of the plugin edited by hand is replaced at the next rendering.
<!-- change:domain-skill-publication -->
- The unified publication check compares skill output without writing; stale or hand-edited generated files are replaced by the next successful CI rendering (`project/instrukt/spec/domain/publication`).
<!-- /planned-change:domain-skill-publication -->
- Rules written by hand into a generated entrypoint — a committed `AGENTS.md` or a user-scope file — are a defect: the next rendering overwrites them; relocate them to a snippet.

## Exceptions

- None.
