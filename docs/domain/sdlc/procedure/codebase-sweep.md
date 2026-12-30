---
description: 'Run a periodic whole-codebase drift sweep reusing the review-lane catalog, compressed repo skeleton, low-churn pattern census, and prior sweep baseline; emit single-owner briefs and doctrine-reconciliation items.'
activation_trigger: 'Running a periodic or pre-milestone whole-codebase architecture, ownership, or doctrine-drift sweep across a repository.'
visibility: local
---

# Codebase Sweep — Procedure

## Required reads

* [general/principle/grounding](../../general/principle/grounding.md)
* [sdlc/procedure/test-suite-audit](test-suite-audit.md)
* [sdlc/policy/todo-creation-discipline](../policy/todo-creation-discipline.md)

## Goal

Surface cumulative, cross-cutting drift across any adopted repository at `HEAD` that diff-scoped reviews intentionally exclude, reusing the shared review-lane catalog, the project's fixed governing-contract entry points, and an optional project focus fill without duplicating judging rules or starting an unbounded rewrite campaign.

## Preconditions

* Read access to the repository at a clean, named commit SHA (`git rev-parse --short HEAD`).
* Writable `reports/codebase-sweep/` directory in the repository for the sweep report (or explicit note if running in a read-only environment).
* All required reads above are loaded in the current session.
* Sweep mode is read-only toward code and doctrine: production code, tests, and tracked documentation stay untouched during the sweep.

### Project extension point

* `project/<slug>/spec/codebase-sweep-focus` — optional project-owned fill (listed in `docs/project/index.yaml` per `general/procedure/index-curation`) naming project-specific cross-cutting invariants, low-churn pattern-census targets, Tier 1/Tier 2 partition hints, and known exclusions beyond the fixed governing-contract entry points. When absent, report its absence and run from the fixed governing-contract entry points alone.

## Steps

1. **Pin the snapshot, load the prior baseline, and walk the project's focus points.**
   * Record the exact commit SHA being swept (`git rev-parse --short HEAD`).
   * **Load prior continuity:** Read `instrukt todo list` and the latest prior report under `reports/codebase-sweep/{YYYY-MM-DD}_{short-sha}.md` (if any). Treat the prior report's commit SHA as the high-water mark: skip findings already tracked as active todos or unchanged deferred debt, focus Tier 1 on `git diff <prior_sha>..HEAD` plus any new or changed governing contracts, and direct Tier 2 at changed packages/subtrees plus any **blind spots** left uncovered by the prior sweep.
   * **Walk fixed governing-contract entry points** per `sdlc/policy/preparation-artifact-quality`: every project policy, the project's context map and cross-cutting designs, the domain specs of bounded contexts and every feature spec/design/ADR they index, and cited published contracts. Record any missing entry point as a gap rather than assuming nothing is missing.
   * **Read the optional project extension point (`project/<slug>/spec/codebase-sweep-focus`):** Check whether the project provides `project/<slug>/spec/codebase-sweep-focus` (listed in `docs/project/index.yaml`). If present, incorporate its project-specific sweep focus points, low-churn census targets, and Tier 1/Tier 2 partition hints. If absent, explicitly report its absence in the sweep report and proceed cleanly using the fixed governing-contract entry points alone.
2. **Build the bird's-eye topology before fanning out.**
   * Generate a compressed whole-repo manifest and public-signature skeleton (workspace/package manifests and compressed source signatures) so the sweep orchestrator can hold the full dependency DAG, composition-root wiring, and module boundaries in view at once.
   * Run a low-churn pattern census across the repository for repetition spread thinly across untouched files (stale schema/version literals, duplicated test or CLI glue, cross-package private path imports, legacy migration branches eligible for baseline pruning, plus any project-specific targets named in `codebase-sweep-focus`).
3. **Configure sweep-mode lanes from the shared catalog.**
   * Start from `sdlc/policy/definition-of-done-lanes` plus the project's governing contracts and optional `codebase-sweep-focus` fill from Step 1.
   * Drop diff-only checks (`scope`, `simplify` and the diff-specific parts of `doc-hygiene`). Suspend the unchanged-behavior exclusion in `sdlc/procedure/lifecycle/review` so pre-existing drift is admissible.
   * In Tier 1 apply the shared documentation check on how instructions reach readers. Walk existing activation cues and their callers, starting with overlapping cues, work already assigned by another route and rules needed outside the procedure. Check for missing routes too. Record any positions or entry points left unchecked as blind spots.
   * Partition execution into two tiers instead of a single diff-level fan-out:
     * **Tier 1 — Global cross-cutting lanes** (evaluated once against the whole-repo skeleton and manifests): `ownership`, `paradigm` (including `sdlc/policy/state-storage` persistence gates and `sdlc/policy/backward-compatibility-hygiene`), `intelligence-boundaries`, and project-specific architecture/freedom invariants.
     * **Tier 2 — Partitioned subtree lanes** (delegated per package, module, crate, or test subtree where the surface exceeds one reviewer's attention, prioritizing subtrees changed since `<prior_sha>` and prior blind spots): `principles`, `errors` and `logging`, `security`, and `tests` (delegated to `sdlc/procedure/test-suite-audit`).
4. **Apply the finding validity contract and classify every output.**
   * Hold every finding to the four validity conditions in `sdlc/procedure/lifecycle/review` (cited clause, applicability, substrate-observed contradiction, non-prescriptive closure) and separate **verified findings** from **investigation leads**.
   * Classify every verified finding into one of three buckets:
     * **Code drift** — concrete violation of an unambiguous governing contract; group into single-owner refactoring briefs scoped to one bounded context.
     * **Doctrine or exception reconciliation** — a gap in how guidance reaches a reader, competing instructions, or a disagreement between the codebase and doctrine. Name the responsible source and the evidence needed to resolve it.
     * **Accepted or deferred debt** — known, bounded debt already documented or explicitly deferred (e.g., waiting on fleet compatibility before pruning a legacy migration), recorded so subsequent sweeps do not re-file it.
5. **Write the baseline report, emit actionable handoffs, and stop.**
   * Apply `system/policy/public-surface-privacy` before recording findings,
     leads or briefs. Route sensitive discoveries via
     `general/procedure/exposure-response`. Retain a safe reference or mark
     the affected scope unresolved when a reference would expose it. Exclude
     unresolved scope from verified-clean claims.
   * Write the durable sweep report to `reports/codebase-sweep/{YYYY-MM-DD}_{short-sha}.md` recording Snapshot & Prior Baseline, Project Focus Fill Used (or Absence), Verified-Clean Invariants, Findings (Code Drift / Doctrine Reconciliation / Deferred Debt), Investigation Leads and Uncovered Blind Spots in both tiers. Carry unchecked entry points into the next sweep, including positions an earlier baseline never examined.
   * Format each new code-drift cluster as a self-contained, single-owner brief ready for `instrukt todo create` (under `sdlc/policy/todo-creation-discipline`) or single-module interface redesign via `sdlc/procedure/deepening-discovery`.
   * Stop with production code, tests, and tracked documentation untouched.

## Outputs

* One durable baseline report at `reports/codebase-sweep/{YYYY-MM-DD}_{short-sha}.md` anchoring the next incremental sweep.
* Three explicit handoff lists: single-owner **Code Drift** briefs, **Doctrine / Exception Reconciliation** decisions, and **Accepted / Deferred Debt** entries (plus any uncovered Tier 2 blind spots).

## Recovery

* If the repository is too large for a single Tier 2 pass, partition Tier 2 by package/module/crate or test subtree across sequential passes anchored to the same commit SHA and record uncovered subtrees explicitly under Uncovered Blind Spots in the report rather than reporting a clean sweep.
* If a finding depends on an unrecorded human decision or ambiguous policy boundary, route it to **Doctrine / Exception Reconciliation** instead of fabricating a code-drift brief.
* If a declared `project/<slug>/spec/codebase-sweep-focus` fill is unreadable or stale relative to the repository structure, record that gap in the report and continue from the fixed governing-contract entry points.

## See Also

* [sdlc/procedure/deepening-discovery](deepening-discovery.md)
* [sdlc/procedure/blast-radius-discovery](blast-radius-discovery.md)
* [sdlc/procedure/project-analysis](project-analysis.md)
* [general/procedure/index-curation](../../general/procedure/index-curation.md)
* [sdlc/policy/substrate-anchoring](../policy/substrate-anchoring.md)
* [sdlc/policy/state-storage](../policy/state-storage.md)
* [sdlc/policy/process-change-authority](../policy/process-change-authority.md)
