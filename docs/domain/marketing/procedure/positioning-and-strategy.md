---
description: 'Establish or revise a project’s marketing positioning, ranked differentiator, audience profiles, proof inventory, voice brief, and surface-to-audience strategy.'
visibility: internal
activation_trigger: 'Establishing or revising a project’s marketing positioning, audience profiles, proof inventory, voice brief, or surface-to-audience strategy.'
---

# Positioning and Strategy — Procedure

## Required reads

- [marketing/concept/positioning-and-awareness](../concept/positioning-and-awareness.md)
- [marketing/concept/proof-and-honesty](../concept/proof-and-honesty.md)
- [marketing/concept/voice-and-style](../concept/voice-and-style.md)
- [general/principle/grounding](../../general/principle/grounding.md)
- [general/principle/evolution](../../general/principle/evolution.md)

## Goal

Establish a project's concrete strategic answers — grounded positioning,
ranked primary differentiator, bound audience profiles, evidence inventory,
voice brief, and surface-to-audience bindings — so every public surface is
authored from settled intent rather than improvised per page.

## Preconditions

- Grounded company or product sources are available, or the human owner is
  present to supply business, market, audience, and voice judgment.
- This procedure owns the project extension point
  `project/<slug>/concept/marketing-strategy` (listed in the project's index so
  marketing work loads it on demand without bloating engineering baselines).
  When a project does not yet hold `project/<slug>/concept/marketing-strategy`
  (or omits its voice brief or target surface binding), report the gap and run
  the relevant steps below before drafting commercial copy, incorporating any
  existing surface map or positioning notes already in the project rather than
  leaving competing copies.

## Steps

1. **Ground in real business truth.** Read the project's existing product docs,
   company knowledge, site content, and any current
   `project/<slug>/concept/marketing-strategy` (`general/principle/grounding`).
   Separate verified facts and settled strategic choices from open questions
   only the owner can settle.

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

4. **Rank what deserves to be said first.** Inventory the offer's distinctive
   advantages, then make the editorial selection explicitly for each primary
   audience:
   - identify the change this audience most wants for themselves;
   - select the strongest credible example that makes that change imaginable;
   - choose which distinctive advantage organizes the primary proposition and
     what evidence supports it;
   - assign the remaining valuable advantages to their appropriate secondary
     surfaces so opening copy has explicit permission to stay focused.

5. **Inventory actual evidence and honest boundaries.** Map what evidence the
   business truly holds today across the evidence types in
   `marketing/concept/proof-and-honesty`, naming which claims each evidence
   type can support and what evidence remains pending so no surface invents
   social proof or overstates present scale.

6. **Establish the voice brief with the owner.** Present the concrete
   voice-anchoring options from `marketing/concept/voice-and-style` so the
   human owner can choose how the business sounds:
   - point to an existing body of work (their own writing/speech or external
     authors, publications, or brands whose cadence fits);
   - choose one starter flavor or a weighted blend when no reference work is
     ready; or
   - combine both, then lock the voice with three to five concrete
     `"Not this → This"` calibration pairs written in the project's domain plus
     how the voice modulates across bound audiences.

7. **Bind every surface and hand off consolidation.** Map each page, showcase,
   or public channel in one table stating:
   - surface name and route or channel;
   - bound audience;
   - primary awareness stage on arrival;
   - single job owned by this surface;
   - awareness-matched next step;
   - any settled wording or structural decisions that remain fixed.

   Produce the complete strategic specification for
   `project/<slug>/concept/marketing-strategy` and route authorized persistence
   (along with any generic cross-business lessons proposed upstream into
   `marketing`) through the repository's documentation-authoring workflow
   (`general/principle/evolution`).

## Outputs

- A complete, grounded strategic specification ready to record in
  `project/<slug>/concept/marketing-strategy` (positioning, grounded
  alternative analysis, ranked lead differentiator and examples, audience
  profiles, evidence inventory, voice brief with calibration pairs, and
  surface-to-audience binding table).
- Any unresolved business, market, or voice calls surfaced clearly to the human
  owner.

## Recovery

- **`project/<slug>/concept/marketing-strategy` is missing (or lacks a voice
  brief):** report the gap and run the missing steps with the human owner
  before drafting commercial copy, consolidating any older scattered surface
  map into it.
- **Positioning collapses into a feature list:** return to Steps 3–4, ground
  the strongest respected alternative, and choose the one organizing advantage
  and strongest example that make the desired change imaginable.
- **Voice description collapses into vague adjectives:** return to Step 6 and
  replace abstract labels with a concrete body-of-work reference, a starter
  flavor blend, and domain-specific `"Not this → This"` calibration pairs.
- **Two surfaces compete for the same job:** tighten the Step 7 binding table
  until every surface owns one distinct job and awareness stage.

## Discipline

Hold the domain-to-project boundary: keep strategic questions and voice options
in `marketing`, ground real alternatives before claiming contrast, rank what
earns the opening, anchor a concrete voice brief with the owner, and record
business-specific answers in `project/<slug>/concept/marketing-strategy`.

## See Also

- [marketing/concept/strategy-lenses](../concept/strategy-lenses.md)
- [marketing/procedure/author-copy](author-copy.md)
- [marketing/procedure/critique-copy](critique-copy.md)
