---
eval: true
description: How a todo's owner establishes the cause of a non-obvious bug, writes the diagnosis, and settles it against one independent peer's challenge before any fix is written.
visibility: local
---

# Bug Diagnose — Procedure

## Required reads

- [sdlc/concept/defect-evidence](../../../concept/defect-evidence.md)
- [general/concept/failure-modes](../../../../general/concept/failure-modes.md)
- [sdlc/policy/peer-invocation](../../../policy/peer-invocation.md)

## Goal

Know why a bug happens before writing anything to stop it. The todo's
continuing owner (`todo-owner`) investigates and writes the `diagnosis`, and
one independent peer challenges it. A diagnosis is **settled** once it accounts
for every reported occurrence, its challenge is recorded in it, and no objection
stands open. The fix is designed from the settled diagnosis
(`sdlc/procedure/lifecycle/work/build`).

## Preconditions

- The todo is a `bug` that has cleared its preparation-entry audit: its evidence
  holds and no other todo owns the defect
  (`sdlc/policy/todo-creation-discipline`).
- Its cause is not directly visible. A cause is directly visible when the
  failing site itself shows the wrong behavior and the reason for it, and an
  observation ties that site to the reported symptom. Such a bug needs no
  `diagnosis`: it goes straight to build, and the build reviewer judges cause
  and fix together.

## Steps

### 1. Start from the symptom

Read `input` and open the evidence it cites. Establish from the contract that
applies what the operation should have done under the observed conditions, and
what it did instead. Confirm that the current default branch still behaves this
way.

A cause or remedy named in `input` is a hypothesis. Where `input` asks for a
solution, recover the wrong behavior that prompted it. Where it carries a causal
account with evidence, open the sources and build on what they show.

Reproduce the bug where possible. A synthetic reproduction shows that a cause
can produce the symptom; state what still separates it from the occurrence.

### 2. Trace back to the origin

- **Follow the wrong value or state back to the earliest broken contract.** The
  place where the error shows is where the trace begins.
- **Separate the failure from its handling.** An operation that misses its
  expected outcome and a defect in reporting or handling that miss are different
  causes. Handling that steers execution, recovery or resulting state belongs to
  the causal chain. A cause in presentation alone holds only when evidence shows
  that the underlying outcome met its contract.
- **Account for every reported occurrence.** The same error signature can have
  different causes, so tie each occurrence to the cause, or show by evidence that
  it is a different problem. Falling outside your explanation is no such
  evidence. An occurrence that stays unexplained keeps the diagnosis unsettled.
- **Follow a shared contract to its other users.** When the origin is a contract
  that several places implement or rely on, check its producers, entry paths and
  consumers.
- **Try to prove yourself wrong.** Name the strongest other explanation and make
  the observation that separates it from yours.
- **Look for the change that broke it** in the git history when the behavior
  used to work.

### 3. Write the diagnosis

Write it with `instrukt todo artifacts write {slug} diagnosis '<content>'`, as
short as a reader who did not follow the investigation can check. Keep what was
observed apart from what is concluded, and give each observation an address that
reader can open.

- **Symptom** — expected and observed behavior, the contract that sets the
  expectation, and how far the bug was reproduced.
- **Cause** — the chain from trigger to symptom, each step with the observation
  that carries it. Name the governing design or decision record when one
  prescribes the behavior, and whether its `Failure modes` already record this
  failure. State which reported occurrences the cause explains, and the evidence
  that excludes any other.
- **Strongest rival** — the other explanation and the observation that ruled it
  out, or why no other explanation fits.
- **Affected sites** — the failing site and, for a shared contract, each
  producer, entry path and consumer, with whether the cause reaches it. A site
  elsewhere that merely has the same shape is noted as a lead (family site).
- **Unknowns** — what the evidence does not establish.

The diagnosis stops at the cause; the fix is decided after it is settled. When
the cause, or repairing the state it damaged, crosses a one-way door
(`general/principle/intelligence-boundaries`), state that in the diagnosis and
record the irreversible classification through `instrukt todo stamp`.

### 4. Have it challenged

Delegate one independent peer under `sdlc/policy/peer-invocation`, and give it
the slug, the evidence addresses and this order of work:

1. Read `input` and the raw evidence, and form an explanation of its own.
2. Read `diagnosis` and try to break it. Is the named cause the origin, or only
   where the error shows? What else explains the same observations? Which
   occurrence, site or user of a shared contract is missing?
3. Return each objection with its evidence, and for each part it could not
   break, what it checked. It holds no workspace attempt and changes no file
   and no record.

### 5. Answer and settle

Answer each objection with evidence and revise the diagnosis yourself. Where a
disagreement remains, name the observation that would settle it and obtain that
observation first. When the cause changes, the revised diagnosis is challenged
again: by the same peer, or by a fresh one when the new cause is the explanation
that peer proposed.

Record under **Challenge** in the diagnosis: the peer's session and model, each
objection, the evidence that answered it, and what changed. Once the diagnosis
is settled, continue with design and build.

## Outputs

- A settled `diagnosis` that carries its challenge, or one of the outcomes under
  Recovery.
- No fix, test or other repository change.

## Recovery

- **No cause holds, a reported occurrence stays unexplained, or a disagreement
  cannot be settled.** Record in the diagnosis what is verified, what is
  unexplained, each position that still stands, and the observation that would
  decide it. Hold or retire the todo under
  `sdlc/policy/todo-creation-discipline`. For a hold, run
  `instrukt todo stamp {slug} --diagnosis-unresolved --reason "<condition and next contribution>"`,
  which records the outcome and places the hold.
- **The reported behavior is correct.** That conclusion is a diagnosis too:
  write it and have it challenged. Once it is settled, retire the todo under
  `sdlc/policy/todo-creation-discipline`.
- **The behavior no longer occurs.** Record the change that ended it in `log`,
  and retire the todo under the same policy.
- **The cause is a gap in the process.** Settle the diagnosis as usual; the bug
  may correct that gap within its symptom and cause
  (`sdlc/policy/process-change-authority`).
- **The cause is a governing decision that has failed this way before.** The
  remedy reopens that decision (`sdlc/policy/preparation-artifact-quality`).
- **No independent peer can be started.** The diagnosis stays unsettled and the
  fix unwritten; handle the obstruction under `sdlc/procedure/orchestration`.
