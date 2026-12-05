---
source_sha256: 8d9d6f0ea2b24747a769c5490d5ee4effca02b7b1152f5dc7af1e45a5155ee44
model: gpt-6.2-sol
---
- integration = reviewed branch-local change -> safe system truth under high-volume concurrent delivery.
- inputs = reviewed approved change(s), current mainline, queued/recently landed concurrent changes.
- outputs = ordered landing decision, integrated mainline change, post-integration system state.
- MUST require isolated approval but NEVER equate it with landing readiness -- concurrency.
- MUST own system-level convergence, explicit sequencing and cutover safety, absorb high-volume delivery friction.
- MAY later strengthen lead/support split; MUST explicitly represent system outcome and sequencing now.
## Readiness check
- MUST admit only locally valid reviewed changes with branch-local quality gates satisfied.
- automation = queue/branch state, mechanical readiness evidence; AI evaluates mechanical/operational readiness; human enters timing | risk acceptance requiring explicit judgment.
## Queue and compatibility check
- MUST evaluate in concurrent context: overlap, dependency, ordering sensitivity, shared surfaces, timing against mainline, system risk even among locally valid changes.
- automation = overlap/dependency signals, recent landing context, computable delivery facts; AI surfaces compatibility/order concerns; human enters product, organizational | release trade-offs from overlap.
## Sequencing and cutover
- MUST decide explicitly whether land now, reorder, batch | require revalidation; cutover = controlled system convergence, not merge button.
- automation = candidate sequences, cutover evidence, mechanical revalidation where possible; AI may drive sequencing/cutover; human enters product, release | risk implications.
- exit = deliberate landing decision, not just technically possible merge.
## Post-integration verification
- MUST verify actual landed system coherence, not just pre-landing checks.
- automation = post-landing checks, scope evidence, mechanical confirmation; AI verifies against explicit checks; human enters product | operational questions from post-landing behavior.
- failure modes = unsafe/conflicting landing order despite branch approval, local readiness over system absorbability, late concurrency conflicts invalidating reviewed work, mainline instability from order rather than quality, merge-after-approval losing concurrency management.
