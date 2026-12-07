---
description: Attributed commits — `instrukt repo commit` authors an agent's commit as that agent, records its session and the caller's declaration of human involvement, names the work item when given, refuses caller-written trailers, and outside any session leaves the developer's own identity untouched.
---
# Attributed Commit — Spec

## What it is

A commit records who did the work and under which circumstances. When an
agent commits through `instrukt repo commit`, the commit is authored by that
agent, names the session it ran in, carries the caller's declaration of
whether a human was involved, and names the work item when one is given.
These facts come from the caller's environment and configuration, never from
guesswork: what cannot be resolved is left out, and outside any agent session
the commit is the developer's own. The trailers are instrukt's alone; a
message that writes them itself is refused.

## Canonical fields

### Resolution

| Fact | Source | Unresolved |
| --- | --- | --- |
| Active runtime and its session id | the selected adapter's recognition of the caller's native session (`project/instrukt/spec/domain/configuration`) | no `Session:` trailer |
| Bot-role author | the recognized session's recorded role and configured App's verified bot login/id | refuse with the App identity configuration door |
| Active agent outside a bot role | the selected adapter's reported agent identity, when it can resolve one | the git user's own identity as author |
| Non-bot agent author | the global layer's `agents.<name>.git_author` for the active agent | refuse and name `agents.<name>.git_author` |

A recorded bot role uses its selected App's bot noreply author under
`project/instrukt/spec/feature/work/github-apps`, before provider-agent lookup.
The bot account id, not the App id, forms the noreply address. Local author
resolution consumes the machine's complete setup-verified bot identity through
work's actor capability. It needs no GitHub-hosted repository, App private key,
installation token or remote write authorization for the local repository. Unmapped agent
roles use the project App. This works with T3's recognized native session even
when T3 reports no provider-agent identity. A known role with unavailable App
identity refuses rather than writing under the developer's name. A roleless
human session keeps the existing non-bot resolution.

The runtime is `runner.runtime` or, unset, the compiled adapter; recognising caller identity does not select one.
An adapter may identify the provider of its recognised session, but an unknown
agent identity stays unresolved rather than being inferred from an ordered
configuration entry. The adapter's metadata carries the observation.

### The message

- The caller supplies one message: a subject and an explanatory body.
- instrukt appends, after a blank line, in this order:
  - `Session: <runtime>:<id>` — when a runtime resolves;
  - `Human-Involved: true|false` — always; the caller's declaration through
    `--human-involved true|false`, `false` when omitted;
  - `Todo: <slug>` for a recorded work item, or `Planned-Todo: <slug>` for a
    planned association — when the caller supplies `--todo`.
- **Refusal.** A message containing a line whose key is `Session`,
  `Human-Involved`, `Todo` or `Planned-Todo`, in any letter case, is refused before anything
  is committed; the refusal names the options that supply those facts.
- The work-item slug is checked for form; whether the item exists is checked
  only when the todos module is on (`project/instrukt/spec/domain/work`).
  With todos off, `--todo <slug>` writes `Todo: <slug>` as given; it never
  infers a planned association. With todos on, recorded and planned
  associations follow the existence check above.

### What is committed

- Commits what the caller staged in git's index, as plain `git commit` does;
  `instrukt repo commit` stages nothing.
- The project's own git hooks run as for any commit, and the commit waits for
  them however long they take; a hook that refuses the
  commit leaves nothing committed.
- Works in any git repository; the project layer is not required.

### Documentation gate

In an adopted project, whenever the staged diff touches any path under `docs/`,
`instrukt repo commit` runs three mechanical checks in-process against the
staged index before invoking git:

<!-- planned-change:fix-written-ahead-pending-snippet-unit-gate -->
1. **Documentation validation** (`project/instrukt/spec/feature/docs/snippet-validation`),
   with `todos`-aware wiring matching publication.
2. **Compressed-unit inspection** (`project/instrukt/spec/feature/publication/compressed-units`),
   target-aware when `--todo <slug>` is supplied so pending documentation owned
   by that slug is evaluated as delivered without false positives.
3. **Runtime entrypoint budget check** (`project/instrukt/spec/feature/publication/compressed-units`),
   likewise target-aware when `--todo <slug>` is supplied.
<!-- change:fix-written-ahead-pending-snippet-unit-gate -->
1. **Documentation validation** (`project/instrukt/spec/feature/docs/snippet-validation`),
   with `todos`-aware wiring matching publication.
2. **Compressed-unit inspection** (`project/instrukt/spec/feature/publication/compressed-units`),
   evaluating the target lens for `<slug>` when committing on a pre-fold todo
   work branch `<slug>/work` (where `<slug>` is a valid todo slug) and the
   current contract lens on every other branch — including ad-hoc write-ahead
   branches committed with `--todo <slug>`, which land unfolded on the canonical
   branch (`general/policy/commits`).
3. **Runtime entrypoint budget check** (`project/instrukt/spec/feature/publication/compressed-units`),
   using the same branch-scoped lens as compressed-unit inspection.
<!-- /planned-change:fix-written-ahead-pending-snippet-unit-gate -->

Any validation finding, stale/missing/orphaned/invalid compressed unit, or
runtime entrypoint byte-cap overrun refuses the commit before git runs, naming
each failing diagnostic clearly and leaving HEAD and the staged index
unchanged. Commits whose staged diff touches no path under `docs/` — and
commits in unadopted repositories — bypass the documentation gate with no extra
overhead.

### Review routing

Every commit carries its author's review-routing choice, the either-or of
`general/policy/commits`, which the command takes when committing.

| Option | The choice | What it records |
| --- | --- | --- |
| `--review` | The commit goes to the independent review of a head that contains it: a delegated commit review, or a todo's build review. | Nothing. |
| `--exempt <basis>` | The commit owes no independent review, for the stated basis. | The commit's exemption with that basis, through work's admission (`project/instrukt/spec/feature/work/github-apps`, Admission of review evidence). |

- **In an adopted project** exactly one of them is required. Without either,
  nothing is committed and the refusal names both options and
  `general/policy/commits`; both together, or an empty basis, are refused the
  same way.
- **Outside an adopted project** no review evidence is kept, so the choice is
  not required: `--review` is taken and records nothing, and `--exempt` is
  refused before anything is committed, naming that review evidence belongs to
  an adopted project.
- **The exemption follows the commit.** It is recorded once the commit exists,
  declared by the caller, which is the session the commit's `Session:` trailer
  names when one resolves. When work refuses it or cannot record it, the
  commit stands: the command prints the commit's id, names
  `instrukt review exempt --commit <id> --basis <basis>` as the door and ends
  failed.
- **A decision taken after committing** is recorded with
  `instrukt review exempt`.
- **The choice is no trailer.** The message carries only the trailers above;
  the exemption is review evidence, and a review choice leaves no trace.

### Worktree commits and review

In an adopted project where effective `modules.todos` is `true`, only the integrator writes main: `repo commit` refuses the canonical branch and directs authoring to a todo or short-lived ad hoc worktree. When `modules.todos` is `false` or outside an adopted project, no integrator paradigm is enforced on main and `repo commit` permits commits on the canonical branch. Review binds the committed worktree head before merge when the integrator path is active; the complete report and verdict accompany that candidate. The per-SHA direct-main `repo stamp` surface and review notes are removed.

## Use cases

### UC-RC1: An agent acting for a person commits its work under its own name

```gherkin
Given an agent working for a developer in a session of a configured runtime
And the agent's git author is configured on the computer
When the agent commits its work, declaring that the developer was involved, for a named work item
Then the commit is authored by the agent
And the commit records the runtime and session it was made in
And the commit records that a human was involved and names the work item
When the agent's message itself contains a session line
Then nothing is committed and the agent is told how to supply that fact
```

### UC-RC2: A developer committing outside any agent session keeps their own identity

```gherkin
Given a developer at a terminal with no agent session in its environment
When the developer commits through instrukt
Then the commit is authored by the developer's own git identity
And the commit records no session
And the commit records whether a human was involved as the developer declared
```

### UC-RC3: Direct-main review notes (retired)

Retired: no agent authors direct commits on main. Worktree-head review precedes integration.

### UC-RC4: An interrupted commit leaves the repository as it was

```gherkin
Given an agent committing a staged change while the project's hook runs
When the commit is stopped by an interrupt or termination signal
Then nothing is committed
And git holds no lock in the repository
And the staged change remains staged in the index
And the agent's next commit succeeds
```

### UC-RC5: Canonical-branch commits follow the project's todos switch

```gherkin
Given an adopted project repository on its canonical branch
When modules.todos is enabled (explicitly or by default) and an agent runs instrukt repo commit on the canonical branch
Then nothing is committed and the refusal explains that the canonical branch is integrator-only while modules.todos is enabled
When the project sets modules.todos to false and the agent commits on the canonical branch
Then the commit succeeds on the canonical branch with normal attribution and review-routing behavior
When an agent commits on the canonical branch of an unadopted repository
Then no integrator restriction blocks the commit
```

<!-- planned-change:fix-written-ahead-pending-snippet-unit-gate -->
### UC-RC6: Documentation commits fail fast on validation, compressed-unit, or entrypoint-budget defects while non-doc commits skip the gate

```gherkin
Given an adopted project repository on a non-canonical branch with valid documentation and current compressed units within runtime byte caps
When an agent stages a change under `docs/` that introduces a documentation validation finding, a stale/missing/orphaned/invalid compressed unit, or an over-cap global runtime entrypoint and runs `instrukt repo commit`
Then nothing is committed and the refusal reports the actionable validation, unit, or budget diagnostics
When the agent stages pending documentation and its matching target compressed unit for a recorded todo and runs `instrukt repo commit --todo <slug>`
Then the target-aware doc gate evaluates the todo's delivered view without false positives and the commit succeeds
When the agent stages only a non-doc change while an unrelated doc defect exists outside the staged diff
Then the documentation gate is skipped and the commit succeeds with no doc-gate overhead
```
<!-- change:fix-written-ahead-pending-snippet-unit-gate -->
### UC-RC6: Documentation commits fail fast on validation, compressed-unit, or entrypoint-budget defects while non-doc commits skip the gate

```gherkin
Given an adopted project repository on a non-canonical branch with valid documentation and current compressed units within runtime byte caps
When an agent stages a change under `docs/` that introduces a documentation validation finding, a stale/missing/orphaned/invalid compressed unit, or an over-cap global runtime entrypoint and runs `instrukt repo commit`
Then nothing is committed and the refusal reports the actionable validation, unit, or budget diagnostics
When the agent on a todo's pre-fold work branch `<slug>/work` stages pending documentation and its matching target compressed unit for that todo and runs `instrukt repo commit --todo <slug>`
Then the target-aware doc gate evaluates that work branch's delivered view without false positives and the commit succeeds
When the agent stages only a non-doc change while an unrelated doc defect exists outside the staged diff
Then the documentation gate is skipped and the commit succeeds with no doc-gate overhead
```
<!-- /planned-change:fix-written-ahead-pending-snippet-unit-gate -->

<!-- planned:fix-written-ahead-pending-snippet-unit-gate -->
### UC-RC7: Written-ahead pending documentation on an ad-hoc branch is gated under the current contract lens even with `--todo`

```gherkin
Given an adopted project repository with a compress-everything domain holding a live snippet with its current compressed unit
And an agent working on a non-todo ad-hoc branch writing pending documentation ahead for a todo
When the agent stages a brand-new pending snippet carrying `delivered_by` for that todo without a compressed unit and a `planned-change` block on the live snippet with its current compressed unit unchanged, and runs `instrukt repo commit --todo <slug>`
Then the documentation gate evaluates the staged index under the current contract lens and the commit succeeds carrying the todo attribution trailer
When the agent stages a compressed unit for that pending snippet and renews the live snippet's unit to the todo's delivered digest on the ad-hoc branch and runs `instrukt repo commit --todo <slug>`
Then nothing is committed and the documentation gate reports the pending snippet's unit as orphaned and the live snippet's unit as stale
```
<!-- /planned:fix-written-ahead-pending-snippet-unit-gate -->

## Known caveats

- T3's caller lookup supplies a native session without verified provider-agent
  identity. A bound bot role resolves through the recorded role and verified App;
  the unresolved-agent fallback applies only outside that path. Selection order
  never supplies identity evidence.
- Outside the bot-role path, a resolved agent with no configured git author is
  refused with the door `agents.<name>.git_author`.

## See Also

- [project/instrukt/spec/domain/repository](../../domain/repository.md)
- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
