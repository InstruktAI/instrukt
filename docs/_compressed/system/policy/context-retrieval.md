---
source_sha256: 195e81cbee3037335e90cdcc358709f56c94c64f832a1bdf8e3739f0ff261611
model: claude-fable-5-2
---
- `instrukt --help` = commands own role has; list differs per role.
- PREFER read it when work will use instrukt commands not yet seen in this session -- plan holds only on commands the role can run.
- CLI built-in help (`--help`, `-h`, subcommand help | `man`) = authority on its current interface; commands, arguments and flags change between versions, memory may describe an older one.
- PREFER read it for a command or flag not yet seen to work in this session -- call must be one the installed tool now accepts.
- moment to read either help = agent's judgment -- a read returning what is already held costs a turn, changes no plan.
- MUST read `instrukt docs get --domain <domain>` fully on entering unless that rendering is already in your context; entering any domain other than `general` also loads `general` (`instrukt docs get --domain general` together with `instrukt docs get --domain <domain>`) -- mandatory.
- domain rendering = mandatory contract: `expanded`+closure, `listed` one line each, triggered procedures; global agent file names each published domain with the work that enters it and `instrukt docs get --domain <domain>`; always-needed domain named bare in `## Required reads`.
- MUST discover via filtered `instrukt docs` (`--domain`, `--areas`, other filters) when context could alter decisions: index -> `instrukt docs get <id>` for selected ids -> ids under `# Required reads (not loaded)`; dependencies not inline by default, `--closure` on any snippet takes them in same pass -- unfiltered floods.
- listing line = leads to command on line or heading: triggered procedure `instrukt docs get <id> --closure` (procedure with its transitive required reads in one pass); a scheduled job's startup instruction does the same for the procedure its declaration names; listed snippet plain `instrukt docs get <id>` (explicit follow-up flow).
- MUST apply compressed sections as written in instruction files or domain reads with notation legend; open case, exact wording or reason -> `instrukt docs get <id>` first -- source rules; direct and closure reads = authoritative prose.
- MUST find existing work with `instrukt workspace list` in the relevant project or global scope before opening a workspace, when continuing research, a brainstorm, design or handoff; use only the scope the assignment admits; a refusal marks that scope's edge, never widen access.
- MUST search past conversations when recorded sources miss what you design | human says exists; hit = dated lead to verify, never decision -- talk precedes record.
- MUST before cloning an external repository check the fixed local clone cache, reuse an existing checkout with plain git and native search.
- MUST ground external behavior when needed via available documentation lookup tools such as Context7 or authoritative upstream documentation -- on demand.
- scope = all agents, projects, tasks.
- unloaded domain work = process miss for reviewers; load contracts before continuing.
