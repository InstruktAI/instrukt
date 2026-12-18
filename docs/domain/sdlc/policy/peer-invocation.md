---
eval: true
description: 'How the todo orchestrator takes a design judgment still uncertain after grounding to one adversarial peer, and why no dispatched session invokes one.'
visibility: local
---

# Peer Invocation — Policy

## Rules

- **The continuing owner invokes an independent peer when design judgment
  matters.** The todo's continuing engineering owner (`todo-orchestrator`)
  consults one independent adversarial peer whenever a consequential
  architectural choice is uncertain after grounding, before committing large
  implementation effort to an unproved design, or when implementation evidence
  or repeated review failures suggest the design itself is disproportionate or
  wrong. Prefer a different frontier model family where available to reduce
  correlated blind spots.
- **Dispatched sessions invoke none.** A reviewer, verifier, diagnoser, or
  other dispatched child puts unresolved questions into its own output and
  artifacts so the dispatching owner decides the next move.
- **Send the problem, never the answer.** For independent judgment formation
  and design challenge, send the problem, real constraints, and primary-source
  pointers — never a preferred architecture or pre-framed verdict. Let the peer
  reconstruct the smallest working extension independently before comparing
  designs; only after independent coverage do proposals meet directly.
- **Artifact review receives the artifact, never a verdict.** A reviewer
  necessarily receives the target under review, never a preferred verdict, and
  grounds independently before reconciling.

## Rationale

- Brownfield architecture is often falsified only when real code meets real
  callers or external contracts. Restricting peer challenge to pre-build
  paperwork leaves the owner patching a bad design instead of reconsidering it
  while change is still cheap.
- A dispatched session consulting peers on its own fragments coordination and
  hides design turns from the owner.
- A peer handed a pre-baked frame grades that frame instead of independently
  challenging whether the mechanism should exist at all.
- What an agent reads shapes what it does (`general/principle/priming`), so the
  peer-challenge mandate stays focused and unbloated.

## Scope

- The todo's continuing engineering owner (`todo-orchestrator`), through its
  brief.

## Enforcement

- An orchestrator that observes a dispatched session consulting another session
  stops it under `sdlc/procedure/orchestration`.

## Exceptions

- A human may direct any session to consult a peer on a named question; that
  direction is the session's brief for it.
