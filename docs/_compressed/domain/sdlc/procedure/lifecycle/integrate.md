---
source_sha256: 573320bbb061ed92fb54432bf46bc6bf26b928d6635b2f54e33a69d35d8b7995
model: claude-opus-5-6
---
- goal = standing integrator composes finalized work, ready one-off heads, approved company knowledge proposals into verified candidate (company rendered agent material included), advances canonical main to exact commit, restores red baseline before cause repair, assesses failed dependency updates, clears provably zero-loss project upkeep obstructions or surfaces human-owned ones without discarding unique work; owns composition/failure interpretation/promotion/recovery/project upkeep response.
- main = actual canonical default ref; one standing integrator per subscribing procedure/project, runner starts/wakes it; candidate composition uses runtime-recognized isolated checkout separate from canonical and todo worktrees, runtime owns path, local branch noncanonical; `origin/integrate` published candidate independent of local path/branch; clearing provably zero-loss canonical-checkout obstructions acts in registered canonical checkout strictly within zero-loss boundary.
- MUST every todo candidate and ad hoc owing independent review per `general/policy/commits` carry independent `APPROVE` bound to exact SHA (digest-bound report for ad hoc) + green CI before main; author-exempt ad hoc commits green alone; only `integrate` writes `main`.
- verification = project CI/required checks | documented test command absent CI; GitHub protection guards main where CI exists.

## Steps

- MUST apply configured values to identified assignment/session.

<!-- @config: runtime.dispatch -->

<!-- @config: runtime.message_child -->

<!-- @config: runtime.read_thread -->

<!-- @config: runtime.inspect_thread -->

<!-- @config: runtime.finish_thread -->

### 1. Route activating event

- `workflow.finalized` (todo/finalized commit) -> read ledger, independent exact-SHA `build_review` `approve`, matching commit; reconcile repo; replay same project/todo/commit one logical handoff.
- `runner.ci_completed` (submitted candidate/result) -> reconcile exact candidate/current GitHub check state; step 3 only complete required result for commit.
- `runner.dependency_failing` (dependency branch/commit/failed check run) -> inspect exact evidence, judge bug per `sdlc/policy/todo-creation-discipline`, check existing and file kind `bug` once if warranted | add evidence to owner; preserve failed dependency PR; not red main/no revert; project supplies dependency branch selection to runner CI observation, procedure assesses.
- `runner.candidate_held` (held candidate/undecided commits/authoring sessions) -> runner asked reachable authors; decide only own listed commits (conflict resolution/recovery etc) per `general/policy/commits`, `instrukt review exempt --commit <commit> --basis <basis>` or independent review; others decide theirs; if held delivery should not delay others compose next without it; no author can decide -> candidate independent review requested by runner once no author decision left; proceed once all covered, nothing further asked.
- MUST when `runner.candidate_held` lists `gate_holds` (`revised_changes_requested` | `owner_gate`) NEVER promote candidate to canonical main even if CI already green/complete; neither asks author nor starts candidate review: `revised_changes_requested` -> co-review revised verdict to change-requested (findings returned to author, todo finalize readiness cleared), wait for later approved head containing commit or compose next candidate without held delivery; `owner_gate` -> owner-gated PR adding commit lacks owner approval (given/carried) on contained head, wait for owner approval or compose next candidate without held delivery.
- `runner.main_failing` (remote main head red CI) -> step 5 revert offending delivery then separate repair todo.
- `runner.proposal_approved` (company home's open PR/branch/exact approved head) -> fetch branch, confirm head still exact event commit and `instrukt review show <head>` approving; moved/nonapproving wait newer event; compose exact head step 2 ready one-off; replay project/head one handoff; verdict not event authorizes.
- `runner.worktree_submitted` (ordinary project submitted ad hoc branch/exact head via `instrukt repo submit`, `general/policy/commits`) -> inspect branch and exact `head`, NEVER company home (only proposal event admits); verify range review/exemptions (`instrukt review show <head>`), compose exact head onto `origin/integrate` via existing review/CI gate; replay project/branch/head one handoff; authority = coverage/exemptions + green, not event.
- `instrukt.upkeep.<area>.stalled` | `instrukt.upkeep.<area>.recovered` (`checkout`, `publication`, `graph_handoff`, `reclamation`, `proposals`, `review_readiness`) -> handle under *Resolve or surface project upkeep obstructions*; event names upkeep to reconsider and authorizes nothing by itself, MUST re-read live state first.
- event delivery = idempotency keys/per-consumer cursors; wake reason to inspect evidence, never authority to repeat merge/promote current arbitrary branch head.

### 2. Compose and publish candidate

1. MUST fetch current remote main/candidate branches, inspect worktree before reuse, preserve unique edits/in-flight candidate; prepare/reuse runtime isolated checkout supplying project/noncanonical working branch/accepted base/continuing task, confirm placement/Git identity; preserve exact existing candidate head across transition.

<!-- @config: runtime.prepare_workspace -->

2. MUST compose accepted upstream main in integration checkout, merge finalized `<slug>/work` | ready one-off branch; required review per `general/policy/commits` exact branch head approval+complete report, changed/unreviewed waits current review, no per-commit git-note verdict; author-exempt ad hoc commits (`instrukt review show <commit>`) no report needed; root uncommitted files outside candidate untouched.
3. MUST read delivery context/diff/history; needed integration commit around delivery intent with `instrukt repo commit` and review-routing choice per `general/policy/commits`; merging already reviewed/exempt work owes no review, record exemption basis.
4. MUST fold via `instrukt docs fold <slug>` before freeze per owning docs contract (clear `binding_reservations` once attached tests present); reviewed new extension fills with cleared `delivered_by` -> register newly delivered IDs under `listed` in `docs/project/index.yaml` if absent; regenerate `instrukt docs render`, verify `instrukt docs validate`, `instrukt docs render --check`; exact verified commit includes folded snippets/index/entrypoints.
5. MUST company home after compose/fold render/check root entrypoint only via `instrukt docs render`, `instrukt docs render --check`; mechanical rendering commit `instrukt repo commit` under reproduction basis (`general/policy/commits`); preserve owning reproduction/full-tree checks; no coverage for skill/catalog changes (authorized CI writer); finding admits no candidate, return content to owner/preserve previous output until repaired; identity/proposal authority/exact-head review keep owners.
6. MAY batch finalized candidates by judgment; retain represented work/commits to attribute failure to responsible todo/proposal. MUST perform composition-semantics check whenever a merged delivery or batch touches a shared invariant, schema, workflow contract or coordination boundary alongside recent `main` changes or another batched delivery even with zero textual conflicts -- examine combined semantics and require focused behavioral evidence covering both changes together before promoting; split, serialize or kick back any delivery whose composed behavior breaks a shared invariant.
7. MUST push exact resulting commit to `origin/integrate`; main unchanged pending verification; rejected push failed publication not verification.
8. MUST when candidate = one finalized or submitted commit already fast-forward of remote main needing no fold/merge commit, read its required checks on GitHub first: all succeeded on that exact commit -> open no PR, that evidence is candidate verification, step 3 admits; any required check missing/skipped/unfinished/failed -> unverified, continue: inspect CI triggers; if PR required open/reuse runtime-attached working branch to canonical main with repository/branch/frozen head/target/title/delivery description; confirm exact PR head equals published `origin/integrate`, verification starts; differing head no evidence; reuse on later candidates/check updated head after push.

<!-- @config: runtime.open_pull_request -->

### 3. Verify exact candidate

- MUST CI use configured trigger; push alone only if configured; runner checks exact candidate via conditional requests on ticks/wakes `runner.ci_completed`; PR verification follow native PR-watch instructions/yield native or runner completion; reconcile same candidate, missing/incomplete/mismatch -> main unchanged.
- MUST no CI: runner `runner.ci_completed` `no_ci` exact candidate -> documented project test command in integration checkout exact candidate; missing/fail no admission; company home ordinary docs validation + `instrukt docs render --check` exact candidate entrypoint-only local gate; builders/reviewers/evaluator add no suite execution.
- green -> fast-forward main exactly verified candidate/push, no extra merge commit, confirm remote exact SHA, required checks guard push.
- MUST when delivered todo's `verification-findings` name confirming runs owed (in-place dispatch-input bootstrap, `sdlc/policy/live-verification`): before recording delivery dispatch each named run on promoted main head, hold one scheduled reply check past expected completion (`general/procedure/ai-to-ai-operations`), on wake read each run's identity (repository, workflow path, branch, head SHA = promoted head) and result; all pass -> record delivery (Step 6); delivered workflow/script failing -> Step 5 revert first + `instrukt todo stamp <slug> --kickback --reason "<failure summary>"`; failure of tests delivery did not change = pre-existing observation, fails nothing; nothing waiting on delivery starts until recorded.
- red -> read failure, return findings to responsible todo and `instrukt todo stamp <slug> --kickback --reason "<failure summary>"` (resets finalized handoff, wakes `todo-owner` even with no new push; continuing engineering owner remediates directly in `<slug>/work` or via optional specialist round rather than re-planning unless contract itself is defective) | trivial fix within integration scope | isolate batch culprit; intent/prepared contract changes return through orchestrator not integration correction.
- MUST changed candidate push to `integrate` and fresh verify; same candidate gate for work branches/one-off heads, changed after green invalidates evidence.

### 4. Conflicts and rejected promotion

- MUST preserve both sides' intentional behavioral contributions, neither winner.
1. read each conflicted file, understand both intents (feature/fix/architecture); distinguish orthogonal vs mutually exclusive design.
2. orthogonal -> merge both.
3. architectural -> identify more evolved design and carry other's features/fixes into it.
4. NEVER wholesale ours/theirs unless one side no meaningful change (e.g. whitespace).
5. verify all public APIs, behavioral features from both, tests both still valid.
- MUST stage resolved files, `instrukt repo commit` review-routing choice (resolution own change, author decides review per `general/policy/commits`); fresh candidate verification.
- MUST main moved/rejected push -> fetch/inspect ancestry, reconcile current main preserving accepted deliveries; new merge/rebase/resolution new verification via `integrate`, never changed commit directly main on old green; no shared local main rebase or overwrite others' uncommitted files.

### Resolve or surface project upkeep obstructions

- routine canonical sync = runner: confirm remote main after promotion, next wake fast-forwards clean canonical checkout, publishes docs, hands revision to blueprint; no routine agent sync.
- MUST on `instrukt.upkeep.<area>.stalled` re-read live state in canonical checkout / owning surface (`git status`, `git rev-parse`, `instrukt status`, `instrukt hooks status`) before acting -- obstruction may have cleared, event authorizes nothing.
- MUST auto-resolve ONLY provably zero-loss obstructions against live state: `checkout` `local_changes` -> re-verify live every modified/untracked path matches `origin/<main>` byte-for-byte (deleted absent on `origin/<main>`), restore cleanly only if zero unique content; `checkout` `wrong_branch` -> re-verify live clean before switching back; `checkout` `diverged` -> re-verify live byte-identical trees (`git diff --quiet <main> origin/<main>`) before aligning to `origin/<main>`, NEVER rely on patch-equivalence (`git cherry` / `unique_commits`, diagnostic only), else leave untouched and ask host operator; `publication`/`graph_handoff` -> clean at canonical main and no running hook sync -> run `instrukt sync` or re-inspect `instrukt hooks status`; `reclamation`/`proposals`/`review_readiness` -> inspect named items/findings, repair safe lossless state or escalate operator action.
- MUST preserve unique work: NEVER discard unique uncommitted edits, untracked files absent on `origin/<main>`, or a diverged canonical branch whose tree differs from `origin/<main>` (regardless of `unique_commits`); leave canonical checkout untouched and ask host operator in thread naming exact files/commits (`general/policy/human-contract`, `sdlc/policy/version-control-safety`).
- MUST keep operational recovery here; file via `instrukt bugs report` ONLY when live diagnosis establishes `instrukt` code broke a contract (`general/procedure/bug-reporting`).
- `instrukt.upkeep.<area>.recovered` -> confirm area healthy, settle any open wait, take no further action.

### 5. Restore red main first

- MUST revert offending delivery first if main red despite gate; revert removing more than red head's own promotion = own change, record review-routing choice; compose/push via `integrate`, CI | local `test` absent CI; prioritize verified restoration before subsequent deliveries on known red; separate cause repair todo; judge bug per `sdlc/policy/todo-creation-discipline`, check existing file once kind `bug` if warranted or add evidence to owner.
- MUST if cannot restore preserve failure here, ask human-owned questions here leaving waiting thread; failure without waiting thread anomaly; notification may deliver session ref only never failure content.
- MUST when pausing waiting on human-only operator decision/blocker (unrecoverable red main, human-owned conflict) alert operator via `instrukt events alert` under `general/procedure/event-handling/overview`.

### 6. Complete handoff and park

- MUST after promotion confirm exact remote commit, record `instrukt todo deliver <slug> --commit <sha>` confirmed delivered SHA; instrukt removes clean `<slug>/work` and deletes branch locally/on `origin` each computer, no manual removal (`general/policy/shared-machine-resources`).
- MUST inspect `instrukt todo show <slug>@<identity-prefix> --json`, finish each recorded non-standing delivered orchestrator via `runtime.finish_thread` per `sdlc/policy/todo-creation-discipline`, never standing integrator; owed removal visible ledger not gate; retain thread record/attempt evidence.
- knowledge proposal = no todo/delivery record; confirm remote main contains exact head, GitHub marks PR merged, author removes branch/worktree.
- submitted ad hoc `runner.worktree_submitted` = no todo/delivery record; confirm remote main contains exact head, runner mechanically removes submitted worktree/local and `origin` branches once merged (`general/policy/shared-machine-resources`).
- MUST park/finish standing thread per `general/procedure/event-handling/overview` when no open verification candidate/pending delivery or conflict/open human question; next subscribed event (step 1, incl. project `instrukt.upkeep.*`) resumes in place, mandate across idle under standing binding.

## Outputs

- exact verified candidates promoted/remote confirmed, pending docs folded, one-offs/approved knowledge same gate, company rendered material; durable delivery evidence | findings and `--kickback` to responsible todo; red main verified revert before separate repair; provably zero-loss project upkeep cleared or focused host-operator questions preserving unique work.

## Recovery

- MUST interruption inspect work record/integration checkout/submitted SHA/remote refs before continuing, preserve candidate/reconcile replay, restart not new handoff.
- failed push/fetch/observation = explicit unresolved operation.
- unresolved conflict stays integrator/contracts; ask only missing human intent/human-owned exposure in thread.
- MUST already promoted reconcile delivery not merge again; when todo's `verification-findings` name confirming runs owed (Step 3) containment on main clears none: establish each named run's identity/result against promoted head, dispatch any not yet made, take Step 3 passing/failing route before recording delivery; otherwise `instrukt todo deliver <slug> --commit <sha>`, step 6 `instrukt todo show <slug>@<identity-prefix> --json`, finish recorded non-standing orchestrators via `runtime.finish_thread`; release owed claim `instrukt todo update <slug> --unclaim` confirm, record handoff; runtime owns other session ending.
