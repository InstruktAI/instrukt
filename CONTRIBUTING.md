# Contributing to instrukt

Outside pull requests are welcome on repositories that opt in to outside
contribution intake.

An outside pull request is a **proposal** that a project owner may adopt or
decline. Opening a pull request carries no promise of review or merge.

## Before you open a pull request

Keep proposals focused, self-contained, and grounded in observed behavior.
Fill out every section of the pull-request template directly in the pull
request description:

- **Problem**: Explain how you discovered the problem and what is wrong. A
  linked issue cannot substitute for a missing description section.
- **Change**: Describe what your pull request changes and why. Explicitly call
  out any edits to documentation snippets (`docs/`), because snippets instruct
  agents directly.
- **Verification**: List the exact commands, tests, or checks you ran.
- **Observed evidence**: Report what you actually observed (command results,
  test counts, reproduced failure before the fix and passing behavior after).
  Writing "tests pass" alone is not evidence.

For local workspace setup, hooks, and test commands (`make hooks`,
`make commit-checks`, `make check`), see [Development in `README.md`](README.md#development).

## How outside pull requests are evaluated

On repositories with outside contribution intake enabled in `instrukt.yaml`,
ready outside pull requests move through three stages before reaching a
project owner. Draft pull requests wait until you mark them ready. Every new
head pushed before adoption is evaluated afresh — nothing an earlier head
earned carries over.

### 1. Mechanical checks (`instrukt/contribution-bar`)

The project's GitHub App publishes the required check run
`instrukt/contribution-bar` on your head commit automatically, without waiting
for a maintainer to approve a workflow run (including on a first-time
contributor's first pull request). The check is always evaluated against the
project's committed declaration in `instrukt.yaml`, not against edits inside
your pull request.

Mechanical requirements are decided strictly by code without invoking a model.
If any requirement fails, `instrukt/contribution-bar` fails and lists each
unmet requirement, and no model reads your pull request:

- **Required template headings**: Every heading listed in
  `github.contribution_bar.required_headings` must appear as a Markdown
  heading in the pull request description with real content beyond whitespace
  and HTML comments. A linked issue cannot replace a missing section.
- **Size limit**: Total changed bytes must stay within the project's declared
  `github.contribution_bar.max_changed_bytes` in `instrukt.yaml` (there is no
  built-in default; inspect the project's committed `instrukt.yaml` for its
  reviewed limit). Changed bytes are measured directly between the unique
  merge base and your proposed head:
  - Sum of removed and added UTF-8 line bytes, including their original line
    terminators (`\n` or `\r\n`).
  - For binary or nontext replacements, both whole objects are counted;
    additions and deletions count only the side present.
  - Files are compared by path without rename detection, so moving a file
    counts as a removal plus an addition.
  - Mode-only changes add zero bytes.
  - Gitlinks (submodules) count the raw length of the object ID on each
    changed side without traversing the submodule.
  - `.gitattributes` filters and shortened display diffs do not change the
    measurement.
- **Protected paths**: Files and directory prefixes listed in
  `github.contribution_bar.protected_paths` (such as CI workflows or agent
  instruction files) may not be modified. Both sides of a move are checked.
- **Hidden characters**: No invisible or direction-changing Unicode characters
  in introduced text, file paths, or supplied prose. Ordinary formatting
  whitespace is permitted.

### 2. Screening and tool-less assessment

Only heads that pass `instrukt/contribution-bar` proceed to untrusted-text
screening. Heads screened safe are then read by a single tool-less model call
that evaluates the project's judged requirements
(`github.contribution_bar.judged_requirements` in `instrukt.yaml`), including
whether the stated problem, change, verification, and observed evidence are
adequate for an owner to decide, and calls out any changes to documentation
snippets.

The assessment is advice to the project owners, not a decision. Nothing
outside-authored reaches a tool-capable agent or the project's secrets before
an owner adopts it.

### 3. Owner decision

Project owners receive the outcome on the pull request and decide whether to
adopt or decline the current head:

- **Adopt**: The project creates an internal todo carrying your commits with
  your authorship preserved. A comment on your pull request links to where the
  work continues, and your pull request stays open until delivery. Later
  pushes to your fork are not read by instrukt or any agent. When the adopted
  work reaches the canonical branch, your commits retain you as author and
  your pull request is closed with a link to the delivered commit.
- **Decline**: The owner's decision is posted on your pull request, the pull
  request is closed, and no todo is created.
