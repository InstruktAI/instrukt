---
description: 'Read role help first, load each domain once at entry, filter discovery, follow closures, and obtain external documentation on demand.'
visibility: 'public'
---

# Context Retrieval — Policy

## Rules

- **Read your role's commands before work.** Before doing anything, run
  `instrukt --help` and read the commands your role has. An action that help
  does not offer you goes back to the dispatcher in your output, which can
  change the assignment.
- **Read a CLI's built-in help before operating it.** When a domain, project,
  or task names a CLI tool, read its supported help surface (such as `--help`,
  `-h`, subcommand help, or `man`) to discover its current commands, arguments,
  and flags before invoking it.
<!-- planned:command-output-schemas -->
- **Script the instrukt data you chain or filter.** When work chains instrukt
  commands or needs only part of what one reports, write a script against
  their structured output, run it, and read only its result. A command's help
  names how to print the shape of that output; read the shape before writing
  the script.
<!-- /planned:command-output-schemas -->
<!-- planned-change:system-bootstrap-and-on-demand-general -->
- **Read a domain's rendering once, at entry.** When a task enters a knowledge
  domain, run `instrukt docs get --domain <domain>` and read its output in
  full, unless that domain's contracts are already loaded this session. A task
<!-- change:system-bootstrap-and-on-demand-general -->
- **Read a domain's rendering once, at entry.** When a task enters a knowledge
  domain, run `instrukt docs get --domain <domain>` and read its output in
  full, unless that domain's contracts are already loaded this session. When
  entering any domain other than `general`, also load `general` (`instrukt docs
  get --domain general` together with `instrukt docs get --domain <domain>`) so
  shared operating doctrine is active alongside domain contracts. A task
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
  enters `sdlc` when it writes or changes code or tests, and then also reads
  the core and testing policies of each language whose code it touches
  (`sdlc/policy/<language>/core` and `sdlc/policy/<language>/testing` where
  the language has them). A task that makes an architectural or structural
  decision also reads `sdlc/principle/design-fundamentals` with
  `instrukt docs get <id>` before deciding. A task that adds or changes a
  pipeline also reads `sdlc/policy/ci-pipeline-conventions` first. The rendering is the
  domain's mandatory contract in one pass: its `expanded` snippets with their
  closure, its `listed` snippets as one line each, and its triggered
  procedures. Your global agent file names each published domain with that
  command; a snippet that always needs a domain names it in its
  `## Required reads` by its bare name.
- **`instrukt docs` is the entry point for discovery, and always filtered.** Use
  `--domain`, `--areas` and the other filters; an unfiltered index floods the
  context. Retrieve before any task where missing context could alter
  decisions.
- **Three phases:** filtered index, then `instrukt docs get <id>` for the selected
  ids, then the ids listed under `# Required reads (not loaded)` in that
  response. Dependencies are never expanded inline by default; `--closure`, on
  any snippet, takes them in the same pass.
- **A listing line leads to the command to run**, on the line itself or once
  in the heading over its run of lines. A triggered procedure's line leads to
  `instrukt docs get <id> --closure`, which delivers the procedure with its
  transitive required reads in one pass; a scheduled job's startup
  instruction does the same for the procedure its declaration names. A listed
  snippet's line leads to `instrukt docs get <id>`, which keeps the explicit
  follow-up flow.
- **A compressed section holds its source's rules, not its prose.** In an
  instruction file or domain read carrying the notation legend, apply each
  compressed section's rules as written. When a case, exact wording or reason
  remains open, read its named source in full with `instrukt docs get <id>`
  first; direct and closure reads remain authoritative prose.
- **Find evolving work where its scope belongs.** When continuing research,
  a brainstorm, design or handoff, use `instrukt workspace list` in the
  relevant project or global scope to find existing work before opening a
  workspace (`general/procedure/living-workspace`). Use only the scope your
  assignment admits; return a refusal to the dispatcher rather than widening
  access.
- **Search past conversations when the recorded sources miss.** When they do
  not show what you are designing or what the human says exists, search
  past conversations (`general/concept/conversation-search-layers`).
  A hit is a dated lead to verify, never a decision.
- **Reuse external source checkouts.** Before cloning an external repository,
  follow `general/procedure/git-repo-ingestion` to check its fixed local cache
  location and reuse the checkout with plain git and native search.
- **External documentation on demand.** Use available documentation lookup
  tools such as Context7, or authoritative upstream documentation, to ground
  external behavior when needed.

## Rationale

Reading the help first means work is not planned around a command the role
cannot run. Reading a CLI's own help surface gives its current commands,
arguments, and flags directly from the installed tool.

<!-- planned:command-output-schemas -->
A script keeps what the commands print along the way out of context: the
agent reads the result it asked for, not every intermediate listing. A shape
read from the command is the one it prints now; one recalled from an earlier
run or inferred from prose may have moved.
<!-- /planned:command-output-schemas -->

Immediate context prevents drift from established policy, architecture, and
procedure. The rendering, not the files behind it, is what an agent reads: it
leaves undelivered content out and resolves every reference, so the agent
grounds in the current contract. External behavior is checked against its
upstream authority when the task needs it.

A design is spoken before it is recorded, so when the recorded sources miss,
a conversation may be the only place it exists; being dated and unreviewed,
what it holds is a lead and not a decision.

A compressed section keeps every rule of its source with one clause of
reason and leaves the rest of the reasoning in the source, which stays the
authority for a case the rules do not settle.

## Scope

All agents, all projects, all tasks.

## Enforcement

Reviewers treat domain work begun without the domain's contracts loaded as a
process miss; the remedy is to load them before continuing.

## Exceptions

None.
