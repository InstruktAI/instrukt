---
source_sha256: 475f03650f6b9b1f9b2bbb518da41509a4b9d2170febb502801cec3850910fb9
model: claude-opus-5-6
---
- goal = agents and programs a project installs reach the network without a firewall asking a person; firewall stays on; identity half = `sdlc/procedure/macos-stable-code-signing`.
- MUST check computer for firewall first: Little Snitch (macOS) | OpenSnitch (Linux) ask about outgoing; macOS built-in = incoming only, never holds outgoing back; none -> no-op, nothing to declare/apply.
### 1. Whose connection
- connection belongs to the program that started the one making it: what an agent runs in any project (git, package manager, test, build) = application the agent runs in; rule for it without `via` covers all of it.
- project declares nothing for what agents run; declares a program that runs on its own (service | anything the system starts).
### 2. Computer's rule file
- one rule file per computer allows applications agents run in to connect to any server; team-signed application named by code identity `identifier.TEAM_ID/IDENTIFIER` (same across updates); one application can hold several programs with own identity, e.g. background server.
- rule names programs; rule matching any process removes the firewall.
### 3. Program that runs on its own
- MUST commit its rule, outgoing and incoming, in the repository that ships it with the change bringing the connection: `docs/specs/rules/networking/little-snitch/`, `docs/specs/rules/networking/open-snitch/`; write `{home}` for a person's home directory -- repository holds no path of one computer; on a computer running it the rule goes into that computer's file with path filled in.
- Little Snitch = full resolved path | code identity; `~`, environment variable, `*`, symlink do not match; install at path that stays the same across versions. OpenSnitch = `process.path` operator `simple` | `regexp`, one rule covers varying path. Syntax -> vendor's format documentation.
### 4. Deliver
- Little Snitch takes a file of rules only from an HTTPS address via + -> Remote Rule Group with "Disable new allow rules" off; person does this once per computer; address stays the same, agents change only the file, computer fetches on its schedule. `file://` refused, rule file on the computer itself is no rule group, registered `.lsrules` type only looks like an import -> NEVER hand a person a file to open; its command line replaces whole set of rules or none.
- operator's own HTTPS server serves the file; its source is private -- names home directories.
- OpenSnitch = file in daemon's rules directory via project's Linux install flow; macOS built-in = `socketfilterfw` command.
### 5. Confirm
- MUST fetch address from the computer and compare with the file, then have the held-back program connect again started as in use -- service and agent are different programs to the firewall.
### Recovery
- connection neither completes nor fails while another program on same computer reaches same server = firewall waiting for an answer -> find which program started it, add that one.
- asked again after rebuild -> path | signed identity changed, restore per `sdlc/procedure/macos-stable-code-signing` -- ad-hoc/unsigned identity changes every build. New rule no effect -> file not fetched yet | arrived disabled; OpenSnitch -> restart daemon.
- committed file = source, firewall follows; agent meeting a prompt changes the file, NEVER hand-entered rule -- lives on one computer. What a person installs for themselves they answer themselves.
