---
description: 'Establish or revise a project’s marketing positioning, top-down commercial essence, audience profiles, proof inventory, voice brief, and per-section surface strategy.'
visibility: internal
activation_trigger: 'Establishing or revising a project’s marketing positioning, audience profiles, proof inventory, voice brief, or surface-to-audience strategy — including before building a new website or public-facing product.'
---

# Positioning and Strategy — Procedure

## Required reads

- [marketing/concept/positioning-and-awareness](../concept/positioning-and-awareness.md)
- [marketing/concept/proof-and-honesty](../concept/proof-and-honesty.md)
- [marketing/concept/voice-and-style](../concept/voice-and-style.md)
- [general/principle/grounding](../../general/principle/grounding.md)
- [general/principle/evolution](../../general/principle/evolution.md)

## Goal

Establish a project's concrete strategic answers — top-down commercial essence,
grounded positioning, ranked primary differentiator, bound audience profiles,
evidence inventory, voice brief, and per-section surface bindings — so every
public surface is authored and critiqued against one shared positive bar rather
than improvised per page.

## Preconditions

- Grounded company or product sources are available, or the human owner is
  present to supply business, market, audience, and voice judgment.
- Iterative discovery, competitive research, and evolving decisions follow
  `general/procedure/living-workspace` for workspace discovery, scope,
  continuity, and selective extraction; the workspace holds non-authoritative
  working material until settled answers are extracted into canonical
  documentation.
- This procedure owns the project extension point
  `project/<slug>/concept/marketing-strategy` (listed in the project's index so
  marketing work loads it on demand without bloating engineering baselines).
  When a project does not yet hold `project/<slug>/concept/marketing-strategy`
  (or omits its voice brief or target surface binding), report the gap and run
  the relevant steps below before drafting commercial copy, incorporating any
  existing surface map or positioning notes already in the project rather than
  leaving competing copies.

## Steps

1. **Ground in real business truth and join the living workspace.** Follow
   `general/procedure/living-workspace` to find and join any existing workspace
   for this subject (or open one in the scope the subject and admitted access
   call for). Read the project's existing product docs, company knowledge, site
   content, and any current `project/<slug>/concept/marketing-strategy`
   (`general/principle/grounding`). Separate verified facts and settled
   strategic choices from open questions only the owner can settle.

2. **Map the real audiences and buying roles.** Identify every distinct role
   that influences or verifies a decision (decision-maker, daily user,
   technical or domain confidant, verifier/gatekeeper). For each bound
   audience, establish:
   - what they already use, know, and respect today;
   - what they take for granted without needing to be told;
   - what bores them, annoys them, or triggers skepticism;
   - what genuine ambition, relief, or verification proof makes them act.

3. **Ground competitive alternatives before claiming contrast.** Identify the
   strongest real alternatives the buyer uses today and verify their current
   capabilities against authoritative evidence (`general/principle/grounding`),
   accounting for how the buyer configures or uses them. For each relevant
   dimension, distinguish:
   - what the alternative demonstrably provides;
   - what the buyer actually experiences in their current setup;
   - what this offer demonstrably adds.

   Explicitly record when no defensible contrast exists on a dimension so
   downstream copy never manufactures one. Consult `marketing/concept/strategy-lenses`
   only when an open strategic question calls for a specific framing cue.

4. **Distill the top-down commercial essence and rank what earns the opening.**
   For each primary audience, distill one to five plain, action-first buyer
   outcomes — what the customer actually gets and feels — and place this
   top-down commercial essence at the top of the strategy. Then make the
   editorial selection explicitly:
   - identify the change this audience most wants for themselves;
   - select the strongest credible example that makes that change imaginable;
   - choose which distinctive advantage organizes the primary proposition and
     what evidence supports it;
   - assign remaining valuable advantages to their owning secondary surfaces so
     opening copy stays focused.

5. **Inventory actual evidence and honest boundaries.** Map what evidence the
   business truly holds today across the evidence types in
   `marketing/concept/proof-and-honesty`, naming which claims each evidence
   type can support and what evidence remains pending so no surface invents
   social proof or overstates present scale.

6. **Establish the voice brief with the owner.** Present the concrete
   voice-anchoring options from `marketing/concept/voice-and-style` so the
   human owner can choose how the business sounds:
   - point to an existing body of work (their own finished writing or external
     authors, publications, or brands whose cadence fits);
   - choose one starter flavor or a weighted blend when no reference work is
     ready; or
   - combine both, then lock the voice with three to five sample passages of
     the wanted voice in the project's domain (the owner's own finished writing or
     writing its author gave the business) plus how the voice modulates
     across bound audiences, and record each reference writer by name with
     where to read them.

7. **Bind every surface and multi-job section, then extract settled answers.**
   Map each page, showcase, or public channel — and each distinct section on a
   multi-job page such as a homepage or offer page — stating positively:
   - surface name and route or channel (and section identifier where a page
     spans multiple rhetorical jobs);
   - bound audience and active voice register;
   - primary awareness stage on arrival;
   - single positive job owned by this surface or section;
   - verification mode from `marketing/concept/positioning-and-awareness` plus
     the authoritative truth sources governing the promises made in that
     section;
   - awareness-matched next step;
   - any settled wording or structural decisions that remain fixed.

   Keep evolving exploration, research notes, and open questions in the living
   workspace, and selectively extract the settled strategic contract into
   `project/<slug>/concept/marketing-strategy` (routing authorized persistence
   and any generic cross-business lessons proposed upstream into `marketing`
   through the repository's documentation-authoring workflow,
   `general/principle/evolution`).

## Outputs

- Current exploration, research, and open questions maintained in the subject's
  living workspace.
- A settled, grounded strategic specification ready to extract into
  `project/<slug>/concept/marketing-strategy` (top-down commercial essence,
  bound audience profiles, grounded alternative analysis, ranked lead
  differentiator and examples, evidence inventory, voice brief with sample
  passages, and per-surface / per-section binding table with verification modes
  and governing sources).
- Any unresolved business, market, or voice calls surfaced clearly to the human
  owner.

## Recovery

- **`project/<slug>/concept/marketing-strategy` is missing (or lacks a voice
  brief or section bindings):** report the gap and run the missing steps with
  the human owner before drafting commercial copy, consolidating any older
  scattered surface map into it.
- **Positioning collapses into a feature list:** return to Steps 3–4, write the
  top-down commercial essence in pure buyer outcomes, ground the strongest
  respected alternative, and choose the one organizing advantage and strongest
  example that make the desired change imaginable.
- **Voice description collapses into vague adjectives:** return to Step 6 and
  replace abstract labels with the owner's own recorded words, named reference
  writers to read at their source, and sample passages of the wanted voice.
- **Two surfaces or sections compete for the same job:** tighten the Step 7
  binding table until each owns one distinct positive job, awareness stage, and
  verification mode.

## Discipline

Hold the domain-to-project boundary: keep strategic questions, verification
modes, and voice options in `marketing`; keep iterative discovery in a living
workspace under `general/procedure/living-workspace`; state every section
binding in clear positive focus (`general/principle/priming`); and extract
settled answers into `project/<slug>/concept/marketing-strategy`.

## See Also

- [marketing/concept/strategy-lenses](../concept/strategy-lenses.md)
- [marketing/procedure/author-copy](author-copy.md)
- [marketing/procedure/critique-copy](critique-copy.md)
