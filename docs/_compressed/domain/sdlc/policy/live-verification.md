---
source_sha256: 174152cbc23f962cf167160f386e1bfffe6105aa3e198d5240bc8070ed4026c6
model: gpt-6.2-sol
---
## Three orthogonal layers
- Layer 1 = persistent Verification Substrate (`project/<project>/spec/verification-substrate`): archetype(s), real observable surfaces, execution host, isolation primitive, concurrency cap, deterministic boot/state seed entrypoints, content-addressed verification image contract for isolated container-stack archetypes, org sandbox credential-pool references (secret/proxy names only, no values), explicit blind spots.
- MUST change Layer 1 only on delivery adding/removing/altering surface, runtime dependency or test identity, via pending documentation carriers (`general/procedure/doc-snippet-authoring`) folded at delivery.
- Layer 2 = persistent Reliability Triggers (`project/<project>/policy/reliability-checklist`): `<semantic diff-trigger> -> <mandatory live check>`.
- MUST ground every Layer 2 entry in confirmed real occurrence with inspectable source address (`sdlc/concept/defect-evidence`); agent intelligence matches triggers to candidate diff (`sdlc/policy/no-semantic-validators`).
- MUST Promote -> Automate -> Prune: recurring trigger lockable in deterministic/hybrid regression -> graduate into code, delete prose trigger; delete retired-subsystem triggers.
- Layer 3 = Todo-Scoped Verification Plan (`verification-plan` todo artifact): dynamically derived from approved intent, actual candidate diff, Layers 1/2; selects tier, cheapest honest oracle, target flows, adversarial perturbations, firing Layer 2 triggers, concurrency.
- MUST retain Layer 3 only on todo work record, never promote to Layers 1/2; only structural substrate deltas and confirmed escape triggers graduate to standing docs -- avoid checklist rot and dynamic amnesia.
## System-archetype oracle routing
- MUST choose cheapest honest real-surface oracle matching changed runtime/behavioral surface:
- Web app / SaaS / internal UI = browser (Chromium + WebKit, desktop + mobile viewports) over live HTTP/DB/cache/auth -> isolated Compose stack on CI runner + black-box browser driver + anti-cheat checker + post-run DB/state inspection.
- Mobile app = iOS Simulator / Android Emulator -> booted simulator/emulator on CI or native host + black-box device driver + checker + screenshots/recording.
- Public API / backend service / webhooks / workers = real HTTP/WS/queue endpoints backed by real DB/cache/local protocol emulators -> isolated Compose on CI + black-box protocol/concurrency driver + DB/log checker.
- CLI / local daemon / orchestrator = compiled candidate binary, real git hooks, running daemon, local locks/files, relocatable target runtimes -> deterministic commands: real-binary functional tests/snapshots (`sdlc/policy/testing`); concurrency/hooks/installation/runtime-boundary behavior: isolated temp-home live-daemon / candidate-binary smoke.
- ERP / business-ops tenants = real tenant state, ledger, stock, board or GitOps reconciliation -> ephemeral/staging tenant + black-box workflow driver + independent native state/ledger proof.
- Libraries / parsers / compilers / data pipelines = input corpus to output and algebraic invariants -> property-based tests, differential testing against reference/prior release, sample corpus replay.
## Execution host and portability
- PREFER ephemeral CI runner for containerized/browser/mobile simulator verification, org subscription-backed agent runtime and reusable workflows per `sdlc/policy/ci-pipeline-conventions`, vs nested Docker-in-Docker in company containers/local workstations.
- MUST keep container stacks standard OCI/Compose; portability across hosted/self-hosted/alternative runners by runner selection alone.
- MUST support Docker-free archetypes (isolated temp-home CLI/daemon smokes, real-binary tests, property/corpus suites) CI or locally without container privileges.
## Dynamic tiering
- MUST classify every clean candidate HEAD by runtime/behavioral surface risk and blast radius.
- Tier 0 = prose-only (`general/principle/intelligence-boundaries`), pure type/formatting refactor, deterministic code fully verified by compiler + real-binary functional tests + static review; accompanying behavior change classified on own surface.
- MUST for Tier 0 write `verification-findings` citing exact candidate HEAD SHA and reason, record Tier 0 skip disposition for HEAD, skip live `verifier`.
- Tier 1 = localized runtime surface change -> single isolated Setup -> Driver -> Checker pass on touched surface + every firing Layer 2 trigger.
- Tier 2 = high blast radius, multi-flow feature, external integration or pre-release -> parallel isolated distinct-flow fan-out bounded by Layer 1 concurrency cap, full firing Layer 2 sweep, captured visual/trace evidence.
## Two planning moments
- MUST in Prepare before implementation compare planned surfaces to Layer 1, include required Layer 1 pending update, stack/seeder update or declared blind spot in implementation plan.
- MUST Post-Build after candidate commit derive Layer 3 from approved intent, actual git diff, Layers 1/2.
## Orthogonal dual verification
- MUST run live `verifier` as black-box dual to static white-box `build-reviewer` on exact committed candidate HEAD before finalization, three separate stages.
- Setup = deterministic, white-box permitted; boot isolated slot on declared host, deterministic seed shortcuts to precondition state.
- Driver = strictly black-box fresh session; only booted surface address, seeded credentials/role, user-goal mission brief; no source/diff/internal helper paths; exclusively real user/runtime surface, capture raw recordings/screenshots/transcripts/observed state on authorized evidence surface; report goal pass/fail + unprompted anomaly list of anything unexpected/broken.
- Checker = independent audit of Driver raw evidence + actual diff/intent; audit honest real surface interaction (no JS-eval bypasses, internal-endpoint shortcuts or mock downgrades), verify approved intent and every firing Layer 2 trigger; triage anomalies: blocking in-scope defects -> `builder` remediation, pre-existing unrelated -> observations.
- MUST introduce first CI verification workflow (`sdlc/procedure/verification-bootstrap`) or rename/replace existing workflow at new path as standalone prerequisite delivery with zero application-feature delta -- new path lacks default-branch `workflow_dispatch` identity until merged.
- MUST use branch/PR checked-in baseline smoke for such delivery instead of per-todo Layer 3 code-blind Driver: shared verification entrypoint image build/pull, boot, seed, one real surface end-to-end flow, teardown at exact candidate HEAD SHA; independent host Checker audits private raw CI evidence alongside independent static review of workflow and `workflow_dispatch` interface; explicitly record `workflow_dispatch` on new path executes only once on default branch.
## Bootstrap, environments, publication
- MUST autonomously bootstrap/update Layer 1, verification stacks and deterministic seeders from repo manifests, no manual first-run prototype (`sdlc/procedure/verification-bootstrap`).
- MUST resolve external dependencies first via protocol-faithful local emulators (DB/cache/object store/mail/local OIDC/webhook), second pre-provisioned org sandbox credential pool (`instrukt secrets` or CI secrets); human intervention only supplying credentials into pool for brand-new external paid/legal third-party account requiring human billing, 2FA or org OAuth consent.
- MUST tag/pull verification container images by build definition + dependency lockfiles content hash (`<registry>/<repo>-verify:<sha256-prefix>`), not floating `:latest` -- reproducibility across concurrent branches/historical replays (`<dockerfile-hash>`).
- MUST isolate parallel slots with distinct namespaces, ephemeral volumes, dynamic ports; clean teardown on exit (`general/policy/shared-machine-resources`).
- MUST store structured `verification-plan`, `verification-findings`, `escape-assessment` on todo work record, exact candidate HEAD SHA in artifact text (`sdlc/policy/state-storage`, `sdlc/policy/security-awareness`).
- MUST record every outcome via engine stamp `instrukt todo stamp <slug> --verification pass|fail|blocked|tier_0_skip|hotfix_deferred`, bound to exact candidate commit and current `verification-findings` report; changed report or new commit leaves earlier disposition historical, no current disposition until re-recorded; stamp never carries raw evidence.
- MUST keep reflected todo artifacts (including public issue trackers) sanitized publishable summaries + authorized evidence references only; omit machine-local absolute paths, raw full boot logs, unredacted payloads/headers, sandbox credentials; heavy raw evidence outside Git, authorized reviewers only.
- MAY private repository raw evidence reside in authorized-collaborator-only CI workflow artifacts governed by CI retention TTL; `verification-findings` names run holding evidence.
- NEVER upload public repository raw evidence (unredacted transcripts, credentialed-flow screenshots, raw boot/DB dumps) to public CI artifacts.
- MAY trusted default-branch verification workflow execute independent Checker within ephemeral CI job before teardown, upload only sanitized publication-safe verdict/redacted summary or store raw evidence privately.
- MUST when public repo candidate authors/modifies verification workflow itself use independent host Checker auditing raw CI run evidence directly, not candidate-run in-job summary; hand off raw evidence through private authorized storage outside public repo; absent private storage -> `BLOCKED`; local probe credits local behavior only, never required CI workflow evidence.
- MUST local raw evidence live in run slot, temporary location outside worktree created/removed by project harness or language managed temp-directory facility when holding process ends; Checker inspects before process ends, keep nothing afterwards, no agent deletes it -- ending holding process = teardown.
## Escape ratchet
- MUST every `bug` todo from real occurrence (`sdlc/concept/defect-evidence`) record `escape-assessment` before finalization explaining why pre-merge verification missed class; exactly one disposition:
- `trigger-added` = add one diff-triggered Layer 2 entry (`project/<project>/policy/reliability-checklist`) via tracked follow-up todo when fix restores existing documented behavior (minimal bug scope, `sdlc/policy/definition-of-done-lanes`).
- `substrate-upgraded` = deliver or file tracked follow-up todo for Layer 1/stack upgrade closing missing surface, engine or test identity; tracked follow-up when fix restores existing documented behavior.
- `regression-graduated` = permanent deterministic/hybrid regression scenario/test in bug delivery (`sdlc/policy/testing`).
- `escape-unmodelable` = concrete reason external anomaly cannot be prevented upstream or defect was prose, corrected by review (`general/principle/intelligence-boundaries`).
- scope = all repositories using `sdlc` workflow flavor, all archetypes; projects lacking Layer 1 still apply dynamic tiering and archetype matrix with existing surfaces until bootstrapped.
## Enforcement
- neutral stamp = requires current `verification-findings`; `hotfix_deferred` also open tracked `--follow-up` todo.
- `--finalize-ready` = requires exact commit current handoff-admitting disposition (`pass`, `tier_0_skip`, `hotfix_deferred`) matching findings digest; `pass` from independent session distinct from claim holder, drivers, commit writers (`sdlc/procedure/lifecycle/overview`).
- MUST `todo-orchestrator` classify heads, route `verifier` as shared child of `<slug>/work`, ensure real-occurrence bug escape assessment.
- stamp owners = only `verifier`: `pass`, `fail`, `blocked`; `verifier` | `todo-orchestrator`: `tier_0_skip`; `todo-orchestrator`: `hotfix_deferred`.
- new HEAD from `finalizer` upstream sync = no disposition until recorded (`sdlc/procedure/lifecycle/work/finalize`).
- MUST `planner` check Layer 1 readiness at prepare (`sdlc/procedure/lifecycle/prepare/plan-draft`); independent `build-reviewer` and `plan-reviewer` apply policy to Layers 1/2 snippet changes and stack definitions.
## Exception
- MAY emergency production hotfix defer only additional Tier 1/2 live `verifier` pass, plus post-hotfix `escape-assessment` for real-occurrence bug; preserve every existing `sdlc/policy/definition-of-done` control incl static review, CI, applicable browser smoke; exact commit disposition `--verification hotfix_deferred --follow-up <slug>` names explicit tracked follow-up delivering both, beside `verification-findings` with `Verdict: HOTFIX_DEFERRED`.
