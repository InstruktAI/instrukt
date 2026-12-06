---
source_sha256: cbfbb6058a9d0d6a3a39b0f770e8fc33785b99a468a1d9c48150ac2d8cfb25c4
model: gpt-6.2-sol
---
- lifecycle = machine-independent phase boundaries, artifact authority, role lenses and automation/judgment split; autonomy with rigor.
- inputs = problem impulse, context, existing artifacts, current codebase/system reality, computed supporting context; outputs = aligned artifacts, implemented change, reviewed integrated system change.
- MUST derive downstream work from upstream artifact authority, never reinvent; keep PRD intent and feature-spec acceptance scenarios in same hot scope -- prevents cold/late acceptance drift.
- MUST derive `implementation-plan` from PRD intent, optional architecture and in-scope feature-spec scenarios -- no independent reinterpretation.
- MUST automate computable facts aggressively; use structural context where available, never as judgment substitute -- judgment focuses on interpretation, trade-offs, decisions; absent/ignored context leads to grep-driven planning, duplication, zombie code and hidden impact.
- MUST involve humans at explicit judgment touchpoints, not hidden process breaks; AI does most artifact/code work inside explicit artifact and process boundaries.
## Prepare
- MUST use persistent pair for discovery, surface hidden assumptions, converge PRD intent and obtain human PRD approval before derived artifacts; keep acceptance close to intent while hot.
- outputs = `prd`, optional `architecture`, `implementation-plan`; turn-based writer/reviewer accountability per artifact.
## Work
- MUST build against full authoritative artifact chain -> review intent, acceptance, execution and quality -> fix -> review again -> repeat until approved -- revalidate every fix, never assume patches safe.
## Integration
- MUST consider queue context and overlap before landing; explicitly sequence, validate cutover safety and post-landing system coherence -- concurrency-safe system convergence, not merely merge after approval.
## Shared lenses
- `A` = intent, scope, meaning, outcome fidelity; `B` = rigor, precision, structure, execution realism.
- MUST map authoritative lenses to capable workers by configuration, never derive lens from worker selection.
- `discovery` = both lenses explore freely as pair, no writer/reviewer roles until artifact production.
- turn-based assignment = `prd`: A writes, human reviews; `architecture`: A writes, B reviews; `implementation-plan`: B writes, A reviews; `build`: B writes; `review`: A reviews; `fix`: B writes.
- MUST integrate with both lenses active simultaneously, neither writes alone: A guards intended system behavior, B sequencing/cutover mechanics -- decision requires both.
- MUST preserve explicit artifact authority, review/approval boundaries, pair discovery, turn-based other-lens review and computed supporting facts.
- MUST continuously focus on correctness, security, maintainability, performance, observability, operability, simplicity, integration fit, product fidelity -- not isolated later phases.
