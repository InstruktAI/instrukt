---
description: Choose between reuse, local variation and independent work, and compose procedures under one responsible entry point.
visibility: local
---

# Procedure Composition — Procedure

## Goal

Keep shared work in one procedure as local needs vary
(`general/policy/snippet-value-contract`). Keep every launch-root procedure (`role` and `subscriptions`) unambiguously owned by one role, free of unintended duplicate event handlers, and lean on activation by loading large branch handling on demand (`general/principle/priming`).

## Preconditions

- Choosing, writing or adapting a procedure.
- For launch declarations or factoring a large route, read `general/spec/snippet-authoring-schema` for the exact frontmatter fields.

## Steps

### Choose what to reuse

1. **Start with the outcome.** Look for a shared procedure for the same
   outcome. Read its steps, outputs and recovery. If it already does the
   work, use its ID directly.
2. **Locate the decision that varies.** When the shared procedure already
   asks for a local fact, preference or policy, record the answer in the
   project's or company's knowledge. Keep the shared entry point. For
   example, a different recipient for the same report is a local decision.
3. **Compose a local variation.** When the workflow itself changes, make
   the local procedure the single entry point. Require the shared procedure
   by ID in `## Required reads` within the permitted reference boundary
   (`general/policy/referencing-doc-snippets`). State what it handles and
   describe only the differences, such as who takes over follow-up and when.
   Name any additional conditional procedure where the agent needs it.
   Reading a procedure supplies instructions to the same agent (`general/spec/snippet-authoring-schema`).
4. **Write an independent procedure for a distinct process.** When the
   shared workflow no longer serves the outcome, reuse any smaller
   procedures that still apply (`general/policy/snippet-value-contract`).

### Write for variation

In a shared procedure, name the choices the local owner makes, where the
agent finds each answer and how to proceed if it is missing. Keep mandatory
safeguards explicit. Check that the agent sees the applicable policy before
acting. If instructions conflict, resolve the affected decision with its
owner before relying on the variation. Neither a local variation nor a later
revision of the shared work grants new authority to contact people or change
records
(`general/principle/agent-boundaries`).

### When defining a launch or factoring a route

1. **Distinguish launch from discovery.** `role` and `subscriptions` identify a procedure a session starts in (`general/spec/snippet-authoring-schema`). Apply `general/procedure/index-curation` before giving any procedure an `activation_trigger`. A procedure with that cue carries a `role` only if a dispatcher or connector also launches sessions into it.

2. **Route by owning role.** Before authoring a launch-root procedure, name the standing or dispatched role whose responsibility the new work is:
   - When a role already carries that responsibility, add the new event or trigger as a route in that role's entry procedure. The entry procedure declares every event its role answers, routes each one to the step that handles it, and is the **only** procedure in the corpus declaring that `role`.
   - When no role carries that responsibility, the new launch-root procedure declares a unique `role` of its own.

3. **Check overlapping subscriptions before adding one.** Before a procedure declares `subscriptions`, inspect the published responsibilities and the events they answer, and verify whether another procedure already answers that event in the same kind of home. Every procedure subscribing to an event starts its own agent for it — duplicate subscriptions are valid only when separate agents are explicitly intended.

4. **Factor large routes into on-demand sub-procedures.** Handling too large to stay a step in the entry procedure becomes a sub-procedure in the group folder the entry procedure heads, carrying none of the root frontmatter (`role`, `subscriptions`, `activation_trigger`).
   - The entry procedure's route instructs its agent to read the sub-procedure by ID only when that route is taken.
   - **Never list a sub-procedure in the entry procedure's `## Required reads`** (Required reads are inlined into every activation and validation rejects an entry procedure requiring its own sub-procedure).
   - Shared handling that specific procedures opt into (such as `general/procedure/working-tools` or shared domain policies) stays a `Required read`, while standing activation delivers the applicable shared event-handling instructions automatically (`general/spec/snippet-authoring-schema`). One agent then holds the shared focus of its role while event-specific handling enters awareness only when that event arrives (`general/principle/priming`).

## Outputs

- One entry point for the routine, with each local decision available where it applies.
- Launch-root procedure declarations with unique roles, intentional subscriptions, and on-demand sub-procedures passing `instrukt docs validate`.

## Recovery

- If a required procedure cannot be resolved, check publication and the reference boundary (`general/policy/referencing-doc-snippets`). Report any remaining gap to its owner and leave the affected work pending. A copied procedure would lose future corrections (`general/policy/snippet-value-contract`).
- If `instrukt docs validate` reports a duplicate `role` or an entry procedure requiring its own sub-procedure, consolidate routes under the owning role's single entry procedure and replace the Required read with an on-demand route instruction by ID.
