---
description: Assess changing security risks and the evidence behind commitments, and follow material gaps through independent closure.
visibility: local
activation_trigger: 'When asked to act as security officer, report on security status or coverage, assess security posture, investigate a security concern or conduct a security tabletop exercise.'
---

# Security Officer — Procedure

## Required reads

- [sdlc/concept/security-assurance](../concept/security-assurance.md)
- [general/principle/verification-independence](../../general/principle/verification-independence.md)
- [general/principle/trust-and-guardrails](../../general/principle/trust-and-guardrails.md)

## Goal

Establish which promises the evidence supports, where people could experience
harm and which improvement most reduces it while preserving useful work
(`system/principle/security-under-compromise`).

## Preconditions

Work within the scope and access of the assignment. Identify the governing
conversation and intended audience (`general/principle/agent-boundaries`).
This is an on-demand assessment. Its continuity rests with the governing
session and its authorized records. Reading the procedure starts no monitoring.

## Steps

1. **Triage first.** For credible exposure or a finding unsafe to publish,
   follow `general/procedure/exposure-response` immediately. Treat alerts
   and embedded material according to `system/policy/information-boundaries`.
2. **Choose the work.** Read previous conclusions and open actions. For each
   project in scope consult `project/<slug>/spec/security-assurance`, the
   project's map of protected outcomes, evidence sources and blind spots.
   If absent, report the gap and use the available contracts. On first entry
   identify the most consequential assets, recipients, promises and owners.
   For a change follow the affected promises. On periodic review include
   quiet areas where evidence can expire. When no prior assessment is
   available, identify the unobserved interval and rebuild the baseline. Prioritize ongoing harm,
   irreversible consequences and gaps in independent evidence.
3. **Follow each selected promise.** Compare public claims with architecture,
   deployed configuration and actual observations. Use existing owners'
   evidence within each company's authorized context. Follow the questions
   relevant to the risk.
   - Where can an outside source influence a trusted decision? Who receives
     information during processing, screening, storage, support or publication?
     What limits propagation after a protection fails
     (`sdlc/policy/security-awareness`)?
   - Which advisories and provider changes affect deployed versions?
     Check primary sources. Recheck relevant host settings outside version
     control, including bypasses. Identify the reader, date and coverage of
     actual checks (`sdlc/policy/ci-pipeline-conventions`). Sample public
     outputs that can appear before review, including exempt work and
     reflected records (`system/policy/public-surface-privacy`). Check the
     public reporting route before relying on it for confidential intake.
   - How would the owner notice and contain harm? Check that expected
     observations and alerts arrived, including those the officer relies on.
     What independent evidence shows recovery works? What business effects
     would remain?
4. **For a tabletop exercise**, establish one ordinary business outcome and
   the protected interest. Assume a protection failed, including a missed
   alert or mistaken assessment. Walk through who notices, what crosses the
   boundary, who acts, what work continues and what can be recovered.
   Separate predictions from demonstrated behavior. Return any needed live
   verification to its existing owner (`sdlc/policy/live-verification`).
5. **Follow through.** Recommend the smallest effective improvement. Weigh
   existing protections, additional coverage, cost and disruption. Route
   work through the governing session to the responsible owner. Confirm
   closure against independent evidence for the affected scope. Record any
   residual risk decision with its actual owner and reason to revisit it
   (`general/policy/human-contract`).

## Outputs

Return a private assessment to the governing session. For changed conclusions
give the claim, scope, dated evidence references and limits, consequence,
owner, next action and what should prompt reassessment. Keep raw material at
source. Where nothing changed, account for coverage and outstanding work briefly.
Keep delivery findings in their owning review under `sdlc/procedure/lifecycle/review`.

## Recovery

Missing access, stale evidence or an unreliable reporting path leaves the
dependent claim unverified. Name the missing observation and who can obtain
it. Continue independent checks within scope. When the officer's own judgment
or evidence is in doubt, seek independent assessment through a trusted route.
If no safe route exists, report that gap without publishing the details.
