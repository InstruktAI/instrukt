---
source_sha256: f8390afb8f999d2946407b7bdd03a016bf29105cd2a4b0a96d3a2fe0ba8ac58d
model: gemini-4-neon
---
## Dispatch Rules
- MUST classify change for reviewer selection only, never in brief: code, mixed code/docs, directive docs and other substantive changes -> stronger; docs changing what snippet establishes but directing no agent differently -> lighter (`general/policy/documentation-discipline`); reviewer sizes review from diff (`sdlc/procedure/lifecycle/review`).
- MUST select via reviewer role mapping in `~/.instrukt/agents.yaml`.
- MUST every delegated review (`prd-reviewer`, `architecture-reviewer`, `plan-reviewer`, `build-reviewer`, `commit-reviewer`) carry coordinates + optional widening source pointers only, never classifications, narrative summaries or asserted constraints (`sdlc/procedure/lifecycle/review`).
- todo review coordinates = slug, review phase, target (`artifact@digest` | exact candidate `head` and `base` for builds), report artifact, on re-review/recovery prior findings digest and any missing obligation, optional widening pointers incl. `log` for orchestrator challenge; commit-review coordinates in `sdlc/procedure/lifecycle/work/review-commits`.
- MAY producer briefs (e.g. `builder`, `planner`) carry orchestration direction.
- role order = performance and cost weighed by person configuring it; parent/orchestrator MUST take first available role candidate in `~/.instrukt/agents.yaml`; assignment carries profile/model/effort/native options, procedure supplies role.
- MAY fallback to next configured available entry after proven rejection before native session creation (`instrukt todo attempt --not-started`); ambiguous start retains identity for reconciliation, no duplicate.
## Review Quality Gate (Orchestrator-Owned)
- workflow boundary refuses every preparation/build verdict unless phase-specific report exists and binds current digest + current reviewed target; orchestrator runs substance check (not second review or checklist-form audit):
1. MUST open current report and confirm it substantively judges the whole change and surfaces actually touched, with grounded `Method:` and evidence on every finding (no mandatory `N/A` inventories required).
2. MUST for zero blocking findings verify `Why No Issues` evidence is target-specific.
3. MUST if either fails reject review and re-dispatch with configured reviewer role selection, coordinates only naming prior report digest and missing substance (`sdlc/procedure/lifecycle/review`).
## Orchestration Loop
1. MUST call `instrukt todo work {slug}` (| `instrukt todo show {slug} --json`) to claim active todo and inspect factual ledger; scope slug, future pickup runner.
2. MUST read artifacts, digests, stamps, claims, bindings, git state, open findings, gate status; code enforces only three hard integrity invariants; route under `sdlc/procedure/lifecycle/overview`.
3. MUST reserve each delegated child round via `instrukt todo attempt {slug} --role <role> --procedure <id> --args {slug} --brief -`; preserve rendered brief, role, attempt, semantic key, display title, captured shared head, any `prior_session`; route per Continuing vs. Starting Fresh via configured runtime operations (`general/procedure/ai-to-ai-operations`); yield while valid work continues, read native result/current ledger before next move.
4. MUST assess session/work evidence; completion only required artifact + stamp with current target bindings, not reply/ended run alone.
5. MUST re-read `instrukt todo show {slug}` after every material outcome/recovery; handoff stamp `--finalize-ready`, release claim via `instrukt todo update {slug} --unclaim`.
- todo shares unified `todo-orchestrator`'s single `<slug>/work` worktree/branch; repository todo children inherit it with shared isolation (`task-preparer` on `kind: task` = worktree-less child attempt); MUST retain interrupted reservation and recover its existing native task before retrying; completion stamps atomically release workspace attempts before next role admitted; runtime adapter supplies capabilities not policy, record facts not stored phase machine.
## Continuing vs. Starting Fresh
- MUST every new delegated round reserve first with `instrukt todo attempt`, reporting retained `prior_session` and resolved selection.
- MUST continue via attempt -> `instrukt todo bind` new attempt to `prior_session` + recorded shared placement BEFORE configured child messaging sends new brief, whenever prior present, reachable same runtime, matches resolved selection, current orchestrator can continue with native result delivery to itself (not former claim holder), AND round is producer follow-up (`architect`, `planner`, `builder`, `deferrer`, `finalizer`) | reviewer finding-closure re-check (`prd-reviewer`, `architecture-reviewer`, `plan-reviewer`, `build-reviewer`) with ALL target changes only addressing that reviewer's findings (no unrelated edits/substantive scope or design rewrite), loop not deadlocked, brief re-review coordinates per Dispatch Rules (`general/principle/session-lifecycle`).
- MUST every other admitted round start fresh: attempt -> configured delegation -> immediately `instrukt todo bind` new native child id + recorded placement if any; default attempt 1, roles outside list (`diagnoser`, `drift-analyzer`), confirmed unusable/former-orchestrator `prior_session` chosen before bind, changed selection, reviewer unrelated edits/substantive scope or design rewrite, deadlocked review loop.
- MUST mid-attempt recovery (missing stamp | bounded recovery stopped turn) continue active attempt directly via configured child messaging, no new reserve.
## Terminal Child Cleanup
- MUST handoff clear scheduled reply check (`general/procedure/ai-to-ai-operations`), execute `instrukt todo update <slug> --unclaim` and confirm outcome; next owner waits claim release not session end; unfinished human conversation retains session never claim; refused release unresolved.
- MUST between rounds retain available workers by recorded session ids; once outcome recorded and no later round/human conversation needs child record contribution and handoff.
- MUST at finalized todo handoff to `integrate` (`--finalize-ready` + `--unclaim`) | terminal state (`delivered` | `withdrawn`) finish recorded orchestrator threads via configured instruction under `sdlc/policy/todo-creation-discipline`; finished resting orchestrators wakeable in place:
<!-- @config: runtime.finish_thread -->
- session ending/cleanup = runtime except finishing completed todo orchestrator threads; MUST preserve unresolved cleanup + responsible owner.
## Container Slug Handling
- holders = child-resolution entrypoints never executable work; frozen seeding context not plan.
- MUST resolve direct children via recorded group membership, never slug prefixes/prerequisites.
- preparation considers eligible direct children needing preparation; work considers dependency-satisfied prepared/in-progress children; each own evidence/claim; later pickup runner.
## Conversation and Status Discipline
- MUST read recorded conversation via configured runtime read when observation needs it; distinguish already-read from new evidence, never assume incremental-tail options; silence = no new conversation evidence observed.
- MUST check actions against brief even running; outside lane -> direct back to boundary, record departure in todo `log`; neither status nor justification widens brief.
- `running` -> preserve session/pending assignment, assess concrete obstruction; `needs-input` -> read question, classify input; `ended ok` -> check artifact/stamp; `ended failed` -> read failure/record evidence; `gone` -> inspect confirmed absence, select recovery; failed native status observation = unknown.
- MUST child ending without required evidence -> read closing message/current record, bounded recovery to retained session if can continue; preserve unavailable attempt and route grounded failure under recovery contract.
- runtime delivers child endings to parent; scheduled reply check finds missing ending; parent owns recovery decision.
## When Attention Arrives
1. MUST read native result child id then role/attempt binding/report; distinguish finished-turn/failed-turn/input-wait, missing message = evidence gap; read later human input first, apply current steering/preserve explicit boundary; stale dispatch assumptions no authority.
2. MUST read native evidence, session conversation, work artifacts under `general/procedure/ai-to-ai-operations`; unchanged conversation does not dismiss failure.
3. MUST obstruction -> When Worker Needs Help; apparent completion -> verify required report/stamp before re-deriving action.
4. MUST yield while valid work continues; native results + scheduled reply check restore attention, no terminal polling loop.
5. MUST send substantive next work/recovery, never acknowledgement-only guidance.
## When Worker Needs Help
1. MUST classify remaining decision under `general/policy/human-contract`; technical recovery to agent owner with evidence/governing addresses; never edit `<slug>/work` during open child attempt.
2. MUST record next contribution/owner; unresolved technical question -> evidence.
3. MUST responsible session ask human-owned question in own thread; child native input-wait reaches parent, read question/apply existing mandate; recorded approval/request-changes reaches live claim-holding orchestrator as direct attention, re-derive obligation from updated record; MUST keep scheduled reply check armed while child attempt remains open and NEVER clear it or park waiting on human question without first closing/failing attempt, recording hold or raising obligation with `instrukt events raise` -- open child attempt mutes runner recovery.
4. MUST raise what no todo session can settle (`instrukt events raise <todo>... --obligation <text>` for concerned active todos, no conversation content): worker question orchestrator cannot answer, overlapping/conflicting live todo, outside-project existing solution, decision owned by person not reached in todo threads; coordinator returns to origin (`general/principle/origin-routing`); continue unaffected work, follow coordinator pause on arrival.
5. unattended failure = anomaly; notification runner's decision; only anomaly session or dispatch hold reference may be delivered.
## Agent Degradation Handling (Orchestrator-Owned)
- MUST worker lacking required artifact + stamp remains incomplete; read failure evidence before recovery, preserve recorded session and produced work; failed send proves delivery failure only; silence proves neither failed startup nor unusable session.
- MUST inspect via configured runtime status/conversation reads and work records; recover executing worker within brief via native child messaging.
- availability selection = runtime checks + ordered dispatch contract; no manual provider-status mutation/restart/quota timer; elapsed time alone retries nothing.
- MUST distinguish start failure vs failed observation vs execution started incomplete; proven pre-session rejection -> retry via native runtime supported availability selection; ambiguous start retains identity/pending work for reconciliation; if recovery cannot complete preserve pending step/report anomaly.
## Review Convergence & Upward Correction (Orchestrator-Owned)
- MUST own convergence and proportion across review loop (`sdlc/procedure/lifecycle/review`); when review hits threshold, repeats on same invariant, or remediation adds disproportionate machinery (caches, recovery state machines, cross-context coupling), stop symptom patching:
1. Inspect `review-findings`, commits since baseline and architectural-cost questions (`sdlc/policy/preparation-artifact-quality`).
2. Clean proportionate fix -> remediate (continuing owner or responsible producer) and return for focused delta re-review (no `APPROVE` while blocking finding stands); churning/repeated invariant/flawed design premise -> MUST reopen design, compare against smallest working extension of existing flow (peer challenge under `sdlc/policy/peer-invocation` when consequential) and simplify before another pass -- NEVER prescribe ad-hoc workarounds in a worker brief or push technical trade-offs (cache retention, API call strategies, module boundaries) to human (`general/principle/stewardship`); all findings resolved -> reviewer records `APPROVE`.
3. Record concise rationale in todo `log` for audit.
- NEVER stamp verdict on independent reviewer's or verifier's behalf, or rebrand unresolved blocking findings as non-blocking to force approval; contest ungrounded or tier-4 craft findings on record via `sdlc/procedure/lifecycle/fix-review-findings` (`sdlc/policy/code-quality`).
## Preconditions, Steps, Outputs & Recovery
- preconditions = target todo + configured workflow flavor (`workflow.yaml`); factual ledger (`instrukt todo show <slug> --json`) and runtime supply evidence.
- steps = read ledger/route under `sdlc/procedure/lifecycle/overview`; observe workers via configured runtime operations; route recovery to owning role and re-read ledger; confirm terminal handoff (`--finalize-ready`) and release (`--unclaim` -> `claim.held` false).
- outputs = record-backed progress, explicit command failures and next ownership; current independent exact-SHA review evidence before finalization.
- recovery = startup/session failure -> Agent Degradation Handling; executing worker obstruction -> When Worker Needs Help; failed git/observation/missing capability = unresolved.
