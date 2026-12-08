---
source_sha256: 6f2d3b52b8102f45c7fe32489020681b4b067f72bf06666587dcad3c63579987
model: claude-fable-5-2
---
- MUST run `instrukt --help`, read own commands first; return unoffered actions to dispatcher in output -- it can change assignment.
- MUST before operating any CLI named by domain, project or task read its supported built-in help (`--help`, `-h`, subcommand help | `man`) for current commands, arguments and flags -- installed tool is authority.
- MUST read `instrukt docs get --domain <domain>` fully on entering unless loaded this session; entering any domain other than `general` also loads `general` (`instrukt docs get --domain general` together with `instrukt docs get --domain <domain>`); writing/changing code or tests enters `sdlc` plus `sdlc/policy/<language>/core` and `sdlc/policy/<language>/testing` for each touched language where it has them; architectural or structural decisions read `sdlc/principle/design-fundamentals` with `instrukt docs get <id>` before deciding; a task that adds or changes a pipeline reads `sdlc/policy/ci-pipeline-conventions` first -- mandatory.
- domain rendering = mandatory contract: `expanded`+closure, `listed` one line each, triggered procedures; global agent file names each published domain with `instrukt docs get --domain <domain>`; always-needed domain named bare in `## Required reads`.
- MUST discover via filtered `instrukt docs` (`--domain`, `--areas`, other filters) when context could alter decisions: index -> `instrukt docs get <id>` for selected ids -> ids under `# Required reads (not loaded)`; dependencies not inline by default, `--closure` on any snippet takes them in same pass -- unfiltered floods.
- listing line = leads to command on line or heading: triggered procedure `instrukt docs get <id> --closure` (procedure with its transitive required reads in one pass); a scheduled job's startup instruction does the same for the procedure its declaration names; listed snippet plain `instrukt docs get <id>` (explicit follow-up flow).
- MUST apply compressed sections as written in instruction files or domain reads with notation legend; open case, exact wording or reason -> `instrukt docs get <id>` first -- source rules; direct and closure reads = authoritative prose.
- MUST find existing work with `instrukt workspace list` in the relevant project or global scope before opening a workspace, when continuing research, a brainstorm, design or handoff (`general/procedure/living-workspace`); use only the scope the assignment admits; return a refusal to the dispatcher, never widen access.
- MUST search past conversations (`general/concept/conversation-search-layers`) when recorded sources miss what you design | human says exists; hit = dated lead to verify, never decision -- talk precedes record.
- MUST follow `general/procedure/git-repo-ingestion` before cloning an external repository: check its fixed local cache location, reuse the checkout with plain git and native search.
- MUST ground external behavior when needed via available documentation lookup tools such as Context7 or authoritative upstream documentation -- on demand.
- scope = all agents, projects, tasks.
- unloaded domain work = process miss for reviewers; load contracts before continuing.
