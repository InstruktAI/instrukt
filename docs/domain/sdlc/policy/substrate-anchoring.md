---
eval: true
description: Before new construction, identify the existing module whose contract covers the work or record grounded absence; the defect is the undeclared parallel, built in ignorance of what exists.
---

# Substrate Anchoring — Policy

## Rules

- **Anchor the outcome before choosing parts.** Before choosing a mechanism,
  name how this system already achieves the same kind of outcome for a
  comparable case: the path a sibling capability, tool, or flow already takes.
  That path is the starting candidate. Assess it alongside established solutions
  under `general/principle/grounding`, against the actual outcome, ownership,
  constraints and operating cost. Local precedent and external popularity decide
  nothing by themselves. Reuse the fitting capability; a departure names the
  concrete mismatch and why adapting, adopting or replacing resolves it.
- **Adopt established off-the-shelf libraries for external protocols and
  infrastructure.** For an external protocol, API client, auth/OAuth flow, or
  retry/backoff mechanism — and for general-purpose machinery an established
  library already provides, such as parsing, encoding, scheduling, schema
  generation, migrations and storage formats — adopt a maintained
  off-the-shelf SDK or library
  unless a grounded ADR (`general/policy/adr-discipline`) proves a concrete gap
  that adopting or bridging the library cannot satisfy. A dependency already in
  the lockfile is adopted before anything is built beside it. Serving the
  provider side of a protocol — an identity provider, authorization server or
  object store — is new infrastructure that the approved intent names
  explicitly; a criterion that a client of such a service satisfies never
  warrants building the service. Delivery, retry, and deduplication across
  external boundaries belong to the adopted SDK, CLI, or message broker rather
  than custom local outboxes, delivery queues, or pre-effect intent stores
  (`sdlc/policy/state-storage`). For an externally
  defined data or markup grammar or format, use a conforming implementation
  unless the change declares an explicit project-owned subset and refuses all
  inputs outside it (or carries a grounded ADR for a full-grammar divergence).
  Pre-existing hand-rolled code in the repository or an existing local runtime
  choice (such as a synchronous-only I/O stack where the maintained ecosystem
  SDK is async) is not a reason to extend or wrap hand-rolled protocol or
  infrastructure code. This requirement applies to every change — including
  `change` and `bug` plans where `architecture` is skipped.
- **Before new construction, identify the existing module whose actual contract
  covers the work, or record that grounded discovery found none.** Extend an
  existing module when owner, invariant, and reason to change align; otherwise
  declare the justified divergence. A new, replacement, migration, or
  anti-corruption implementation is legitimate when those differ; where an
  existing module was found, it declares which one it stands beside and why,
  and where none was found, the recorded discovery result and its rationale are
  the declaration.
- **The defect is the undeclared parallel.** A second implementation of a
  capability that already exists, built without naming the first, is a defect
  even when its code is good. Declared divergence is design; undeclared
  divergence is ignorance of the substrate. This holds for a composition too:
  parts that each extend an existing module, assembled into a new way to reach
  an outcome the system already reaches, are an undeclared parallel.
- **Anchoring is produced by the change description or RFC and checked by
  review.** It is never the input author's burden: a human states what they want
  without knowing how it fits, and the preparing agent grounds the work in what
  exists. Review verifies the anchor against the codebase, not against the
  author's claim.
- **Anchoring is verified, not asserted.** An anchor either names a module the
  agent has read with its actual contract, or records the discovery performed
  and why no existing contract covers the work. Memory, plausible filenames, or
  an unsupported "none found" are not anchors.

## Rationale

Agents build what they do not know exists. Dropped into a codebase with a task,
the cheapest path is a fresh implementation beside the old one, and nothing
downstream catches it: the new code is correct, tested against itself, and
reviewed on its own merits. The duplicate surfaces months later as two owners
of one behavior diverging. Naming the existing module first is the only moment
the parallel is cheap to prevent, and it is only enforceable when a specific
artifact carries the declaration and a specific gate checks it.

Anchoring each part separately cannot see a parallel assembled from anchored
parts: every piece names a real module, so the design reads as reuse while the
whole duplicates a path the system already has. Generic guidance fills the gap
when the local path is not looked for first, because it is the first answer to
how the problem is solved in general. The outcome is the one thing a design and
its existing equivalent share before either exists, so it is the point where the
existing path can be found before a new mechanism is built.

The same failure mode faces outward: when input validity is governed by an
external specification — a data or markup grammar, a protocol, a format — a
hand-built parser or reimplementation beside a conforming implementation
produces a bespoke, fragile result that risks drifting from that specification
on edge cases, and a local constraint offered as its reason holds only when
grounded at its source (`general/principle/grounding`).

Placing the burden on the preparing agent rather than the input author keeps the
human contract intact: the human owns what, the agent owns how, and how begins
with what already exists.

## Scope

- All agents authoring a change description, RFC, architecture artifact, or
  implementation plan, in every project on the platform.

## Enforcement

- A change description or RFC without an anchoring declaration is incomplete and
  is returned before review proceeds.
- A reviewer who finds an existing module whose contract covers the work, an
  existing path that already reaches the work's outcome, or an established
  external solution under `general/principle/grounding` where the artifact
  declares none — including hand-rolled external protocol, API client,
  auth/OAuth, or retry/backoff code without an outward assessment and grounded
  ADR (`general/policy/adr-discipline`), or a hand-rolled grammar/format
  implementation that neither declares and enforces a strict project-owned
  subset nor carries a grounded ADR — files a **Critical** finding: the work is
  an undeclared parallel. Pre-existing hand-rolled code in the repository and
  local runtime choices supply no precedent shield.
- A declared divergence whose stated reason does not hold — same owner, same
  invariant, same reason to change, or an ungrounded constraint offered to
  justify reinventing an established external solution — is **Important**: the
  extension or adoption path was available and not taken.

## Exceptions

- None.

## See Also

- [sdlc/principle/module-depth](../principle/module-depth.md) — the one-sentence contract an anchor names.
- [sdlc/principle/architectural-defaults](../principle/architectural-defaults.md) — the ownership invariants that decide extend versus stand beside.
- [general/policy/human-contract](../../../general/policy/human-contract.md) — why the input author carries no anchoring burden.
- [general/principle/grounding](../../../general/principle/grounding.md) — solution truth and outward prior-art grounding.
