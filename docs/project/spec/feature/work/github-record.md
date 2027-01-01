---
description: The local work record reflected one way to required GitHub issues, boards, native artifacts and live pull requests for people working with agents, with approvals and holds read back from people on GitHub; todos need the project's code on GitHub.
visibility: internal
---
# GitHub Record — Spec

## What it is

A developer's work record lives on their computer, and GitHub is where people
and agents meet that work. Each todo shows on GitHub as an issue, a card on the
project board, its readable artifacts and, while it is built and reviewed, a
pull request. People discuss the work there, approve or request changes, and
hold it. Work accepted locally remains available when GitHub is unreachable.
A collaborator reads the durable artifacts and decisions without needing the
conversation that produced them.

## Canonical fields

### The local record and its reflection

The work record is the work tables of this computer's state database
(`project/instrukt/spec/feature/work/state-database`). It is the one authority
for the todos it holds: reads and writes of a todo use it, and a write commits
there. A todo enters it when it is created here.

Reflection carries the record one way, to GitHub. A committed write is
reflected when GitHub is reachable; failure to reflect does not undo it. The
record distinguishes reflection still pending from reflection GitHub
confirmed; local success does not claim remote completion. Nothing read from
GitHub replaces the record or any part of it. What instrukt takes from GitHub
are the comments people address to the todo's orchestrator (Comments addressed
to instrukt), the `on-hold` hold label, and project-owner removal of the
`needs-sign-off` sign-off label (GitHub hold label and output labels); a
decision the orchestrator records from an addressed comment, a hold, and an
owner's `needs-sign-off` removal are each applied to the record as their own
change.

GitHub is required, rather than a selectable surface: it is where the people
working on a todo find it, discuss it and decide on it.

### Reading GitHub

A computer reads GitHub only for the todos in its record. No listing ever
fetches, and no command has a `--refresh` flag.

Each computer reads, with per-surface conditional requests, the reflected
issue — and, where a reflected pull request exists, the reflected pull request
— of a todo or structural holder in its record that is neither delivered nor
withdrawn when a GitHub change names that issue or pull request, and every
such todo's at the sweep
(`project/instrukt/spec/feature/runner/event-activation`), so that `on-hold`
and `needs-sign-off` label changes and comments addressing the todo's
orchestrator reach the todo whether or not it is claimed. Between those
moments a round reads nothing of them.

Cost under `sdlc/policy/outside-call-cost`:

- **Idle:** no GitHub call between sweeps.
- **Per change naming an item:** one conditional read per page of each of
  its surfaces: the issue, its label events and comments, and, where a
  reflected pull request exists, its conversation comments, native reviews
  and inline comments. Each read is charged only where the surface changed.
  Where native reviews were read, add one GraphQL query of their update
  moments per 100 reviews. GraphQL offers no conditional read, so every such
  query is charged.
- **At a sweep:** the same reads for every live item in this computer's
  record.
- **At the first sweep under a renewed credential:** each of those reads is
  charged once. GitHub's `ETag` covers the credential as well as the answer,
  and an installation token lives an hour, so a validator kept under the
  previous token is answered in full though nothing changed. Such an answer is
  recognised by its digest as the one already settled, and nothing is read
  behind it: no label events and no update moments.
- **Growth:** both grow linearly with the number of live items and their
  pages.
- **Fallback:** a declared sweep of every *s* minutes costs those reads
  60/*s* times an hour.

Conditional observation targets each observable GitHub surface directly so edits
to existing comments or review bodies are never hidden behind a parent
`/issues/{number}` or `/pulls/{number}` `304 Not Modified`:

- **Issue metadata & label events** (`GET /repos/{owner}/{repo}/issues/{issue_number}`
  with `If-None-Match` against `reflections.etag`): `304 Not Modified` skips
  only `/issues/{issue_number}/events` and output-label drift checks; it never
  gates comment or pull-request reads.
- **The pull request itself** (`GET /repos/{owner}/{repo}/pulls/{pr_number}`
  with `If-None-Match` from runner's `request_validators`): its state and its
  two commits are kept beside the validator and used on `304 Not Modified`; it
  never gates the reads of its comments and reviews.
- **Issue comments** (`GET /repos/{owner}/{repo}/issues/{issue_number}/comments?per_page=100[&since=<last_comment_at>]`
  with `If-None-Match` from runner's `request_validators` on steady-state
  single-page reads): edits to any existing issue comment advance its
  `updated_at` and change the comment-list `ETag`, so a comment edited to add
  `@<author_slug>` is always observed on the next read.
- **Linked pull-request conversation comments**
  (`GET /repos/{owner}/{repo}/issues/{pr_number}/comments?per_page=100[&since=<last_comment_at>]`
  with `If-None-Match` from runner's `request_validators` on steady-state
  single-page reads): catches both new conversation comments and edits to
  existing conversation comments.
- **Linked pull-request native reviews**
  (`GET /repos/{owner}/{repo}/pulls/{pr_number}/reviews?per_page=100` with
  `If-None-Match` from runner's `request_validators` on single-page reads;
  multi-page reads omit page-1 `ETag` caching so edits on later pages are never
  missed): on `200 OK`, resolves each fetched review's GraphQL
  `PullRequestReview.updatedAt` in a batched `nodes(ids: [...])` query before
  sorting so every review's effective timestamp `max(submitted_at, updatedAt)`
  catches body edits even though GitHub keeps REST `submitted_at` fixed.
- **Linked pull-request inline review comments**
  (`GET /repos/{owner}/{repo}/pulls/{pr_number}/comments?per_page=100[&since=<last_comment_at>]`
  with `If-None-Match` from runner's `request_validators` on steady-state
  single-page reads): catches both new inline review comments and edits to
  existing inline review comments.

When any comment or review surface reports changes, reading sorts fetched items
ascending by `(effective_at, CommentKey)` (chronological instant tie-broken by
numeric GitHub ID), skips items at or below the surface's monotonic cursor in
`github_surface_cursors` (`scope_key = 'mention:<todo_id>:surface:<surface_kind>'`,
resetting when `target_number` changes), fetches complete paginated GraphQL
`userContentEdits` edit histories for every addressed candidate comment, and
caches repository collaborator permissions and admin role per pass via
`GET /repos/{owner}/{repo}/collaborators/{login}/permission` (failing closed on
any null, deleted, or unresolvable editor). An already-enqueued waking mention
edited later (such as a typo edit) is short-circuited lock-free against
runner's `runtime_inputs` (`kind = 'github_mention'`, `state != 'failed' OR accepted_at IS NOT NULL OR entered_run IS NOT NULL`)
before context assembly, screening, or session resolution/wake, advancing only
the surface cursor past the new `updated_at` without touching any thread cursor
or claiming the todo. Per-surface `ETag` validators in runner's
`request_validators` (via `RequestValidators`, cleared whenever `last_comment_at`
advances on a `since`-capable surface so the next steady-state query
establishes a matching `ETag`, or whenever a read is multi-page, incomplete, or
held back) and surface cursors in `github_surface_cursors` never advance past
an incomplete page-limit read or an unscreened, waiting, unposted, or
unhanded-over mention; `reflections.etag` and `events_page`/`events_last` never
advance past an unapplied hold-label action. A lost position costs one complete
read and hands no waking mention over twice and applies no control twice. A list
read follows pages up to its page limit; reaching it with a full last page is
stated as an incomplete read, never passed off as the whole list.

HTML comment stripping, mention matching, context assembly, screening, and
direct GitHub SDK writes follow deterministic syntax, storage, and lock-ordering
rules:

- **Conforming CommonMark/GFM HTML-comment stripping (`<!-- ... -->`)**: code
  strips HTML comments using a conforming CommonMark/GFM parser (`pulldown-cmark`
  with GFM extensions and byte-offset iteration): literal `<!-- ... -->` inside
  fenced code blocks, 4-space indented code blocks, single- or multi-backtick
  inline code spans, and backslash-escaped text (`\<!--`) is preserved verbatim;
  inline and block HTML comments (including abrupt-closing `<!-->` / `<!--->`
  and unclosed `<!--` through EOF) are excised cleanly by comment byte span
  within HTML events (preserving any trailing visible text after `-->` on a
  CommonMark Type-2 closing line and preserving non-comment raw HTML such as
  `<details>`) before mention matching, safety screening, envelope assembly, or
  retaining decision words.
- **Conforming CommonMark/GFM mention matching**: parses the HTML-stripped body
  with the same conforming CommonMark/GFM parser and matches `@<author_slug>`
  (case-insensitive, with the author App's slug read from configuration via
  `roles.todo-owner.github_app` -> `github.apps.<profile>.slug`, never
  hardcoded) only inside visible non-escaped text spans outside fenced and
  4-space indented code blocks, inline code spans, raw HTML, link URLs, and
  blockquotes (including nested and lazy blockquote continuations), at
  non-username boundaries (`[^A-Za-z0-9_-]`).
- **Bounded context assembly**: for each admitted waking mention, selects prior
  comments from that thread (`thread:issue:<number>`, `thread:pr:<number>`, or
  `thread:pr-thread:<number>:<top_level_comment_id>`) strictly after the
  thread's previous handed-over mention cursor in `github_surface_cursors`,
  fetching the full thread listing on demand only when an admitted mention
  arrives, or up to the most recent `GITHUB_CONTEXT_MAX_COMMENTS` (20) comments
  on a first mention, capped to `GITHUB_CONTEXT_MAX_BYTES` (32 KiB, shrinking
  oldest-first when needed to keep the delivered runtime input within 64 KiB)
  with omission explicitly noted. Outside context comments whose text is empty
  or whitespace-only after HTML comment stripping carry no visible words, are
  omitted without calling `instrukt-screening::is_safe`, and produce no
  escalation.
- **Lock-free screening & direct GitHub SDK writes**: all GitHub REST/GraphQL
  calls (`octocrab`) and per-comment safety screening calls
  (`instrukt_screening::is_safe` with no pause between attempts via
  `OrderedBudget::SinglePass` through the host-supplied outside gate)
  run outside `state/writer.lock`; `reflection.lock` is also released before
  invoking `instrukt_screening::is_safe`. All outside comments in a candidate's
  context window are screened before any escalation notice is posted: `Waiting`
  holds the mention, escalation, and surface cursor for retry on the next tick
  without delivering unscreened text or dropping the mention; non-transient
  `CallDefect` logs visibly and holds the mention without failing open.
  Project-App fixed mention replies, once-per-person-per-issue/PR
  collaborators-only refusals (`UC-GR17`), and once-per-flagged-comment
  safety-screening escalation notices (`UC-GR18`) post directly through
  `octocrab` outside `state/writer.lock` without any pre-effect intent store,
  local outbox, SQLite receipt/dedupe table, or embedded HTML reconciliation
  markers (tolerating rare crash-window duplicates per
  `sdlc/policy/state-storage`). Before posting a collaborators-only refusal or
  safety-screening escalation notice on an issue or pull request, reflection
  checks an in-memory per-pass set and the issue/PR's existing comments
  (`/issues/{target_number}/comments`, reusing an already-fetched full list or
  performing one pass-cached read strictly on the rare non-collaborator or
  flagged-comment path) for an existing matching reply authored by the verified
  project App (`GitHub::bot()` / `Bot::matches`), holding back cleanly on a
  transient read error; thus ordinary non-crash runner handover deferrals never
  repeat public escalation notices across ticks. Non-waking completions advance
  only `mention:<todo_id>:surface:*` cursors in `github_surface_cursors` and
  `request_validators` (via `RequestValidators::*_in_tx`) in a short local
  transaction under `state/writer.lock`; per-thread
  `mention:<todo_id>:thread:*` cursors in `github_surface_cursors` are never
  written by non-waking fixed replies, collaborators-only refusals, escalation
  notices, or deduplicated typo edits and advance exclusively inside the
  handover-confirmation transaction (`confirm_handovers`) after a waking
  mention is retained in `runtime_inputs`, alongside its contiguous surface
  cursor and `request_validators` update. When a todo reaches `delivered`,
  completes withdrawal, or is purged, its `surface:mention:<todo_id>:%` entries
  in `request_validators` (via `RequestValidators::delete_prefix_in_tx`) and
  its `mention:<todo_id>:%` rows in `github_surface_cursors` are pruned in the
  same `state/instrukt.db` transaction.

Work-record reflection remains tick-only under `reflection.lock`: ordinary
`todo` commands never flush reflection and never acquire `reflection.lock`. The
two explicit GitHub-mention orchestrator commands — `instrukt todo reply`
(posting as the author App via `Operation::Author`) and `instrukt todo stamp
--github-comment` (performing a targeted read-only verification of the cited
comment and its writers via `Operation::Record`) — run their bounded GitHub
requests outside both `reflection.lock` and `state/writer.lock`.

### Issues and visible work

Every todo, including a task, an iceboxed todo and a structural holder, is
reflected as an issue in its project's GitHub repository. The issue shows the
current intent, kind where applicable, the record's status (active, iceboxed,
held, delivered or withdrawn; never a workflow phase), hold or icebox state,
group relationships and prerequisites, and beside each open human approval gate
waiting on a person a short prefix of the current evidence digest (for a PRD,
only once a current independent approving `prd_review` verdict stands and human
approval is still outstanding, matching `Needs you`, without instructing
approvers to type retired `/instrukt approve` commands). Delivery closes it as
completed and names the delivery evidence; removal closes it as withdrawn;
restoration reopens it.

The local group completion in
`project/instrukt/spec/feature/work/dependencies-and-holds` reaches the
holder's issue and board card through ordinary delivery reflection.
The issue closes as completed and the card shows `delivered`. Each child
keeps its own issue and delivery evidence. Neither a pull request merge
nor the state of GitHub sub-issues determines local completion.

**Kind and relationships.** A developer can filter issues by the
organization's Issue Type matching the todo kind (`Feature`, `Change`,
`Bug` or `Task`). When GitHub applies the type, reflection removes stale
`kind:*` labels. Only when the repository cannot apply that type does
reflection use the corresponding kind label. Output-label repair makes
the same choice and preserves unrelated labels.

The child's issue is a sub-issue of its direct group holder. Moving the
child replaces that link and leaving the group removes it. Each direct
prerequisite blocks the dependent's issue, including when the prerequisite
is itself a holder. Replacing or clearing prerequisites removes just the
links the record drops. Reflection leaves unrelated dependencies alone.

Each link waits for both issues in the project's repository. An issue
number alone cannot identify a target across repository moves. A target
that still awaits issue creation can acquire its link without another
edit to the source. When a target is missing from this repository or
GitHub refuses a link, reflection records the reason against that link
and continues with the other links and the rest of the issue. Only an
unavailable or refused relationship appears in the description, under
**Group** or **Prerequisites**. A list includes only those prerequisites
and an empty line of this kind disappears. An outage or rate limit
leaves the operation outstanding.

The next ordinary reflection pass considers existing live todos and
structural holders even when their record revisions already match.
Delivery and withdrawal still reach the issue through their ordinary
writes. Missing historical issues of delivered work need no recreation.
Settled fallback choices survive restart. An unchanged refusal costs
no repeat attempt, and a changed target binding reopens its own link.

Under `sdlc/policy/outside-call-cost`, a settled pass adds no calls,
including at a sweep. A change costs at most one type assignment per
affected issue — plus one type clear when a fallback to the kind label
must remove a contradicting remote Issue Type — and one mutation per
link added, replaced or removed. An unavailable replacement can also
require removing the old parent. Allow one identity read per distinct
unresolved endpoint, one parent read and one read per page of blockers
per affected child to settle uncertain results, and the ordinary issue
read and update for changed presentation. Cost grows with affected
issues, changed links and pages.

The issue description gives a reader one Markdown link to the conversation
of the last todo orchestrator to hold the claim. Releasing the claim leaves
that conversation identifiable through the retained driver binding
(`project/instrukt/spec/feature/work/dependencies-and-holds`). A new
orchestrator replaces it. A reservation without a session and a worker's
assignment never supply a conversation.

For each issue write, reflection takes the orchestrator's session from the
current record and renders the link supplied by
`project/instrukt/spec/feature/runtime/adapter`. With no such session or
no link, the same write proceeds without a link. Reflection stores no link
or conversation history and never announces the link in a comment or in the
conversation.

The issue's conversation belongs to the people working on the todo. It holds
their comments, the orchestrator's answers to comments that addressed it, and
code's fixed replies and safety-screening escalation notices (Comments
addressed to instrukt). Reflection adds no comment that carries the record, at
any revision. Comments posted before this contract held stay as they are.

The GitHub project board and its views are the developer's cockpit. With todos
enabled, instrukt sets them up and repairs them automatically, without an opt-in.
The developer may name the board in the project layer (`board: <owner>/<number>`)
through `instrukt config`. Otherwise instrukt sets up or finds the project's board
and records its reference in the machine's work record; a named board's
reference is recorded there too once its setup has succeeded. Reflection never
writes the committed project layer
(`project/instrukt/spec/feature/configuration/owned-files`). An absent
reference calls for setup, never silently disables the cockpit. Repeated setup,
on any computer, reconciles existing resources instead of creating duplicate
boards or views.

A board instrukt creates for a public repository is made public when it is
created; the board of any other repository stays private. Whether the
repository is public is read from GitHub before the board is created; while
GitHub's answer does not establish it, no board is created and setup stays
pending. instrukt sets a board's visibility only at its creation: it never
changes the visibility of a board it found or that the developer named, and
later setup never changes it again, so a maintainer who makes the board private
keeps it private. When GitHub declines to make the new board public, for
example because the organization lets only its owners change project
visibility, the board stays private, setup and reflection continue, and the
operator is told that a project admin or organization owner can make it public
in the project's settings. Any other failure of that request is a setup failure
like any other: setup stays pending, and the retry finds the board and leaves
its visibility as it is.

instrukt adds every reflected issue and maintains its owned single-select
`Record status` field and required options (active, iceboxed, held, delivered,
withdrawn). Its owned cockpit views are:

- `Board`: board layout, no filter, columns grouped by `Record status` (one
  column per option).
- `Needs you`: table layout, filter `needs-you:Yes`.

In each `Board` column, cards marked `Needs you` come first (`Yes` before
empty). Within each group, GitHub's built-in `Updated` field puts the newest
cards first. The `Needs you` view uses `Updated` alone, newest first.

Whenever instrukt creates a view, including a replacement on an existing
board, it applies the sorts available in the project's REST field list in
that order. A missing sort field leaves the other sorts in place. Reflection
preserves the sort settings of views it reuses.

Setup can run unattended. Once this computer has recorded the project's
board, `instrukt todo list` includes a separate GitHub sorting reference
below the active work entries, even when the list is empty. This applies
to both the current project and one selected with `--project`. The
reference describes the two orders above for new views missing the
`Updated` sort. It reports no pending work or current view settings.

The reference identifies GitHub's `View` menu beside the search bar.
`Sort` holds the fields and directions for the
[board](https://docs.github.com/en/issues/planning-and-tracking-with-projects/customizing-views-in-your-project/customizing-the-board-layout#sorting-by-field-values)
or [table](https://docs.github.com/en/issues/planning-and-tracking-with-projects/customizing-views-in-your-project/customizing-the-table-layout#sorting-by-field-values).
[`Save changes`](https://docs.github.com/en/issues/planning-and-tracking-with-projects/customizing-views-in-your-project/managing-your-views#saving-changes-to-a-view)
in that menu saves the order for that view.

Sorting costs under `sdlc/policy/outside-call-cost` apply per project.
Idle passes, passes that reuse all views and local listings make no
sort-related GitHub calls. A setup pass that needs to create a view makes
one charged REST read per field page, shared by both views. The sort keys
travel in the existing creation request, one charged write per view
attempted. Costs grow with the sum of field pages and creation attempts
across the affected projects, independently of card count.

The owned single-select `Needs you` field has exactly one option: `Yes`, red,
with description `Waiting on a person; instrukt will not move it.` An item has
this option when its todo waits on a person: its hold waits on a person
(`project/instrukt/spec/feature/work/dependencies-and-holds`), or a current
approval gate waits for a human (including an irreversibility sign-off wait
once preparation is ready for build or after post-build-start classification).
`Record status` and the marker are independent: a held todo shows as held
whoever its hold waits on, and carries the marker only for one of those two
waits. A PRD reaches that
moment only after its current independent review approves its current target
and report; drafting, revision and review work remain unmarked. Evidence or
review invalidation returns the work to agents and clears the marker unless
another person wait remains. Satisfying the gate, releasing the hold or
recording that the hold does not wait on a person clears
the marker when no other human wait remains. When the effective
`workflow.irreversible_sign_off` setting changes for a classified todo so its
`Needs you` state changes, reflection flushes both the board card and the
issue's body and labels together on the next tick. The marker
is output, never an inbound command or a workflow fact.

The board is a display of the records: instrukt does not read back or write
again what it wrote there. A todo's card is owed when its issue is not yet on
the current board, when the `Record status` or `Needs you` the record gives
differs from what instrukt last wrote to that card, while a failure of its
last board update is kept for retry, or when setup in the same pass creates or
re-creates an owned field or option, which owes every card.
When GitHub answers a card's update that the todo's issue does not exist, which
is also its answer to an App that may not see the issue, the card is owed again
at the next sweep or once the record changes the card. Any other failure is
retried at the next pass. The todo names the answer as the reason its
reflection is outstanding.
Reflection touches the board only in a pass that owes a card, or when no board
is recorded or the board named in the project layer differs from the recorded
one. Such a pass runs setup first and then writes the owed cards; a pass that
owes none makes no board request. A setup failure is kept only on the cards
that pass owed. A card moved, removed or archived by hand stays as it is until
the record next changes that card.

Under `sdlc/policy/outside-call-cost`, cards whose issue GitHub does not find
cost nothing between sweeps. At a sweep they cost up to three charged calls
each, and the setup's reads once per project.

Setup creates missing fields and views and repairs owned layout, filter,
column-field and option drift. Repeated setup reuses matching resources.
Repairing a wrong column field can replace the owned `Board` view and change
its address.
Unrelated user fields, views and GitHub's built-in project workflows remain
untouched. Moving a card establishes no workflow fact. Setup, view repair and
board reflection failures remain visible and retryable independently of issue and
local-record writes; missing GitHub permissions are a reported setup failure,
never an implicit opt-out.

Reflection publishes a repository todo's work branch while the todo is built
and reviewed: from the branch its build start records until the todo is
delivered or a withdrawal of it begins. Each runner tick's reflection pass
compares the branch's local head with the head its last publication left on
the remote the default branch tracks, and pushes the branch there when the
local head has moved. A publication only ever
fast-forwards the remote branch; it never forces it. A remote branch that
moved where the local one cannot fast-forward it is reported with the todo
as the reason its publication is outstanding, and is left as it is. An
unreachable remote leaves the publication pending for the next flush; it
delays the publication and never the work. Commits land on the branch as
before: the builder's and the lifecycle's own pushes are unchanged,
and a push of a head the remote already holds changes nothing.

Repository implementation has a linked pull request during its build and
review path, opened as soon as the todo's branch is on GitHub; while the
branch is not available on GitHub, creation remains pending. It also remains
pending while the branch on GitHub is at the commit of the `integrate` branch
and the todo holds no build review of that commit, as when a todo's build
starts on work that is still being integrated: that commit is the integrator's
candidate (`project/instrukt/spec/feature/workflow/integration-gate`), and the
checks of a second pull request on it would take the place of the candidate's
own. The todo states what its pull request waits for. This wait is decided
from the project's checkout and costs no GitHub call: none per tick, none per
change, however many todos wait. A pull
request GitHub refused to open is looked up again at the sweep or once what
opens it changed. The pull request
carries the commits under review and each recorded build-review verdict as a
native review of the exact reviewed commit, written by the reviewing role's
App (`project/instrukt/spec/feature/work/github-apps`). A verdict is
reflected once its commit and its report are on GitHub: the commit on the
published branch and the report as a saved version of the `review-findings`
artifact.

A review is written for a person. Its body states the verdict and what the
reviewer found, readable in place, and links the todo's `review-findings`
artifact on the issue. A report longer than a review body holds is carried up
to that length and marked as shortened; the complete report is read in the
linked artifact, whose saved versions include the reviewed one.

Delivery closes the pull request with the delivered commit. The integrator
owns merging and the integration gate; pull-request state alone never proves
delivery.

Delivery ends the publication of the branch. A delivered todo that never had a
pull request and whose branch is no longer on GitHub is settled once: it waits
for neither, and none is opened for it later. A verdict whose commit is not on
the closed pull request stays owed, because a person can still reopen the pull
request and bring the commit there. Its review is tried at each sweep, and the
todo states what it waits for. The record keeps every verdict and report.
Under `sdlc/policy/outside-call-cost`, such a todo costs nothing between
sweeps, and at a sweep one charged read while the commit is missing.

### Artifacts and stamps

Artifacts are the published work evidence. Each artifact version the record
holds is reflected as a saved version of a native issue artifact, readable on
the issue. Stamps stay in the record; what people decide on GitHub is visible
there as their own comments and labels, and a build-review verdict as its
review on the pull request. Conversational turns, approval questions and other
back-and-forth remain in the configured runtime. Reflection bookkeeping and
the runner's state stay in the state database. Neither the work record nor
any temporary work state is committed to the project's repository.
An evidence reference may identify the originating conversation without
copying it into GitHub.

An artifact's identity on GitHub is its recorded provider address, not its
display name. A saved version is not rewritten to replace history.
Implementation plans and task plans use the provider's plan capability; other
artifacts use its document capability. Saved versions on GitHub show the
record's versions and are never read back as evidence: a similarly named
artifact or an unrelated edit on GitHub changes nothing in the record.

An artifact's saved versions are read completely, across as many pages as
GitHub serves them in. Reflecting a new version costs the same whatever the
artifact's history: the upload is confirmed against the version GitHub saved
for it, without reading the content of earlier versions.

The `instrukt todo artifacts` command family provides `list <slug>`,
`read <slug> <name>`, `write <slug> <name> <content>` and
`diff <slug> <name> <old-digest> <new-digest>` through the local record.
Writing appends a version, except that a write matching the current version's
content, provenance and writer records nothing; diff compares retained evidence. Stamp evidence is
owned by `project/instrukt/spec/feature/work/stamps`.

### Writer and convergence

**Repository.** Reflection writes to the GitHub repository derived from the
URL of the remote the default branch tracks (the default branch is the
remote's `HEAD`, then `init.defaultBranch`, then `main`). The project-layer key
`github.repository: owner/repo` overrides it, for a remote that reaches that
GitHub repository through an address that does not read as one, such as an
SSH host alias.

**Code on GitHub.** Todos need the project's code on GitHub: the pull request
of each build, the delivered commit and the issue live in the same
repository. The code is on GitHub when the remote the default branch tracks
is a repository on `github.api_url`'s host, or when `github.repository` names
the repository that remote reaches. Turning todos on for a project whose code
is not on GitHub is refused with a plain reason, that todos need the
project's code on GitHub, naming the remote and `github.repository`; the
configuration is unchanged. When todos are on from the global layer, such a
project's todo commands refuse with the same reason and the runner picks up
nothing for it. `instrukt status` reports whether the repository's code is on
GitHub, so the instrukt skill says so before switching todos on.

**Credentials and actors.** The GitHub boundary issues installation tokens for
configured Apps under `project/instrukt/spec/feature/work/github-apps`. App keys
resolve from the one owner-only machine-local `~/.instrukt/secrets.env` on
interactive paths and ticks alike; tokens remain in memory. Issues, bugs, board
updates, code's fixed replies and code's safety-screening escalation notices
use the project bot; role-driven pull requests, reviews and an orchestrator's
answers on a todo's issue or pull request use their role's App. Process environment and `gh auth token` supply no alternate
credential source. With unavailable credentials, reflection remains visibly
pending and the local record continues. Identity/issuance failures retain
their secret-safe cause and never select a human fallback.

A per-computer reflection lock `~/.instrukt/state/reflection.lock` serializes
reflection; no separate writer process runs. The runner's reflection pass is
the single path that acquires that lock, reads inbound human controls from
GitHub and flushes pending reflection out, holding the lock across GitHub
requests. A command that writes the record commits locally, marks reflection
pending and returns without touching GitHub, opening a GitHub App client or
token, or acquiring the reflection lock; the next runner reflection pass
reflects it. The separate writer lock guards only local
state-database write transactions and is released before each network wait.
Reflection takes it briefly for each local commit of what it learned. Lock
order is always reflection → writer. Local readers take neither lock.
Confirmation records the revision actually reflected; a newer local revision
remains pending.

Reflection writes what the record holds. It does not check GitHub for a newer
version of the record before writing, and nothing on GitHub makes a todo
refuse commands. A mutation spanning several todos commits locally in one
transaction and is reflected per item, not atomically.

### Comments addressed to instrukt

This section states which input people write on a todo's or a structural
holder's reflected issue or pull request is handed over for the todo's
orchestrator, and what code answers when none is woken. Issues and pull
requests that do not belong to a todo or a structural holder in this computer's
record are outside todo-record reading (Reading GitHub); this spec decides
nothing about them. Input is a comment, a native pull-request review (its body
and its inline diff comments) or a reply in a review thread. Its writers are
its author and everyone who edited it. Addressed input's text is admitted when
every writer has write access to the repository and none is a bot account,
instrukt's own Apps included. Code checks the writer rule each time the text is used so the
todo's orchestrator receives and acts on admitted text only. A handle is the
slug of a configured App (`project/instrukt/spec/feature/work/github-apps`).

For `work`-owned record states (`held`, `iceboxed`, `structural holder`), work
decides the outcome directly from the todo's record. For an active, unheld
todo, whether it is in its orchestrator's hands or in a non-waking state comes
from the owning contexts over local state alone (no model, no outside lookup):
`project/instrukt/spec/domain/workflow` supplies prerequisite readiness, human
approval-gate wait, approved task execution outside orchestrator pickup, dispatch eligibility and finalized-awaiting-integration standing;
`project/instrukt/spec/domain/runner` supplies `runner.autostart` withholding
(`project/instrukt/spec/feature/runner/work-dispatch`) and live-orchestrator
status and session delivery
(`project/instrukt/spec/feature/runner/session-continuity`,
`project/instrukt/spec/feature/runner/procedure-event-delivery`).

| Written on | How the admitted input addresses an agent | Outcome |
| --- | --- | --- |
| An active, unheld todo's issue or pull request that `workflow` and `runner` report in its orchestrator's hands (live orchestrator, bound and waiting at a human approval gate, or eligible for automatic orchestrator pickup) | Mentions the author App's handle | Handed over once to `runner` for the todo's orchestrator |
| A held todo's issue or pull request (`work` record) | Mentions the author App's handle | No todo agent; the held reply |
| An iceboxed todo's issue or pull request (`work` record) | Mentions the author App's handle | No todo agent; the icebox reply |
| An active, unheld todo's issue or pull request that `workflow` reports blocked on unsatisfied prerequisites | Mentions the author App's handle | No todo agent; the waiting-on-prerequisites reply |
| An active, unheld todo's issue or pull request that `runner` reports withheld from pickup by `runner.autostart` | Mentions the author App's handle | No todo agent; the not-started-yet reply |
| An active, unheld task's issue that `workflow` reports in approved task execution | Mentions the author App's handle | No todo agent; the approved-task reply |
| An active, unheld todo's issue or pull request that `workflow` reports finalized and awaiting integration | Mentions the author App's handle | No todo agent; the finalized reply |
| A structural holder's issue (`work` record) | Mentions the author App's handle | No todo agent; the parent-group reply |
| A todo's or a structural holder's issue or pull request | Anything else: the reviewer or project App's handle, or no handle | No todo agent |

Input that reaches no agent changes no todo record. Input that addresses a pull
request's independent reviewer reaches no todo agent; which of it reaches the
reviewer, and what follows, is
`project/instrukt/spec/feature/work/review-conversation`'s. Code posts each fixed
reply as the project App from local `work`, `workflow` and `runner` state alone
(no outside lookup), and no model reads the input it answers. The held reply
says the todo is on hold, with its recorded reason, and that removing the
`on-hold` label resumes it. The icebox reply says the todo is
parked in the icebox, outside active work; the waiting-on-prerequisites reply
says the todo has not started yet and names the prerequisites it waits on; the
not-started-yet reply says the task (or todo) has not started yet; the
approved-task reply says execution is approved and a mention does not
start it; the finalized reply says the todo's
agent is no longer active because work is finalized and waiting to merge; the
parent-group reply says the issue is a parent group with no agent of its own
and points to its child issues. A person without write access whose input
mentions the author App's handle on a todo's or a structural holder's issue or
pull request, or addresses its reviewer on a todo's pull request under
`review-conversation`, receives instead one fixed reply that the agent answers
project collaborators only, once per issue or pull request, however often they
write there. A bot account receives no reply.

Input handed over for the todo's orchestrator is handed over once, with its
writers' GitHub identities: reading it again, also after a later edit, hands
over nothing new. Delivering it to the orchestrator's session is the runner's
(`project/instrukt/spec/domain/runner`). The orchestrator acts on the input's
current text. Lines beginning with `/instrukt` are ordinary comment text: no
line is applied as a command.

When admitted input is handed over for the todo's orchestrator, recent prior
comments from that issue, pull request or pull-request review thread — since
the previous mention handed over there, or a bounded recent window on a first
mention — accompany it as clearly separated context-only data that informs the
answer and instructs nothing. Each accompanying context comment carries its
speaker identity and timestamp, marks instrukt's own prior replies as its own,
and notes when earlier comments were omitted by the window bound; envelope
framing and session delivery belong to `project/instrukt/spec/domain/runner`.
Before passing GitHub comment text to any agent or screener — in both the
addressed input and accompanying thread context — code strips HTML comments
(`<!-- ... -->`) so hidden non-rendered Markdown comment text never reaches the
model. Prior context comments whose writers (author and every editor) are all
non-bot collaborators with write access to the repository or instrukt's own
configured Apps pass directly into the separated context-only data without
screening. Each other comment in the context window (any writer is a person
without write access, including a repository Moderate role, or an external bot
account) is screened individually by code through
`project/instrukt/spec/domain/screening`
(`project/instrukt/spec/feature/screening/untrusted-text-screening`) after HTML
comment stripping: a comment judged `safe` enters the context-only data with
its speaker identity and timestamp; a comment judged `unsafe` is withheld from
context without aborting the collaborator's mention, replaced in context by a
withheld marker carrying only its speaker identity and comment link (never raw
text or raw model-authored reason as instructions), and code posts one
deterministic, factual escalation notice as the project App on that issue or
pull request naming the exact comment link and author so maintainers can review
it (deduplicated to once per flagged comment). When screening returns
`waiting`, handover retains the mention for retry without delivering
unscreened text.
Unaddressed comments never wake any todo agent or change any todo record on
their own.

The project's owners are the people who hold GitHub's admin role on the
repository and the logins the project layer lists in `github.approvers`. Write
access alone makes no one an owner.

What an addressed comment says — an approval, a change request, a change of
intent, a question or steering — is read by the orchestrator, which acts on it
and answers on GitHub where the comment was written as the author App
(`general/principle/intelligence-boundaries`). Whether a comment is an approval
or a change request, and whether an approval concerns the gate's current
evidence, is the orchestrator's judgment, made before it records the decision.
Code admits a `Human action on GitHub` gate decision for a todo only when the
triggering turn is an owner-only addressed comment on that todo's reflected
issue or pull request and the cited source comment is an owner-only addressed
comment on that todo's reflected issue or pull request (every writer is a
non-bot owner with write access and it addressed the author App), with turn and
delivery provenance from `project/instrukt/spec/domain/runner`. Code therefore
refuses any unaddressed context comment or non-owner-written or
non-owner-edited comment as a gate-decision source and refuses gate-decision
recording on any non-owner-triggered turn (including by citing an earlier owner
comment), without blocking an owner's addressed approval merely because
non-owner collaborators or other speakers participated in prior thread context.
Accompanying context comments are supplied strictly as background data that
instructs nothing and never satisfies gate-decision admission. A decision failing that
check or approving evidence that has since changed is recorded as nothing; a
stale or non-owner decision is answered on GitHub. Admission of `Human statement in a session` and what a
recorded approval retains and binds belong to
`project/instrukt/spec/feature/work/approvals`. A recorded change request
retains its gate, the gate's evidence then, the source comment, its writer's
GitHub identity and the words it was given in. A recorded approval or change
request stands with the words it was given in when its comment is later edited
or deleted.

### GitHub hold label and output labels

`on-hold` is the sole bidirectional hold label; there is no separate inbound
`hold` label. Reflection applies `on-hold` on the todo's issue whenever the
local record carries a dispatch hold and removes `on-hold` whenever the local
record is unheld. Adding `on-hold` on the todo's issue by a collaborator with
repository write access sets the todo's dispatch hold, with generated reason
`held from GitHub by <login>`, GitHub actor, source and time, leaving any
existing local hold intact. Removing `on-hold` by a collaborator with write
access releases the current dispatch hold (including an automatic build-entry
hold, recording build-entry release evidence) and attributes that release to
the removing login. Neither action changes the claim, artifacts, prerequisites
or work already running. Structural holders keep their existing no-hold rule.
Label actions from a login without write access change no work record; unlike
gate approvals (which belong to project owners only), authorized hold changes
need only repository write access.

Reading the issue reads attributable `on-hold` label changes and applies each
accepted change once, in source order, retaining its GitHub action identity.
Applied action identities are kept in the record. Retrying a read cannot
reapply a processed action against a later manual hold. Label actions authored
by instrukt's own configured GitHub App bots (matched by verified bot identity)
are ignored as reflection output and never interpreted as fresh human commands.
A label snapshot lacking its action and author is insufficient to attribute a
new hold or release. Inability to verify the actor or read changes is reported
and leaves the record unchanged for that action; while any inbound label action
remains unverified or unread, reflection withholds restoring `on-hold` so an
unverified collaborator edit is not overwritten before verification retries.

`needs-sign-off` is the dedicated owner-only bidirectional sign-off label,
independent of `on-hold`. Reflection applies `needs-sign-off` on the todo's
issue (alongside `Needs you: Yes` on the board and the current preparation
digest prefix in the issue body) whenever the todo is actively waiting on human
irreversibility sign-off (`project/instrukt/spec/feature/workflow/irreversible-work-sign-off`),
and removes `needs-sign-off` once the wait ends (sign-off recorded,
classification cleared, `workflow.irreversible_sign_off` disabled, or
preparation invalidated back to agents). Removing `needs-sign-off` on GitHub is
admitted as a comment-less `Human action on GitHub` irreversibility sign-off
only when every condition holds:

- the acting GitHub login is a non-bot project owner (repository admin or listed
  in `github.approvers`, with repository write access) verified through the
  shared owner check;
- the action is not authored by instrukt's own configured GitHub App bots
  (matched by verified bot identity);
- the todo is currently waiting on human irreversibility sign-off; and
- every current preparation artifact version on the todo has been reflected to
  GitHub (`remote` present), proving the owner acted on reflected preparation
  evidence rather than unreflected local edits.

An admitted removal commits the `approval` stamp (`gate: irreversibility`,
binding the current preparation digest, `Actor::GitHub { login }`, `source_action`
retaining the issue number, GitHub action identity, label and event,
`source_comment_key: NULL`, no words, and no `approval_attention` row) together
with its `accepted` entry in `github_label_actions` in one transaction under
`state/writer.lock`. When `runner.autostart.work` is disabled for the todo's
kind and the signed-off todo is ready for build (not yet in active build or
previously build-entry released), the same transaction places the automatic
build-entry hold (`on-hold` + `work_gate_held`, keeping `Needs you: Yes` set
while removing `needs-sign-off`); otherwise the same tick's pickup proceeds
immediately. A removal
by a non-owner collaborator, a bot, or while the todo is not waiting on
reflected preparation records an `ignored` entry in `github_label_actions`,
records no sign-off, and triggers immediate restoration of `needs-sign-off`
during the same pass's flush while the todo still waits. Manually adding
`needs-sign-off` on GitHub records no workflow fact and reflection restores the
expected output labels. While any inbound `on-hold` or `needs-sign-off` action
remains unverified or unread due to a transient failure, reflection defers
overwriting both bidirectional labels and holds `events_page`, `events_last`,
and `reflections.etag` for retry.

Every other label instrukt writes is output only. Reflection restores those
labels (and unauthorized `on-hold` or `needs-sign-off` edits once verified)
from record state and never reads a collaborator's edit to those labels as work
state. Labels outside instrukt's output set remain collaborator-owned. Board
lanes and `Record status` reflection retain the existing contract; moving a
card changes no work fact. Hold semantics belong to
`project/instrukt/spec/feature/work/dependencies-and-holds`.

Reflection retains unfinished work across retries. Rate limiting defers
reflection until the provider permits it; it does not lose local work. Issue,
artifact, pull-request and board progress are recoverable without
claiming that a failed request had no remote effect. A retry reconciles against
what GitHub already shows before creating a duplicate issue, artifact version,
pull request or review.

Content GitHub refuses as invalid is a refusal of that content, where an
unreachable or rate-limiting GitHub is a wait. The refusal is kept with the
validation detail GitHub gave and reported with the todo as the reason its
reflection is outstanding. The same content is not sent again: a refused
request is sent again only once what it sends, or the published branch head
it concerns, has changed. The todo's other reflection continues, the local
record continues and other todos reflect independently. A refused artifact
version is followed by the artifact's next version as usual. Content that does
not change does not move: an artifact version whose content repeats the version
before it is not sent, and takes that version's place on GitHub or its refusal.

## Use cases

### UC-GR1: Continue recording work during a GitHub outage

```gherkin
  Given a developer has a todo available on their computer
  When they record progress on that todo
  Then the command commits locally and returns without contacting GitHub
  And its reflection remains pending until the runner reflects it
  But when GitHub is unreachable during reflection
  Then the accepted progress remains available locally
  And its GitHub reflection remains pending
  But when no GitHub credentials are available on their computer
  Then the progress is still recorded locally
  And the runner's reflection reports it as pending for lack of credentials
  But when GitHub is limiting their requests
  Then the reflection waits and completes once GitHub accepts requests again
  But when GitHub refuses the reflected content as invalid
  Then the progress is still recorded locally
  And the refusal is reported with the reason GitHub gave for it
  But when the runner is already reflecting on their computer
  Then recording progress still returns as soon as it is recorded locally
  And its reflection completes on the next runner reflection pass
```

### UC-GR2: Inspect a delivery's evidence on GitHub

```gherkin
  Given a developer's delivered todo has been reflected to GitHub
  When they inspect its issue and linked implementation review
  Then they can follow the intent, retained artifact versions and recorded decisions
  And identify the commit that delivered the work
```

### UC-GR3: A developer whose todo changed elsewhere is told to refresh first

### UC-GR4: Records posted by someone without write access never change a developer's work

### UC-GR5: A developer follows their work on a project board

```gherkin
  Given a developer's project reflects its todos to GitHub
  When their todos are reflected without a board already set up
  Then instrukt sets up the project board and its views automatically
  And the Board view uses board layout with columns by Record status and no filter
  And the Needs you view uses table layout filtered by needs-you:Yes
  And each Board column puts cards marked Needs you ahead of unmarked cards where that sort is available
  And setup applies Updated newest first within those groups and across the Needs you view where supported
  And each todo appears with its current record status
  And the Needs you field has only the red Yes option with its documented description
  When the developer lists active work after unattended setup without the Updated sort
  Then a reference below the work entries identifies Sort and Save changes in GitHub's View menu
  And it shows the Board order as Needs you ascending (Yes first), then Updated descending (newest first)
  And it shows only Updated descending (newest first) for the Needs you table
  When a todo starts or stops waiting on a person
  Then its Needs you marker is set or cleared, whatever its record status
  When an owned cockpit field or view is missing or its options, layout, filter or column field drift
  Then instrukt repairs it without requiring opt-in or leaving duplicate owned resources
  And views kept through repair retain the developer's chosen sort
  And unrelated user fields, views and built-in project workflows are preserved
```

### UC-GR6: A developer whose code is not on GitHub is told todos need it there

```gherkin
  Given a developer's project keeps its code on a host other than GitHub
  When they switch todos on for that project
  Then the change is refused, telling them in plain words that todos need the project's code on GitHub
  And their configuration is unchanged
```

### UC-GR7: A todo whose claim moves to a developer's computer is current when work starts

### UC-GR8: Record a GitHub approval decision

```gherkin
Given a developer has a current reviewed approval gate on a todo's GitHub issue
When an owner approves or requests changes in a comment addressed to the todo's agent and that decision is recorded
Then the decision binds the gate's current evidence and carries the owner's GitHub identity, the source comment and the words they wrote
And reading that comment again records no second decision
But when an owner's PRD approval is attempted without a current independent approving prd_review verdict for the current PRD and findings
Then recording the PRD approval is refused while change requests remain admissible
But when a collaborator who is not an owner wrote or edited that comment, or the cited comment belongs to another issue or pull request, appeared only as unaddressed thread context, or did not reach that todo's agent, or a non-owner-triggered turn attempts to record the decision
Then no decision is recorded from it
But when the owner later edits or deletes that comment
Then the recorded decision stands with the words it was given in
```

### UC-GR9: Control a todo's hold from its GitHub issue

```gherkin
Given a developer follows a todo through its GitHub issue
When a collaborator with write access adds the on-hold label
Then the todo is held with reason "held from GitHub by <login>" attributed to that collaborator
When instrukt's own bot adds or removes the on-hold label during reflection
Then those reflection actions change no hold state
When a collaborator with write access removes the on-hold label
Then the dispatch hold is released with the removing login recorded
And neither operation changes the todo's evidence or claim
But when another instrukt-written label is edited, a retired hold label is edited, or the board card is moved
Then no work state is changed and reflection restores the output labels
But when the actor lacks write access
Then their on-hold label action changes no work record and reflection restores the on-hold label
```

### UC-GR10: Recover work across supported record schema upgrades

### UC-GR11: A developer's public project gets a public board

```gherkin
Given a developer's project is public and reflects its todos to GitHub
When their todos are reflected without a board already set up
Then the board instrukt creates is public
When a maintainer makes that board private
Then it stays private as the project's todos are reflected again, from this computer and from another
And a board the developer then names in the project layer keeps its visibility
```

### UC-GR12: A developer follows their work on a new board GitHub would not make public

```gherkin
Given a developer's project is public and GitHub does not let instrukt change the visibility of projects
When their todos are reflected without a board already set up
Then instrukt sets up the board and it stays private
And their todos appear on it with their record status
```

### UC-GR13: Discuss a todo on its issue

```gherkin
Given a developer's todo is reflected to GitHub while agents keep recording progress on it
When the developer and collaborators discuss the todo on its issue
Then the conversation holds their comments, the orchestrator's answers to comments that addressed it, and code's fixed replies and safety-screening escalation notices
And the recorded progress adds no comment to it
```

### UC-GR14: Read a build review on the todo's pull request

```gherkin
Given a developer's repository todo has its branch on GitHub while it is built and reviewed
When an independent reviewer records a verdict on a commit of that branch
Then the todo's pull request is open and shows the reviewer bot's review of that commit
And the review states the verdict and what the reviewer found, readable in place
And it links the todo's review findings artifact
```

### UC-GR16: Follow a todo's work on its pull request while agents build it

```gherkin
Given a developer's repository todo is being built and reviewed on their computer
When a builder lands a commit on the todo's branch
Then the commit is on the todo's branch on GitHub
And the todo's pull request is open and shows it
But when GitHub cannot be reached
Then the work on the todo continues
And the commit reaches GitHub once it can be reached again
But when the branch on GitHub has moved where the todo's branch cannot follow it
Then the branch on GitHub is left as it is
And the developer is told why the todo's commits are not on GitHub
```

### UC-GR17: Ask or steer a todo's agent by mentioning it on GitHub

```gherkin
Given a developer's todo is reflected to GitHub with its issue and its pull request
When a collaborator with write access mentions the todo's agent in a comment on either while the todo is active, unheld and reported in its orchestrator's hands
Then the comment is handed over once for the todo's orchestrator, with that collaborator's GitHub identity
And recent prior comments from that issue, pull request or review thread — write-access collaborator and instrukt replies directly, and safe-screened comments from non-collaborators and external bots — accompany it as separated context-only data with speaker identity, timestamp and instrukt's own replies marked, and earlier comments outside the window are omitted with their omission noted
And HTML comments are stripped from both the addressed comment and accompanying thread-context comments before reaching the screener or agent
But when a comment does not mention the todo's agent
Then nothing is handed over for any todo agent and the todo's record is unchanged
But when a person without write access mentions the todo's agent
Then nothing is handed over for any todo agent and the todo's record is unchanged
And that person is told once on that issue or pull request that the agent answers project collaborators only
But when the todo is held, parked in the icebox, a structural holder, or reported in a non-waking state
Then nothing is handed over for any todo agent
And a fixed reply posted by code as the project App states that status locally without waking any model
But when a bot account writes the comment
Then nothing is handed over for any todo agent, nothing answers it and the todo's record is unchanged
```

### UC-GR18: Withhold and escalate a flagged outside comment in thread context

```gherkin
Given a developer's active, unheld todo is reflected to GitHub with an outside comment in its recent thread history
When a collaborator with write access mentions the todo's agent and safety screening flags that outside comment as unsafe
Then the collaborator's mention is still handed over for the todo's orchestrator with the rest of the thread context
And the flagged comment's text is withheld from context, replaced by a withheld marker carrying its speaker identity and comment link
And code posts one factual escalation notice as the project App on that issue or pull request naming the flagged comment's link and author
And a later mention on that issue or pull request does not post a second escalation notice for the same flagged comment
But when the screening endpoint is temporarily unavailable
Then handover waits and retries rather than delivering unscreened outside text or dropping the mention
```

### UC-GR19: Find the orchestrator's conversation from a todo's issue

```gherkin
Given a developer has access to the conversation of the orchestrator that last claimed a todo
And the orchestrator has released the claim and its runtime supplies a publishable link
When the developer reads the updated issue
Then the description links once to that orchestrator's conversation
And no comment announces the link
```

### UC-GR20: Follow a todo through its group on GitHub

```gherkin
Given a developer groups a todo before its parent has a GitHub issue
When both issues have been reflected
Then the developer can follow the child as a sub-issue of that parent
And the child description omits the group line
When the developer moves the todo to another group and reflection runs
Then only the new parent lists it as a sub-issue
When the developer removes the grouping and reflection runs
Then the child has neither a parent nor a group line
But when GitHub refuses a new grouping
Then the child description names that group
```

### UC-GR21: See what blocks a todo on GitHub

```gherkin
Given a developer follows a todo with two prerequisites
And one prerequisite has no issue in the current repository
When the todo is reflected
Then the available issue blocks the todo on GitHub
And the prerequisite line names only the missing prerequisite
And the developer can see which link failed in the local reflection report
When the developer replaces both prerequisites with another reflected todo
Then after reflection only the replacement blocks the issue and the prerequisite line is gone
When the developer clears the prerequisites and reflection runs
Then neither a blocker nor a prerequisite line remains
```

### UC-GR22: Find reflected work by kind on GitHub

```gherkin
Given a developer has a change whose GitHub issue still carries a kind label
And the organization supports the Change issue type
When the next reflection runs without a local edit
Then the developer can find the issue by its Change type
And the issue retains its collaborator labels and has no kind label
But when the organization lacks the matching type for another todo
Then the developer can find that issue by its kind label
And reflection of that todo completes
```

### UC-GR23: See a finished group on GitHub

```gherkin
Given a developer still sees an open group issue and an active board card for a group whose children were all delivered locally
When ordinary reflection runs without another edit
Then the group issue closes as completed and its card shows delivered
And the developer can still follow the group's links to its children
```

### UC-GR24: Start a todo on work that is still being integrated

```gherkin
Given a developer's integration candidate is on GitHub
And a repository todo's build starts on that candidate's commit
When the todo's branch reaches GitHub
Then no pull request opens for the todo on the candidate's commit
And the developer can read what the todo's pull request waits for
When a builder lands the todo's first commit
Then the todo's pull request is open and shows it
```

## Known caveats

- A new board is made public in a request that follows its creation. When that
  request ends without GitHub's answer, or GitHub is limiting requests at that
  moment, the board keeps whichever visibility GitHub gave it, which instrukt
  does not know, and nothing changes it later: a later pass cannot tell an
  interrupted request from a maintainer's choice. The board's visibility is
  read and changed in the project's settings.

- Code hosted anywhere but GitHub is not supported for todos.
- Whether `github.repository` names the repository the remote reaches is
  taken as written; instrukt does not check it.
- GitHub holds no copy of the work record. A todo is worked on the computer
  whose record holds it, and a record lost with its state database is not
  recovered from GitHub; preserving the state database is
  `project/instrukt/spec/feature/work/state-database`'s.
- Native artifact availability and accepted content size bound reflection;
  failure leaves the local evidence and pending reflection visible.
- Drift of an owned field, option or view is repaired at the next pass that
  writes a card, not within a tick of the drift.

## See Also
- [project/instrukt/spec/domain/work](../../domain/work.md)
- [project/instrukt/spec/feature/runtime/adapter](../runtime/adapter.md)
