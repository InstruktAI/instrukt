---
description: 'Establish or revise a project’s marketing positioning, audience profiles, proof inventory, and surface-to-audience strategy.'
visibility: internal
activation_trigger: 'Establishing or revising a project’s marketing positioning, audience profiles, proof inventory, or surface-to-audience strategy.'
---

# Positioning and Strategy — Procedure

## Required reads

- [marketing/concept/positioning-and-awareness](../concept/positioning-and-awareness.md)
- [marketing/concept/proof-and-honesty](../concept/proof-and-honesty.md)
- [marketing/concept/strategy-lenses](../concept/strategy-lenses.md)
- [general/principle/evolution](../../general/principle/evolution.md)
- [general/principle/grounding](../../general/principle/grounding.md)

## Goal

Produce or update a project's concrete strategic answers — positioning, bound
audience profiles, proof inventory, and surface-to-audience map — so every
public surface is authored from settled, grounded intent rather than improvised
per page.

## Preconditions

- Grounded company or product sources are available, or the human owner is
  present to supply business, market, and audience judgment.
- This procedure owns the project extension point
  `project/<slug>/concept/marketing-strategy`: each project that authors public
  marketing surfaces records its strategic answers under that snippet (listed
  in its project index so marketing sessions load it on demand without bloating
  unrelated engineering baselines). When a project does not yet hold that fill,
  report its absence and establish it through the steps below before drafting
  copy.

## Steps

1. **Ground in real business truth.** Read the project's existing product docs,
   company knowledge, and any current `project/<slug>/concept/marketing-strategy`
   or site content (`general/principle/grounding`). Separate verified facts
   from open strategic questions only the owner can settle.

2. **Map the real audiences and buying roles.** Identify every distinct role
   that influences or verifies a decision (decision-maker, daily user,
   technical or domain confidant, legal/verification gatekeeper). For each
   bound audience, record:
   - what they already use, know, and respect today;
   - what they take for granted without needing to be told;
   - what bores them, annoys them, or triggers skepticism;
   - what genuine ambition, relief, or verification proof makes them act.

3. **Sharpen positioning against real alternatives.** Reach for a situational
   lens from `marketing/concept/strategy-lenses` only where an open question
   earns it, and answer plainly:
   - What real alternatives does the buyer use today, and what do those
     alternatives genuinely do well?
   - Where do those alternatives hit a ceiling the buyer already feels?
   - What unique combination of capabilities, craft, or underlying engine does
     this offer hold — and how does any invisible engine translate into a
     visible experience the buyer feels?

4. **Inventory actual proof and honest boundaries.** Categorize what proof the
   business truly holds today across `marketing/concept/proof-and-honesty`
   (demonstrated proof, verifiable craft, real customer evidence, honest
   illustrations, low-risk entry, structural/compounding promises) and record
   what remains pending so no surface invents social proof or overstates
   current scale.

5. **Bind every surface.** Map each page, showcase, or public channel in one
   table stating:
   - surface name and route or channel;
   - bound audience;
   - primary awareness stage on arrival;
   - single job owned by this surface;
   - awareness-matched next step.

6. **Record and evolve.** Write or update
   `project/<slug>/concept/marketing-strategy` (keeping project-specific house
   style, locale, and launch constraints in the project's content policy). When
   live buyer conversations, user objections, or review sessions reveal a new
   objection, sharper framing, or missing differentiator, consolidate the
   lesson back into `project/<slug>/concept/marketing-strategy` — and propose
   generic cross-business lessons upstream into the `marketing` domain
   (`general/principle/evolution`).

## Outputs

- A current, grounded `project/<slug>/concept/marketing-strategy` holding
  positioning, audience profiles, proof inventory, and the surface-to-audience
  binding table.
- Any unresolved business or market calls surfaced clearly to the human owner.

## Recovery

- **No `project/<slug>/concept/marketing-strategy` fill exists yet:** report
  the missing fill and run Steps 1–6 with the human owner before authoring
  commercial copy.
- **Positioning collapses into a feature list:** return to Step 3, name the
  strongest real alternative the buyer already respects, and isolate what
  actually changes in the buyer's life or business over time.
- **Two surfaces compete for the same job:** tighten the Step 5 binding table
  until every surface owns one distinct job and awareness stage.

## Discipline

Hold the boundary between domain and project: keep strategic questions and
lenses in `marketing`, and write every business-specific answer into
`project/<slug>/concept/marketing-strategy` grounded in real alternatives and
actual proof before any page is drafted.

## See Also

- [marketing/procedure/author-and-review-copy](author-and-review-copy.md)
- [marketing/policy/audience-split-craft](../policy/audience-split-craft.md)
