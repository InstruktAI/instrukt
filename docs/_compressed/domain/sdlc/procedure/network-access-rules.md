---
source_sha256: 2781a5a77b6f24b6492d5bbb1ae72c6f6ff70765ff691ad95050a5142e52faab
model: claude-opus-5-6
---
- scope = shipping repository runs binaries opening outbound connections; identity half = `sdlc/procedure/macos-stable-code-signing`. MUST detect installed prompting per-connection outbound filter before authoring: macOS Little Snitch | Linux OpenSnitch; neither -> end, nothing to declare/apply. macOS built-in firewall = incoming only, never holds outgoing back.
- connection neither completes nor fails while another program on same computer reaches same server = filter waiting for an answer; remedy = rule in the file that computer subscribes to; filter stays on.
### 1. Author at convention path
- MUST extend committed rules in shipping repository alongside connecting code: macOS `docs/specs/rules/networking/little-snitch/`, Linux `docs/specs/rules/networking/open-snitch/`. NEVER ephemeral or re-derived per run.
### 2. Declare binaries and destinations
- MUST name shipped binaries and every tool code needs to run (install flow installs | expects preinstalled), each with required destinations. NEVER match any process -- removes filter. Read vendor's own format docs for syntax.
### 3. Honor addressing constraint
- absolute paths = both filters match without expansion. Little Snitch full path (no tilde, environment variable, relative path or pattern) | `identifier.DEV_TEAM_ID/IDENTIFIER`; self-signed local authority lacks team ID, requires path.
- OpenSnitch = `process.path` operator `simple` | `regexp`; pattern spans accounts. Little Snitch home-directory path = single-account machine-local rule; MUST install at account-neutral path for committed macOS fleet rule.
- `*` in path | symlink to binary = no match; MUST name resolved path of the running binary.
- connection belongs to the program that started the connecting one (agent's command -> agent's application; service's command -> service); rule for application without `via` covers everything it starts -> MUST declare applications starting the binary too.
### 4. Accept on host
- MUST subscribe once per machine via Little Snitch GUI, + -> Remote Rule Group, HTTPS address -- no additive CLI, `rulegroup` only toggles existing groups, `restore-model` replaces whole model.
- HTTPS address = only way in: `file://` refused, rule file on the computer itself is no rule group; registered `.lsrules` file type only looks like an import. NEVER hand a person a file to open; MUST give the address to subscribe to, after a fetch from that computer returned the file.
- MUST apply OpenSnitch by file drop into daemon rules directory via project's Linux install flow.
### 5. Publish for subscription
- MUST schedule repository job to build served file from reviewed committed rules, deploy to repo's own GitHub Pages over HTTPS with publicly trusted certificate, commit nothing. Host subscribes to `https://<owner>.github.io/<repository>/<file>`; before publication committed rules inert. Repository turns private | archived -> MUST check address still answers -- Pages site can end with it.
- rule naming a path in a person's home directory = NEVER in repository or published file; put in that computer's own rule file, served by operator's own HTTPS server at an unchanging address; person subscribes once with "Disable new allow rules" off, then agents change only the file and the computer fetches it on its schedule.
- versioned package path = filter sees executing version folder (Homebrew Cellar under `/opt/homebrew` and `/usr/local`). MUST commit formula + binary path within formula folder, never version. Job emits one rule per version and prefix: fetch current version from package manager API, retain every previously published version, add any version named by hand.
- MUST name stable team-signed Little Snitch identity `identifier.TEAM_ID/IDENTIFIER` instead of path where kept across upgrades (e.g. Developer ID).
- MUST subscribe once to published file as remote rule group, turn off "Disable new allow rules" -- newly published versions must arrive enabled.
- trust boundary = subscriber applies served rules without content signature verification hook; integrity depends on TLS channel integrity/server authentication, repository's Pages as only origin, reviewed and committed source before publication.
### 6. Reflect delivery
- MUST update committed rules in same delivery as new outbound binary | new destination for existing binary; committed rules are source of truth, never hand-enter host fixes.
- MUST on rebuild prompt verify unchanged binary path and stable signed identity per `sdlc/procedure/macos-stable-code-signing` -- unsigned/ad-hoc identities change. Declared rule ignored -> restart filter daemon then retry. Missing version -> run publishing job, name formula/version to add if older than current; plain run adds only current.
