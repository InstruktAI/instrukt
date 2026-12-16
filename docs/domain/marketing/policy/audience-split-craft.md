---
description: 'Audience-split craft rules for public surfaces: surface binding, voice fidelity, editorial selection, pacing, incumbent respect, invisible-engine framing, and operational plausibility.'
visibility: internal
---

# Audience-Split Craft — Policy

## Required reads

- [marketing/principle/audience-perspective](../principle/audience-perspective.md)
- [marketing/concept/positioning-and-awareness](../concept/positioning-and-awareness.md)
- [general/principle/grounding](../../general/principle/grounding.md)

## Rules

### Surface binding and continuity

- **Bind every surface before authoring.** Read the surface's bound audience,
  primary awareness stage, single job, and conversion next step from
  `project/<slug>/concept/marketing-strategy` before drafting or editing any
  public surface, and stay inside that single job rather than duplicating
  sibling pages.
- **Preserve settled choices unless asked to reopen them.** Distinguish
  refining expression from changing settled positioning, page structure, or
  approved copy recorded in project strategy or the active conversation.
- **Hold the project's declared voice brief.** Follow the voice anchor,
  per-audience modulation, and `"Not this → This"` calibration pairs recorded
  in `project/<slug>/concept/marketing-strategy`
  (`marketing/concept/voice-and-style`), borrowing craft and cadence rather
  than imitating slogans or sliding into generic business prose.

### Commercial decision-maker surfaces

- **Lead with the highest-leverage outcome and strongest credible example.**
  Open heroes, chapters, and value statements in a concrete moment the
  decision-maker recognises and wants for themselves, selecting the strongest
  credible example that makes that change imaginable rather than a dull
  clerical floor. Leave secondary strengths for the surfaces that own them.
- **Let awareness stage and job govern pacing.** On orienting commercial
  surfaces, sequence Desire → Proof → Reassurance by default: earn attention
  and imagination first, substantiate with concrete scenes or proof, and place
  safeguards, access rules, approval steps, and exit terms where evaluation
  doubt naturally arises. On purchase-ready, safety-sensitive, or direct-action
  surfaces (such as contact or onboarding pages), provide immediate reassurance
  or action instead of an orienting hook.
- **Keep human defaults and baseline hygiene out of opening hooks.** Leave
  everyday human expectations and baseline hygiene (such as communicating in
  ordinary language or routine login scoping) for evaluation sections; readers
  already assume them, and foregrounding them signals builder perspective.
- **Give each beat room to breathe.** Express one sharp idea per headline,
  card, or short paragraph instead of fact-stacking multiple specification
  clauses into one sentence, which exhausts attention before conviction forms.
- **Ground comparisons and respect what the reader already uses.** When
  contrasting with an existing tool, provider, or habit, verify the strongest
  relevant alternative against current authoritative evidence
  (`general/principle/grounding`), distinguish what it demonstrably provides,
  what the buyer actually experiences in their setup, and what this offer
  demonstrably adds, and omit contrast on any dimension where none is
  defensible. Shrinking familiar tools into caricatures destroys trust.
- **Lead invisible engines with visible experience.** When a deep internal
  engine powers a primary advantage, open with the observable difference the
  buyer notices over real use, then explain the engine behind it plainly in the
  reader's vocabulary.

### Operational and daily-user scenes

- **Make scenarios recognisably lived.** Write showcases, dialogues, and
  day-in-the-life examples in natural professional speech grounded in real
  working conditions, giving each scene one clear operational outcome.

### Technical and domain evaluator surfaces

- **Drop sales pacing and speak directly.** On architecture, security, and
  deep-dive surfaces bound to technical or specialist evaluators, state how the
  system works, its boundaries, trade-offs, and failure modes in clear, plain
  language. Translating engineering detail clearly belongs here, where
  mechanism is what the reader came to verify.

### Legal and verification surfaces

- **Pair plain language with verifiable precision.** Write privacy, terms, and
  external-review disclosures so ordinary readers understand what happens while
  retaining exact technical and legal facts required for compliance or
  verification.

### Show before tell and awareness-matched next steps

- **Show where showing beats explaining.** Prefer concrete scenes, live
  previews, diagrams, or visual reveals over abstract prose claims whenever the
  medium supports them.
- **Match calls to action to awareness.** Offer an exploratory next step where
  the reader is still orienting, and a direct, low-friction conversation or
  sign-up step once proof and control are established.

### Grounding and operational plausibility

- **Ground every claim in verified sources.** Confirm business facts, product
  capabilities, and limits against authoritative project and company sources
  before publication (`general/principle/grounding`), resolving unsupported
  claims with the owner. Commercial and narrative sections may draft top-down
  from the verified buyer outcomes and credible examples recorded in
  `project/<slug>/concept/marketing-strategy`, verifying any newly introduced
  or implied capability before presentation or publication; technical, legal,
  and competitive-comparison surfaces verify against their governing sources
  ahead of drafting.
- **Pass the operational plausibility read.** State what the system actually
  triggers, detects, or performs so every claimed capability holds up to a
  skeptical reader on first read; replace any compressed shorthand that implies
  an automated trigger or capability the system does not perform with the real
  mechanism.
- **Use concrete facts over filler.** Prefer specific, observable outcomes and
  natural human prose over generic booster adjectives, vague abstractions, or
  formulaic pitch phrasing that could describe unrelated offers.

## Rationale

Different readers arrive at a website with incompatible questions: blending
commercial persuasion, engineering translation, and compliance precision on one
surface dilutes every audience at once. Splitting craft by bound audience
protects buyer attention, technical credibility, and factual truthfulness
simultaneously.

## Scope

All public-facing marketing copy, landing pages, showcases, technical
evaluator pages, legal disclosures, and structured content authored under the
`marketing` domain.

## Enforcement

Authors apply these standards in `marketing/procedure/author-copy`;
skeptical-reader judges and independent reviewers enforce them in
`marketing/procedure/critique-copy` against `project/<slug>/concept/marketing-strategy`
and authoritative sources.

## Exceptions

None.

## See Also

- [marketing/concept/proof-and-honesty](../concept/proof-and-honesty.md)
- [marketing/concept/voice-and-style](../concept/voice-and-style.md)
- [marketing/procedure/author-copy](../procedure/author-copy.md)
- [marketing/procedure/critique-copy](../procedure/critique-copy.md)
