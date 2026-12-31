---
activation_trigger: 'Use when delivering a program that runs on its own and uses the network, when a firewall prompts for or holds back a connection, or before asking a person to change anything in a firewall'
description: "Let agents and the programs a project installs reach the network where a firewall asks about each connection — which programs a rule can hold for, one rule in the repository of a program that runs on its own, and what to do about tools no rule holds for. Optional and host-dependent; a no-op where no such firewall runs."
visibility: local
---

# Network Access Rules — Procedure

## Goal

Agents and the programs a project installs reach the network without a firewall
asking a person, and the firewall stays on.

This is the network half of operating a locally built application autonomously;
the identity half is `sdlc/procedure/macos-stable-code-signing`.

## Preconditions

- The computer has been checked for a firewall that this concerns:
  - **Little Snitch** on macOS and **OpenSnitch** on Linux ask about outgoing
    connections.
  - **The firewall built into macOS** concerns incoming connections only and
    never holds an outgoing one back.
  - **None of these** — nothing to declare and nothing to apply. That is a
    no-op, not a skipped step.
- Whether Little Snitch asks there is known. In silent mode that allows, it
  records every connection and lets through what no rule matches, so no program
  needs a rule to connect. An allow rule can still make it ask there: when the
  rule matches a program by its path, by its parent application or as any
  process with a valid signature, and the program's signature does not satisfy
  the rule, Little Snitch 6.6 raises an alert and holds the program back.

## Steps

### 1. Tell which program the firewall judges

The alert's details name the connecting program, how it is signed and, where the
firewall recognised one, the parent application. Go by that, not by the command
that was typed: git connects through `git-remote-http`, and a framework Python
through a program inside `Python.app`.

A rule for an application is documented to cover the tools it starts. In Little
Snitch 6.6 it did not cover tools that Homebrew signs ad hoc, or a freshly built
program, whether agents ran in a desktop application or in a background service.
Expect such a tool to be judged by itself.

A project declares nothing for what agents run. It declares a program that runs
on its own: a service, or anything the system starts.

### 2. Tell whether a rule can hold

What a rule for a program can rest on is its signature:

- **Signed by its maker, or by Apple.** Its code identity,
  `identifier.TEAM_ID/IDENTIFIER`, stays the same across updates, and one rule
  keeps working. An application can hold several programs with an identity of
  their own, such as a background server.
- **Signed with one lasting certificate that Apple did not issue**, such as the
  computer's own signing authority. The rule names the resolved path, and Little
  Snitch is documented to accept each build that carries the same key and
  identifier (`sdlc/procedure/macos-stable-code-signing`).
- **Signed ad hoc, or not at all**, as programs from Homebrew are. Little Snitch
  ties a rule for it to the fingerprint of the one build it saw, also when the
  rule names a path with the version left open. After an update the rule no
  longer applies. No form of a subscribed rule was found that allows such a
  program across updates.

Where agents work with such tools all day, a firewall that asks interrupts them
after every update, and a list of those tools needs renewal without end. Put the
choice to the computer's owner: answer after updates, or have Little Snitch
allow and record (silent mode) and have the record read. Silent mode is quiet
for those tools once the allow rules that match them are switched off, including
the rules for the applications that start them. Do not build a list for
it. Programs of the first two kinds can go into the computer's one rule file,
allowed to connect to any server.

A rule names programs. One that matches any process removes the firewall.

### 3. Declare a program that runs on its own in its repository

The repository that ships the program commits its rule, for outgoing and for
incoming connections, with the change that brings the connection:

```
docs/specs/rules/networking/little-snitch/
docs/specs/rules/networking/open-snitch/
```

Write `{home}` for a person's home directory; a repository holds no path of one
computer. On a computer that runs the program, the rule goes into that
computer's file with the path filled in.

- **Little Snitch** matches the full resolved path of the program, or its code
  identity. A `~`, an environment variable, a `*` and a symlink do not match.
  Install the program at a path that stays the same across versions.
- **OpenSnitch** matches `process.path` through an operator of type `simple` or
  `regexp`, so one committed rule covers a path that varies by account.

For the syntax, read the vendor's own format documentation (See Also).

### 4. Deliver the rules to the computer

- **Little Snitch takes a file of rules only from an HTTPS address**, through its
  window: **+ → Remote Rule Group**, with "Disable new allow rules" turned off. A
  person does this once per computer. The address stays the same, so agents
  change only the file after that and the computer fetches it on its own
  schedule. A `file://` address is refused, and a rule file on the computer
  itself is not a rule group. The application registers the `.lsrules` file
  type, which makes opening such a file look like a way to import it; do not
  hand a person a file to open. Its command line replaces the whole set of rules
  or none.
- **The operator's own HTTPS server serves the file.** A computer's file names
  home directories, so its source is private. Little Snitch asks with `HEAD`
  whether the file changed: a server that refuses it leaves every computer on
  the version it first fetched.
- **OpenSnitch takes a file** in the daemon's rules directory. On Linux hosts the
  project's install flow puts it there.
- **The firewall built into macOS** takes a program from the command line, with
  `socketfilterfw`.

### 5. Confirm it on the computer

Fetch the address from the computer and compare the answer with the file. Then
have the program that was held back connect again, started the way it is started
in use: a service and an agent are different programs to the firewall.

## Outputs

- Where the firewall asks: one rule file per computer, for the applications a rule
  can hold for.
- A committed rule in the repository of each program that runs on its own.
- The connection, made.

## Recovery

- **A connection neither completes nor fails, while another program on the same
  computer reaches the same server:** a firewall is waiting for an answer. Read
  in its alert which program it judges, and continue at step 2.
- **Little Snitch is in silent mode, and still asks about a program or holds it
  back:** an allow rule matches the program, and the program's signature or the
  fingerprint stored for it does not satisfy that rule.
  `littlesnitch export-model` shows the rules and the fingerprints. Once the
  allow rules that match the program are switched off, silent mode lets it
  through; a rule that is switched off can be switched on again. Removing only
  the rule for the program itself leaves the one for its application, which then
  asks. An alert answered for good adds such a rule again; one answered once
  does not. The rules are the owner's: change them only on their word, after a
  backup.
- **A person is asked again after a rebuild:** the path or the signed identity
  changed. Restore it per `sdlc/procedure/macos-stable-code-signing`; an ad-hoc
  or unsigned program presents a new identity on every build.
- **A new rule has no effect:** the computer has not fetched the file yet, or the
  rule arrived disabled. OpenSnitch needs its daemon restarted.

## Discipline

The committed file is the source and the firewall follows it. For a program
a rule can hold for, an agent that meets a prompt changes the file: a rule
entered by hand lives on one computer and is lost to every other. What a person installs for themselves, they answer
for themselves. Where no such firewall runs, this procedure does nothing.

## See Also

- [sdlc/procedure/macos-stable-code-signing](macos-stable-code-signing.md) — the identity half: a rule survives a rebuild only when the program's identity does.
- https://help.obdev.at/littlesnitch6/adv-lsrules-file-format — Little Snitch `.lsrules` format reference.
- https://help.obdev.at/littlesnitch6/adv-code-identity — Little Snitch code identity: team identifier and signing identifier.
- https://help.obdev.at/littlesnitch6/concepts-opmodes — Little Snitch operation modes: asking, and silently allowing while recording.
- https://github.com/evilsocket/opensnitch/wiki/Rules — OpenSnitch rule format reference.
