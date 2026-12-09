---
source_sha256: c00a5385cc38f17ce7b8a5a4aac1581f885c2c4d976408962066f9198c63d7d1
model: claude-fable-5-2
---
- MUST run `instrukt --help`, read own commands first; return unoffered actions to dispatcher in output -- it can change assignment.
- MUST before operating any CLI named by domain, project or task read its supported built-in help (`--help`, `-h`, subcommand help | `man`) for current commands, arguments and flags -- installed tool is authority.
- MUST read `instrukt docs get --domain <domain>` fully on entering unless that rendering is already in your context; entering any domain other than `general` also loads `general` (`instrukt docs get --domain general` together with `instrukt docs get --domain <domain>`) -- mandatory.
- domain rendering = mandatory contract: `expanded`+closure, `listed` one line each, triggered procedures; global agent file names each published domain with the work that enters it and `instrukt docs get --domain <domain>`; always-needed domain named bare in `## Required reads`.
- MUST discover via filtered `instrukt docs` (`--domain`, `--areas`, other filters) when context could alter decisions: index -> `instrukt docs get <id>` for selected ids -> ids under `# Required reads (not loaded)`; dependencies not inline by default, `--closure` on any snippet takes them in same pass -- unfiltered floods.
- listing line = leads to command on line or heading: triggered procedure `instrukt docs get <id> --closure` (procedure with its transitive required reads in one pass); a scheduled job's startup instruction does the same for the procedure its declaration names; listed snippet plain `instrukt docs get <id>` (explicit follow-up flow).
- MUST apply compressed sections as written in instruction files or domain reads with notation legend; open case, exact wording or reason -> `instrukt docs get <id>` first -- source rules; direct and closure reads = authoritative prose.
- MUST find existing work with `instrukt workspace list` in the relevant project or global scope before opening a workspace, when continuing research, a brainstorm, design or handoff; use only the scope the assignment admits; return a refusal to the dispatcher, never widen access.
- MUST search past conversations when recorded sources miss what you design | human says exists; hit = dated lead to verify, never decision -- talk precedes record.
- MUST before cloning an external repository check the fixed local clone cache, reuse an existing checkout with plain git and native search.
- MUST ground external behavior when needed via available documentation lookup tools such as Context7 or authoritative upstream documentation -- on demand.
- scope = all agents, projects, tasks.
- unloaded domain work = process miss for reviewers; load contracts before continuing.
