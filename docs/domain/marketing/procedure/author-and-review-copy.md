---
description: 'Draft, rewrite, and critique public surfaces in two separate passes: author from the bound reader’s chair first, then audit cold as a skeptical reader.'
visibility: internal
activation_trigger: 'Drafting, rewriting, or reviewing website pages, landing copy, showcases, or other public marketing surfaces.'
---

# Author and Review Copy — Procedure

## Required reads

- [marketing/policy/audience-split-craft](../policy/audience-split-craft.md)
- [marketing/concept/proof-and-honesty](../concept/proof-and-honesty.md)
- [general/principle/evolution](../../general/principle/evolution.md)

## Goal

Produce public copy and page structure that lands with the bound audience on
first read, separating generative authoring from critical judging so drafts
stay alive and human while finished surfaces withstand skeptical scrutiny.

## Preconditions

- The target surface is named and bound in the project's
  `project/<slug>/concept/marketing-strategy` (or its equivalent declared
  project positioning and surface map). If the project has no positioning or
  surface binding yet, run `marketing/procedure/positioning-and-strategy`
  first.
- Project-specific voice, locale, house style, and launch rules (when present
  under `docs/project/policy/`) are available alongside authoritative company
  or product facts.

## Steps

1. **Lock the surface contract before writing.** Read the project's
   `project/<slug>/concept/marketing-strategy` and any project content policy.
   Confirm four anchors for the target surface:
   - bound audience (and their assumptions, irritants, and depth);
   - primary awareness stage on arrival;
   - single job this surface owns;
   - awareness-matched next step.

   Verify every product or operational fact the surface will rely on against
   authoritative sources before drafting (`general/principle/grounding`).

2. **Pass 1 — Author in the bound reader's chair.** Put aside defect checklists
   and write from inside the bound audience's world:
   - On commercial decision-maker surfaces, open with recognition, ambition,
     and visible felt experience; sequence Desire → Proof → Reassurance; give
     each headline and short paragraph one clear thought with room to breathe;
     show concrete scenes or interactive proof where showing beats prose.
   - On operational scenes, write natural work dialogue with one clear outcome.
   - On technical evaluator surfaces, explain real architecture, boundaries,
     and trade-offs directly in plain engineering prose.
   - On legal or verification surfaces, write plain prose holding exact
     verifiable disclosures.

3. **Pass 2 — Skeptical Reader Critique (judge pass).** Step completely out of
   the author role and read the draft cold as a sharp, busy, skeptical member
   of the bound audience. Evaluate five concrete judge predicates — any failure
   is a substantive defect to rewrite before presenting or publishing:
   - **Audience fit and respect:** Does the draft respect what this reader
     already uses, knows, and assumes? Flag any minimized or caricatured
     competitor tool, any human/hygiene assumption advertised as an opening
     hook (such as ordinary language or baseline login scoping), or any
     builder-translating-down tone on a commercial surface.
   - **Pacing, desire, and breathing room:** Does the opening make the bound
     reader want to read the next line, and can scanning headings alone convey
     the full arc? Flag fact-stacked sentences cramming multiple specification
     clauses, premature reassurances placed ahead of desire, or dull
     lowest-common-denominator use cases where stronger real outcomes exist.
   - **Operational plausibility:** Does every stated or implied capability make
     literal, believable sense on first read? Flag any shorthand phrase where a
     skeptical reader would pause and ask how the system could possibly detect
     or perform what the sentence implies.
   - **Proof and source honesty:** Does every claim match verified sources and
     `marketing/concept/proof-and-honesty`? Flag invented social proof,
     unverified metrics, blurred lines between illustrations and real customer
     stories, or structural/compounding promises phrased as existing scale.
   - **Show, surface boundaries, and next step:** Does the surface stay inside
     its single declared job without duplicating sibling pages, show rather
     than lecture where the medium allows, and close with an awareness-matched
     next step?

4. **Revise and verify rendered context.** Fix every Pass 2 finding without
   re-introducing clause stacking. When editing a live web surface, inspect the
   rendered result in its real layout (headings, rhythm, visual pairing, and
   mobile/desktop pacing) rather than judging raw source text alone.

5. **Consolidate recurring lessons.** Whenever authoring or human feedback
   exposes a repeating positioning gap, new buyer objection, or missing
   differentiator, update `project/<slug>/concept/marketing-strategy` or the
   project's content policy — and propose generic craft lessons upstream into
   the `marketing` domain (`general/principle/evolution`).

## Outputs

- Revised public surface copy aligned with its bound audience, awareness stage,
  single job, and verified source facts.
- Pass 2 skeptical-reader findings resolved before presentation or release.
- Any newly surfaced positioning gaps or unresolved owner decisions routed back
  to `project/<slug>/concept/marketing-strategy` or the human owner.

## Recovery

- **Pass 1 reads stiff or overloaded with caveats:** you drafted in judge mode
  against a checklist; rewrite Pass 1 purely from the reader's ambition and
  move safeguards to the evaluation section or Pass 2.
- **Pass 2 flags an operational plausibility gap:** trace the real mechanism in
  authoritative product docs or ask the owner; rewrite the claim to reflect
  what actually happens rather than softening it with vague words.
- **Surface scope keeps colliding with another page:** stop editing prose and
  tighten the surface-to-audience binding table via
  `marketing/procedure/positioning-and-strategy`.

## Discipline

Keep Pass 1 and Pass 2 strictly separate: inhabit the bound reader's chair to
create, then judge cold as that same reader's sharpest skeptic before anything
ships.

## See Also

- [marketing/procedure/positioning-and-strategy](positioning-and-strategy.md)
- [marketing/principle/audience-perspective](../principle/audience-perspective.md)
