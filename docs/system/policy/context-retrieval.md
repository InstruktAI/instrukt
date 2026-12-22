---
description: 'Role help and CLI help are the current command surface; load each domain at entry and again after every summary of the conversation, filter discovery, follow closures, and obtain external documentation on demand.'
visibility: local
---

# Context Retrieval — Policy

## Rules

- **`instrukt --help` shows the commands your role has.** The list differs per
  role. Read it when your work will use instrukt commands you have not yet
  seen in this session.
- **A CLI's built-in help is the authority on its current interface.**
  Commands, arguments and flags change between versions, and what you remember
  may describe an older one. Read the help surface (`--help`, `-h`, subcommand
  help or `man`) for a command or flag you have not seen work in this session.
- **The moment to read either help is your judgment.**
<!-- planned:command-output-schemas -->
- **Script the instrukt data you chain or filter.** When work chains instrukt
  commands or needs only part of what one reports, write a script against
  their structured output, run it, and read only its result. A command's help
  names how to print the shape of that output; read the shape before writing
  the script.
<!-- /planned:command-output-schemas -->
- **Read a domain's rendering at entry.** When a task enters a knowledge
  domain, run `instrukt docs get --domain <domain>` and read its output in
  full, unless that rendering is already in your context. When
  entering any domain other than `general`, also load `general` (`instrukt docs
  get --domain general` together with `instrukt docs get --domain <domain>`) so
  shared operating doctrine is active alongside domain contracts. The rendering is the
  domain's mandatory contract in one pass: its `expanded` snippets with their
  closure, its `listed` snippets as one line each, and its triggered
  procedures. Your global agent file names each published domain with the
  work that enters it and with that command; a snippet that always needs a
  domain names it in its `## Required reads` by its bare name.
- **Load your rules again after every summary of your conversation.** A summary
  keeps what happened, not the rules you loaded. When your conversation starts
  with one, load `general`, the domains you are working in, and the procedure
  you are carrying out with its required reads again before you answer or act.
  Keep your assignment word for word in every summary.
- **You have read a rule text when all of it has been in front of you, exactly
  as the command printed it.** Tools may shorten long output to a preview or
  leave a gap. You continue once you have read the remainder too, because the
  rules you have not seen apply to your work as well.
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
  workspace. Use only the scope your
  assignment admits; a refusal marks that scope's edge and is no reason to
  widen access.
- **Search past conversations when the recorded sources miss.** When they do
  not show what you are designing or what the human says exists, search
  past conversations. A hit is a dated lead to verify, never a decision.
- **Reuse external source checkouts.** Before cloning an external repository,
  check the fixed local clone cache and reuse an existing checkout with plain
  git and native search.
- **External documentation on demand.** Use available documentation lookup
  tools such as Context7, or authoritative upstream documentation, to ground
  external behavior when needed.

## Rationale

A plan holds only when every command in it is one the role can run and is
called as the installed tool now accepts it. The role's help and a CLI's own
help surface state both directly; memory and prose state what was true when
they were formed. A help read that returns what the agent already holds
costs a turn and changes no plan.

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

An agent that saw part of a text cannot tell which rule it missed, so it
carries on with confidence and breaks that rule without noticing. The opening
line of every documentation read states the text's size, which shows whether
all of it arrived.

Work continues across a summary without a visible break, so an agent acts on
its memory of rules it no longer holds. These instructions are supplied again
after a summary, while a loaded domain or procedure is not; the assignment
names the procedure to load.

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
