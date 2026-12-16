---
source_sha256: da8bcea649c74aedcc1462cbd5b5393a07af3fd9db9949b58af551ee36459739
model: claude-fable-5-2
---
- work = realize prepare artifacts in iterative build-review-fix loops.
- inputs = `prd`, optional `architecture`, in-scope feature-spec scenarios, `implementation-plan`, computed supporting context/evidence where automation can provide.
- outputs = implemented change, review findings, approved change ready for integration.
- MUST consume full prepare chain, not single artifact; review local correctness and upstream fidelity; fixes = new work requiring re-review.
- automation = evidence/check support, NEVER replaces build/review/fix judgment; iterative by default, not one pass.
- MUST `builder` consume prepare artifacts in build/remediation, NEVER rewrite them to pass finding; resolve in code | kick back wrong intent/plan to `todo-orchestrator`, which makes PRD edits itself and routes plan edits to `planner` on same `<slug>/work` worktree.
## Build
- `B` leads implementation, `A` supports preserving intended outcome/user value.
- MUST constrain execution by `prd + optional architecture + feature-spec scenarios + implementation-plan`.
- automation = structural context, impact clues, available mechanical checks, diffable evidence, test execution and other computable support.
- AI performs most implementation; human enters nondelegable trade-offs, risk | domain meaning.
- exit = coherent realized change against full chain, not local convenience.
## Review
- `A` leads, `B` supports technical rigor, edge handling, structural correctness.
- MUST validate right thing built correctly against intent, acceptance, execution, quality together.
- automation = diffs, failing/passing evidence, computed scope, factual inputs where available.
- AI can perform most review; human enters acceptance, risk | product meaning requiring explicit judgment.
- exit = explicit findings sufficient to approve | send back for targeted rework.
## Fix and re-review
- `B` leads fixes; `A` supports then leads re-review.
- MUST resolve findings within same authority chain and revalidate actual resolved change every loop.
- automation = rerun evidence, changed-scope evidence, mechanical support confirming fix.
- AI performs most fixes; human enters deeper mismatch in intent, acceptance | allowable trade-offs.
- exit = approval only, not builder's subjective completion.
- failure modes = optimize only passing specs or task checkoff, local review missing intent drift, narrow patches causing misalignment/churn, one-pass approval instead of convergence.
