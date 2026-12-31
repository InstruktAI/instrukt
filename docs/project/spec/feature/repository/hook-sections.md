---
description: instrukt's git hook sections — one marked section per hook file beside whatever else is there, never `exec`ing a command; pre-commit stages the repository's generated content into the commit, post-hooks start publication detached, pushes and pulls advancing main are handed to blueprint, `core.hooksPath` is honoured, and status reports a section a hook manager dropped.
---
# Hook Sections — Spec

## What it is

Git hooks are shared: a project, its hook manager and other tools all put
behaviour there. instrukt owns one marked section per hook file it uses and
touches nothing else. Its `pre-commit` section puts what instrukt generates
from a repository's content into the commit being made, so committed files
change only in a commit. Its post-hook sections keep publication current
after every change to main — commit, merge or rebase — by starting a sync
and returning at once. When `modules.todos` is enabled (which enables
blueprint automatically), its hook sections hand pushes to main and pulls
advancing main to blueprint
(`project/instrukt/spec/feature/blueprint/graph-generation`). instrukt adds no
lint or test hooks; projects keep their own tooling.

## Canonical fields

### Hooks used

| Hook | When instrukt installs it | What the hook run does |
| --- | --- | --- |
| `pre-commit` | always | converts an older project layer to the current schema, inserts or corrects the editor modelines of the files being committed, renders the repository's root `AGENTS.md` from the content being committed and removes renderings instrukt left below the root, staging all of them into the commit being made (`project/instrukt/spec/feature/configuration/owned-files`, `project/instrukt/spec/feature/publication/editor-schemas`, `project/instrukt/spec/feature/publication/agent-entrypoints`) |
| `post-commit` | always | starts `instrukt sync` detached; after a partial commit, returns an index entry the pre-commit conversion left in its unconverted form to the committed version, leaving every other staging choice as it is; invokes the company context's proposal recording in the session and the repository the commit was made in and waits for it, deciding nothing about it, and what the commit waits for is the recording's (`project/instrukt/spec/domain/company`, Knowledge proposal); the recording never fails the commit |
| `post-merge` | always | starts `instrukt sync` detached; when a pull or runner fast-forward advances main to its fetched upstream head and `modules.todos` is enabled (blueprint implicitly active), hands the revision to blueprint |
| `post-rewrite` | always | starts `instrukt sync` detached; when a pull through rebase advances main and `modules.todos` is enabled (blueprint implicitly active), hands the revision to blueprint |
| `post-checkout` | always | in the primary checkout, starts `instrukt sync` detached; in a linked worktree, does nothing |
| `pre-push` | `modules.todos` is enabled (blueprint implicitly active) | hands a push to main to the blueprint, which starts generation detached (`project/instrukt/spec/domain/blueprint`) |

- Graph-generation policy belongs to
  `project/instrukt/spec/feature/blueprint/graph-generation`; each
  handoff starts generation detached. Local commits and unrelated merges
  are not graph-generation triggers.
- The `pre-commit` section never refuses a commit. A rendering with a
  finding leaves that file as it is in the commit, and the finding is the
  section's run outcome, which `instrukt hooks status` reports; the
  repository's CI check reports it too
  (`project/instrukt/spec/feature/publication/agent-entrypoints`).
- A checkout receives its root `AGENTS.md` from git, committed at its
  revision; no section renders it after a checkout.
- A started sync runs under the publication lock and converges: it writes
  only what is missing or different
  (`project/instrukt/spec/feature/publication/project-publication`), so
  repeated publication triggers rewrite nothing that is current, and a
  primary checkout whose project was never published publishes it.
- Publication and graph generation stay detached. No hook ever fails the git
  operation: a missing `instrukt` binary, a refused sync or a failed start
  leaves git's result unchanged.

### The section

- Delimited by `# >>> instrukt >>>` and `# <<< instrukt <<<`, holding the one
  call `instrukt hooks run <hook>`.
- Never `exec`s a command (never replaces the shell) and never ends the hook,
  so every section after it runs; a redirection-only `exec` is allowed.
<!-- planned:hook-early-exit-shadowing -->
- Preserves the preceding command's exit status `$?` across the section
  without ending the hook under `set -e` or `set -u`, so an ending or guard
  that reads `$?` (`exit $?`, bare `exit`, conditional branches on `$?`, or an
  implicit final exit) keeps the exact result of the developer's own commands.
  (This applies to top-level sections; a hand-edited section misplaced as the
  sole command of a trailing `else` or `||` block propagates the preceding
  branch condition's non-zero status until moved out of the block, and
  `instrukt hooks status` reports it as misplaced.)
<!-- /planned:hook-early-exit-shadowing -->
<!-- planned-change:hook-early-exit-shadowing -->
- **Pre-push stdin.** Git passes pre-push its ref list on stdin, which every
  section of the hook may need. The pre-push section copies stdin to a
  temporary file, runs `instrukt hooks run pre-push` with that file on its
  stdin, then restores the hook's stdin from the file (`exec 0<"$tmp"`) and
  removes the file. The open descriptor keeps the list readable, so every
  section after it reads the full ref list and nothing stays behind in the
  temporary directory.
<!-- change:hook-early-exit-shadowing -->
- **Pre-push stdin.** Git passes pre-push its ref list on stdin, which every
  section of the hook may need. When stdin is already a terminal (for example
  after `exec < /dev/tty`), the pre-push section skips copying stdin and runs
  `instrukt hooks run pre-push` with `/dev/null` on its stdin so it neither
  hangs waiting for terminal input nor consumes terminal input meant for later
  lines. Otherwise, the pre-push section creates a temporary file and probes
  that it is readable (`[ -r ... ]`, catching restrictive masks such as
  `umask 0400`) and writable using POSIX clobber (`>|`, catching full
  temporary filesystems, `ulimit -f 0`, and `set -C` / `noclobber`) before
  reading stdin. If creating or probing the temporary file fails, the section
  skips reading stdin so later sections still receive git's full ref list.
  Once the probe succeeds, it copies stdin into the temporary file, runs
  `instrukt hooks run pre-push` with that file on its stdin, restores the
  hook's stdin from the file (`exec 0<"$tmp"`) only when the copy succeeded,
  and removes the file. The open descriptor keeps the list readable, so every
  section after it reads the full ref list and nothing stays behind in the
  temporary directory. (If writing fails partway through copying a large ref
  list that exceeds remaining free space after the probe succeeded, the
  section skips restoring stdin from the truncated file, though bytes already
  read from git's pipe cannot be returned to it.)
<!-- /planned-change:hook-early-exit-shadowing -->

### `instrukt hooks install`

- Writes the section into each hook file of the table above, in the hooks
  directory: the directory `core.hooksPath` names when it is set — the
  setting itself is never changed — otherwise the repository's own.
- **No file:** creates it, executable, with an interpreter line and the
  section.
<!-- planned-change:hook-early-exit-shadowing -->
- **A file without the section:** appends the section, leaving every existing
  line as it was. When the file contains a line that runs `exec`, the section
  is inserted before the first such line instead, and install reports that it
  did so.
- **A file with the section:** replaces the section's content when it
  differs; otherwise changes nothing. Reinstalling is idempotent.
<!-- change:hook-early-exit-shadowing -->
- **A file without the section:** appends the section, leaving every existing
  line as it was. When a shell hook file contains a top-level statement that
  runs `exec` (excluding redirection-only `exec`, functions and subshells) or
  unconditionally ends the hook along every path (top-level `exit`, `exec`
  command, or an exhaustive compound statement such as `if`/`elif`/`else` or
  `case` with a catch-all arm where every branch terminates), the section is
  inserted before that enclosing top-level complete command — never inside a
  conditional branch, loop, `case` arm, function, subshell, heredoc or
  multi-line string, keeping indivisible same-line commands intact — and
  install reports that it did so. When a shell hook file references pipeline
  statuses (`PIPESTATUS` or `pipestatus`) in its own parsed shell commands
  (excluding comments; external files loaded via `.` or `source` are not read),
  the section is inserted before the hook's first top-level command
  instead, so no hook command, function, or `EXIT` trap can have its pipeline
  statuses overwritten. A shell hook file whose syntax cannot be parsed is left
  untouched and reported with the hook-run line to add.
- **A file with the section:** replaces the section's content when it differs,
  and when an earlier top-level statement unconditionally ends or replaces the
  shell along every path — or the existing section sits inside a nested block
  or follows earlier commands in a hook that references `PIPESTATUS` /
  `pipestatus` — relocates the section to its safe top-level position and
  reports that it did so (or, when the misplaced section is the only command
  inside a nested shell block so moving it would leave an invalid empty block,
  leaves the file untouched and explains why without calling the file
  unparseable or repeating the hook-run line); otherwise changes nothing.
  Reinstalling is idempotent.
<!-- /planned-change:hook-early-exit-shadowing -->
- Never overwrites a file and never touches a line outside its section, except
  a damaged instrukt marker line, kept as a comment as the repository context's
  hook-section invariants state (`project/instrukt/spec/domain/repository`).
- Reports per hook whether the section was written, updated or already
  current; for a repaired file, the lines it changed and kept, and each run line
  of instrukt's left outside the section, named as a duplicate.

### `instrukt hooks remove`

- Removes the section from each hook file that holds one; every other line,
  and the file itself, remain.

### `instrukt hooks status`

<!-- planned-change:hook-early-exit-shadowing -->
- Per hook of the table above: the hooks directory in use (and that
  `core.hooksPath` chose it), and whether the section is current, outdated or
  absent.
<!-- change:hook-early-exit-shadowing -->
- Per hook of the table above: the hooks directory in use (and that
  `core.hooksPath` chose it), and whether the section is current, outdated,
  shadowed (preceded by a top-level statement that unconditionally ends or
  replaces the shell along every path — `exit`, `exec` command, or an
  exhaustive compound statement — naming that line and that
  `instrukt hooks install` moves it before that line), misplaced (either inside
  a nested shell block — naming that `instrukt hooks install` moves it to top
  level, or when it is the only command inside a nested shell block that the
  surrounding block must be edited before running `instrukt hooks install` —
  or following earlier commands in a hook that reads `PIPESTATUS` /
  `pipestatus` — naming that `instrukt hooks install` moves it before them),
  unparseable (shell syntax in the hook file could not be parsed), or absent.
<!-- /planned-change:hook-early-exit-shadowing -->
- Reports each section's last run outcome, including a refused sync. The
  outcome belongs to the repository and all its worktrees, and is read
  without reading the repository's configuration, so a finding about a root
  `instrukt.yaml` that cannot be read is shown
  (`project/instrukt/spec/feature/configuration/owned-files`).
- Names each damaged marker kept as a comment in a hook file, for as long as it
  is there.
- For an absent section, prints the one line to add to the tool that manages
  that hook file — the hook-run call — so a hook manager that regenerates the
  file keeps instrukt's behaviour.

## Use cases

### UC-HK1: A developer adds instrukt's hooks without losing their own

```gherkin
Given a developer's repository with its own post-commit hook
When the developer installs instrukt's hooks
And then commits
Then the developer's own hook runs as before
And the commit starts publication of the project
```

### UC-HK2: A developer's pull keeps their agents' docs current without waiting

```gherkin
Given a developer's repository with instrukt's hooks installed
When the developer pulls new commits to main, by merge or by rebase
Then the pull completes without waiting for publication
And publication of the new main is started
```

### UC-HK3: A developer whose hook manager dropped instrukt's section restores it

```gherkin
Given a developer's repository whose hook files are generated by a hook manager
And the hook manager regenerated a hook file without instrukt's section
When the developer asks for the status of instrukt's hooks
Then they see which hook lost instrukt's section
And they see the line to add to their hook manager to restore it
```

### UC-HK4: A developer removes instrukt's hooks while keeping their own

```gherkin
Given a developer's repository with instrukt's hooks installed beside their own hook content
When the developer removes instrukt's hooks
Then instrukt's sections are absent
And the developer's own hook content and hook files remain unchanged
```

### UC-HK5: A developer keeps their checkout hooks working through the rendering handoff (retired)

### UC-HK6: A developer's commit carries the agent instructions its content yields

```gherkin
Given a developer's repository with instrukt's hooks installed beside their own pre-commit hook
When the developer commits a change to the project's documentation selection
Then the commit carries the re-rendered agent instruction file
And the developer's own pre-commit hook still runs
But when the rendering reports a finding
Then the commit is made without the changed instruction file and the finding is reported
```

### UC-HK7: A developer whose hook file has damaged instrukt markers gets one working section

```gherkin
Given a developer's hook file has an instrukt marker without its pair, a second instrukt section and their own lines, some identical to instrukt's
When they install instrukt's hooks
Then the file has one working instrukt section
And every line they wrote is kept, the damaged marker kept as a comment
And they are told which lines were changed and which were kept, with a run line of instrukt's left among theirs named as a duplicate
And their hook status names the kept damaged marker until they remove it
And their other hook files are installed as usual
```

<!-- planned:hook-early-exit-shadowing -->
### UC-HK8: A developer whose hook script exits early still runs instrukt's section and sees shadowed sections in status

```gherkin
Given a developer's repository with an existing shell hook containing a conditional failure guard and an unconditional early exit
When the developer installs instrukt's hooks and triggers the hook
Then the conditional failure guard runs before instrukt's section
And instrukt's section runs before the unconditional early exit
And removing instrukt's hooks restores the developer's hook file byte for byte
But when an existing instrukt section appears after an unconditional early exit or exec command
Then hook status reports the section as shadowed rather than current
And reinstalling moves the section before that line so hook status reports it current
```
<!-- /planned:hook-early-exit-shadowing -->

## Known caveats

- An existing non-executable hook is left non-executable and install reports it.
- The pre-push section is installed only while `modules.todos` is on (which enables blueprint automatically); `hooks install` removes it when `modules.todos` is `false`.
- When `core.hooksPath` points to a version-controlled directory inside the
  working tree, hook files that `instrukt hooks install` creates or updates are
  authored repository content: review and commit them through the repository's
  normal workflow so mechanical canonical checkout synchronization stays clean.
  If a local untracked or excluded hook file later collides with a newly
  committed file on canonical `main`, preserve any unique local lines before
  removing the duplicate so fast-forward synchronization can advance.

## See Also

- [project/instrukt/spec/domain/repository](../../domain/repository.md) — the repository context.
- [project/instrukt/spec/feature/publication/project-publication](../publication/project-publication.md) — what a started sync does.
