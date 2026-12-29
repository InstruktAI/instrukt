---
activation_trigger: 'Use when delivering a program that runs on its own and uses the network, when a firewall prompts for or holds back a connection, or before asking a person to change anything in a firewall'
description: "Let agents and the programs a project installs reach the network where a firewall asks about each connection — one rule file per computer for the agents, one rule in the repository of a program that runs on its own. Optional and host-dependent; a no-op where no such firewall runs."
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

## Steps

### 1. Tell whose connection it is

A connection belongs to the program that started the one making it. What an
agent runs in any project — git, a package manager, a test, a build — counts as
the application the agent runs in. A rule for that application without `via`
covers all of it.

A project therefore declares nothing for what agents run. It declares a program
that runs on its own: a service, or anything the system starts.

### 2. Have the agents' applications in the computer's rule file

Each computer has one rule file. It allows the applications that agents run in
to connect to any server. An application signed with a team identifier is named
by its code identity, `identifier.TEAM_ID/IDENTIFIER`, which stays the same
across updates; one application can hold several programs with an identity of
their own, such as a background server.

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
  home directories, so its source is private.
- **OpenSnitch takes a file** in the daemon's rules directory. On Linux hosts the
  project's install flow puts it there.
- **The firewall built into macOS** takes a program from the command line, with
  `socketfilterfw`.

### 5. Confirm it on the computer

Fetch the address from the computer and compare the answer with the file. Then
have the program that was held back connect again, started the way it is started
in use: a service and an agent are different programs to the firewall.

## Outputs

- One rule file per computer that lets its agents connect.
- A committed rule in the repository of each program that runs on its own.
- The connection, made.

## Recovery

- **A connection neither completes nor fails, while another program on the same
  computer reaches the same server:** a firewall is waiting for an answer. Find
  out which program started it, and add that one.
- **A person is asked again after a rebuild:** the path or the signed identity
  changed. Restore it per `sdlc/procedure/macos-stable-code-signing`; an ad-hoc
  or unsigned program presents a new identity on every build.
- **A new rule has no effect:** the computer has not fetched the file yet, or the
  rule arrived disabled. OpenSnitch needs its daemon restarted.

## Discipline

The committed file is the source and the firewall follows it. An agent that
meets a prompt changes the file: a rule entered by hand lives on one computer
and is lost to every other. What a person installs for themselves, they answer
for themselves. Where no such firewall runs, this procedure does nothing.

## See Also

- [sdlc/procedure/macos-stable-code-signing](macos-stable-code-signing.md) — the identity half: a rule survives a rebuild only when the program's identity does.
- https://help.obdev.at/littlesnitch6/adv-lsrules-file-format — Little Snitch `.lsrules` format reference.
- https://help.obdev.at/littlesnitch6/adv-code-identity — Little Snitch code identity: team identifier and signing identifier.
- https://github.com/evilsocket/opensnitch/wiki/Rules — OpenSnitch rule format reference.
