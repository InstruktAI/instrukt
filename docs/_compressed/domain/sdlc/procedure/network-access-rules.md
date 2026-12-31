---
source_sha256: 1cdbab08da58404ea8871f2ae963978d46c7b4afb34888f9e4ad0e73e9545c8e
model: claude-opus-5-6
---
- goal = agents and programs a project installs reach the network without a firewall asking a person; firewall stays on; identity half = `sdlc/procedure/macos-stable-code-signing`.
- MUST check computer for firewall first: Little Snitch (macOS) | OpenSnitch (Linux) ask about outgoing; macOS built-in = incoming only, never holds outgoing back; none -> no-op, nothing to declare/apply.
- MUST know whether Little Snitch asks there: silent mode that allows = records every connection, lets through what no rule matches, no program needs a rule to connect; an allow rule can still make it ask there: rule matches program by path | parent application | any process with valid signature and program's signature does not satisfy it -> Little Snitch 6.6 raises alert and holds program back.
### 1. Which program the firewall judges
- alert's details name connecting program, its signing and, where recognised, parent application -> go by that, not the command typed: git connects through `git-remote-http`, framework Python through a program inside `Python.app`.
- rule for an application is documented to cover tools it starts; in Little Snitch 6.6 it did not cover tools Homebrew signs ad hoc | a freshly built program, agents in desktop application | background service alike -> expect such a tool judged by itself.
- project declares nothing for what agents run; declares a program that runs on its own (service | anything the system starts).
### 2. Whether a rule can hold
- rule rests on signature. Signed by maker | Apple -> code identity `identifier.TEAM_ID/IDENTIFIER` same across updates, one rule keeps working; one application can hold several programs with own identity, e.g. background server.
- signed with one lasting certificate Apple did not issue, e.g. computer's own signing authority -> rule names resolved path; Little Snitch documented to accept each build with same key and identifier (`sdlc/procedure/macos-stable-code-signing`).
- signed ad hoc | not at all (Homebrew programs) -> Little Snitch ties rule to fingerprint of the one build it saw, also when the path leaves version open; after an update rule no longer applies; no form of subscribed rule found that allows such a program across updates.
- agents work with such tools all day -> asking firewall interrupts after every update, list of tools needs endless renewal: MUST put choice to computer's owner: answer after updates | Little Snitch allows and records (silent mode) and the record is read; silent mode is quiet for those tools once allow rules matching them are switched off, incl. rules for applications that start them; NEVER build a list for it. Programs of the first two kinds MAY go into computer's one rule file, allowed to connect to any server.
- rule names programs; rule matching any process removes the firewall.
### 3. Program that runs on its own
- MUST commit its rule, outgoing and incoming, in the repository that ships it with the change bringing the connection: `docs/specs/rules/networking/little-snitch/`, `docs/specs/rules/networking/open-snitch/`; write `{home}` for a person's home directory -- repository holds no path of one computer; on a computer running it the rule goes into that computer's file with path filled in.
- Little Snitch = full resolved path | code identity; `~`, environment variable, `*`, symlink do not match; install at path that stays the same across versions. OpenSnitch = `process.path` operator `simple` | `regexp`, one rule covers varying path. Syntax -> vendor's format documentation.
### 4. Deliver
- Little Snitch takes a file of rules only from an HTTPS address via + -> Remote Rule Group with "Disable new allow rules" off; person does this once per computer; address stays the same, agents change only the file, computer fetches on its schedule. `file://` refused, rule file on the computer itself is no rule group, registered `.lsrules` type only looks like an import -> NEVER hand a person a file to open; its command line replaces whole set of rules or none.
- operator's own HTTPS server serves the file; its source is private -- names home directories. Little Snitch asks with `HEAD` whether file changed; server refusing it leaves every computer on the version first fetched.
- OpenSnitch = file in daemon's rules directory via project's Linux install flow; macOS built-in = `socketfilterfw` command.
### 5. Confirm
- MUST fetch address from the computer and compare with the file, then have the held-back program connect again started as in use -- service and agent are different programs to the firewall.
### Recovery
- connection neither completes nor fails while another program on same computer reaches same server = firewall waiting for an answer -> read in its alert which program it judges, continue at step 2.
- Little Snitch in silent mode still asks about a program | holds it back = an allow rule matches it and its signature | stored fingerprint does not satisfy that rule; `littlesnitch export-model` shows rules and fingerprints; matching allow rules switched off -> silent mode lets it through, and they can be switched on again; removing only the program's own rule leaves its application's, which then asks; alert answered for good adds such a rule again, answered once does not. Rules are the owner's: change only on their word, after a backup.
- asked again after rebuild -> path | signed identity changed, restore per `sdlc/procedure/macos-stable-code-signing` -- ad-hoc/unsigned identity changes every build. New rule no effect -> file not fetched yet | arrived disabled; OpenSnitch -> restart daemon.
- committed file = source, firewall follows; for a program a rule can hold for, agent meeting a prompt changes the file, NEVER hand-entered rule -- lives on one computer. What a person installs for themselves they answer themselves.
