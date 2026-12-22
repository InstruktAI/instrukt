---
eval: true
description: 'When a todo''s owner has a written diagnosis or an uncertain design judgment challenged by one independent adversarial peer, and why no dispatched session invokes one.'
visibility: local
---

# Peer Invocation — Policy

## Rules

<!-- planned-change:review-by-another-provider -->
- **The continuing owner invokes an independent peer when design judgment
  matters.** The todo's continuing engineering owner (`todo-owner`)
  consults one independent adversarial peer whenever a consequential
  architectural choice is uncertain after grounding, before committing large
  implementation effort to an unproved design, or when implementation evidence
  or repeated review failures suggest the design itself is disproportionate or
  wrong.
- **Every written `diagnosis` is challenged before a fix is written.** One
  independent peer, a fresh session that took no part in the investigation,
  forms its own explanation from the reported symptom and the raw evidence
  first, and only then reads the diagnosis and tries to break it. The owner
  keeps the pen and answers each objection with evidence. Neither side's
  standing settles a disagreement; the observation that separates the two
  positions does. `sdlc/procedure/lifecycle/prepare/diagnose` carries the
  steps.
- **Prefer a peer from a different frontier model family** where available, to
  reduce correlated blind spots.
- **Dispatched sessions invoke none.** A reviewer, verifier, or other
  dispatched child puts unresolved questions into its own output and
  artifacts so the dispatching owner decides the next move.
- **Send the problem, never the answer.** For independent judgment formation
  and design challenge, send the problem, real constraints, and primary-source
  pointers — never a preferred architecture or pre-framed verdict. Let the peer
  reconstruct the smallest working extension independently before comparing
  designs; only after independent coverage do proposals meet directly.
- **Artifact review receives the artifact, never a verdict.** A reviewer
  necessarily receives the target under review, never a preferred verdict, and
  grounds independently before reconciling.
<!-- change:review-by-another-provider -->
- **The continuing owner invokes an independent peer when design judgment
  matters.** The todo's continuing engineering owner (`todo-owner`)
  consults one independent adversarial peer whenever a consequential
  architectural choice is uncertain after grounding, before committing large
  implementation effort to an unproved design, or when implementation evidence
  or repeated review failures suggest the design itself is disproportionate or
  wrong.
- **Every written `diagnosis` is challenged before a fix is written.** One
  independent peer, a fresh session that took no part in the investigation,
  forms its own explanation from the reported symptom and the raw evidence
  first, and only then reads the diagnosis and tries to break it. The owner
  keeps the pen and answers each objection with evidence. Neither side's
  standing settles a disagreement; the observation that separates the two
  positions does. `sdlc/procedure/lifecycle/prepare/diagnose` carries the
  steps.
- **The peer checks your work**, so it comes from another provider than yours
  as `general/principle/verification-independence` has it, preferably another
  frontier model.
- **Dispatched sessions invoke none.** A reviewer, verifier, or other
  dispatched child puts unresolved questions into its own output and
  artifacts so the dispatching owner decides the next move.
- **Send the problem, never the answer.** For independent judgment formation
  and design challenge, send the problem, real constraints, and primary-source
  pointers — never a preferred architecture or pre-framed verdict. Let the peer
  reconstruct the smallest working extension independently before comparing
  designs; only after independent coverage do proposals meet directly.
- **Artifact review receives the artifact, never a verdict.** A reviewer
  necessarily receives the target under review, never a preferred verdict, and
  grounds independently before reconciling.
<!-- /planned-change:review-by-another-provider -->

## Rationale

- Brownfield architecture is often falsified only when real code meets real
  callers or external contracts. Restricting peer challenge to pre-build
  paperwork leaves the owner patching a bad design instead of reconsidering it
  while change is still cheap.
- An investigator who has found an explanation reads further evidence as
  support for it, and being wrong feels the same as being right. A challenge
  that waited for the owner's doubt would miss exactly those diagnoses, so it
  is owed on every one that is written.
- A dispatched session consulting peers on its own fragments coordination and
  hides design turns from the owner.
- A peer handed a pre-baked frame grades that frame instead of independently
  challenging whether the mechanism should exist at all.
- What an agent reads shapes what it does (`general/principle/priming`), so the
  peer-challenge mandate stays focused and unbloated.

## Scope

- The todo's continuing engineering owner (`todo-owner`), through its
  brief.

## Enforcement

- An orchestrator that observes a dispatched session consulting another session
  stops it under `sdlc/procedure/orchestration`.
- The build reviewer checks that a bug's `diagnosis` carries its challenge
  (`sdlc/policy/definition-of-done-lanes`, Bug-fix review).

## Exceptions

- A human may direct any session to consult a peer on a named question; that
  direction is the session's brief for it.
