# Contributing to instrukt

An outside pull request — opened from a fork or by an author outside the
project's trusted authors — is treated as a **proposal** that a project owner
may adopt or decline, with no promise of review or merge.

Nothing outside-authored runs locally, accesses project secrets, or enters a
tool-capable agent session before explicit owner adoption.

## Outside-contribution bar

Every outside pull request is checked in two stages before an owner decides:

### 1. Mechanical checks (`instrukt/contributor-bar`)

On repositories opted in to contributor intake, automated model-free checks run
first on each pushed head and report status under `instrukt/contributor-bar`
(enforced as a required check where repository branch protection requires it).
A pull request that fails any check fails `instrukt/contributor-bar` with a
comment naming every unmet item and reaches no model:

- **Completed pull-request template:** Every required heading from
  [`.github/pull_request_template.md`](.github/pull_request_template.md) must
  be present and filled with real prose. A bare linked issue (such as
  `Fixes #123`) does not substitute for a filled description.
- **Size limit:** At most **500 changed lines** (additions + deletions) and at
  most **20 changed files** counted over the whole diff (and at most 256 KiB
  UTF-8 total proposal payload).
- **No workflow or agent entry-point edits:** The diff must not modify
  `.github/workflows/**` or generated agent entry points (`AGENTS.md`,
  `AGENTS.override.md`, `CLAUDE.md`, `GEMINI.md`,
  `.github/copilot-instructions.md`).
- **No hidden or direction-changing Unicode:** The title, description, file
  paths, and diff must contain no invisible format/tag characters or
  bidirectional override characters.

Accounts without write access cannot wake agents via pull-request comments; to
address a failed check, update the description or push a new commit.

### 2. Judged requirements (owner review)

Passing heads are screened as untrusted text and summarized without tools as
advisory context for a project owner (neither step is a safety guarantee; the
owner decides by reading the original pull request). Make sure your description:

- **States a real problem** the change solves and how you found it.
- **Describes the change and verification adequately** for an owner to decide —
  state what you ran and what you observed (`"tests pass"` alone is not
  evidence).
- **Explicitly calls out any documentation snippet changes** under `docs/`,
  because snippets instruct agents.

## What happens on adopt or decline

- **Adopt:** The owner adopts an exact head commit into an ordinary tracked
  todo carrying those commits (preserving your commit authorship). Your outside
  pull request stays open with a link to where work continues; later pushes to
  your fork reach nothing. Once the adopted todo delivers to `main`, your pull
  request is closed with a link to the delivered change. Outside pull requests
  are never merged directly.
- **Decline:** The pull request is closed with the owner's decision.
