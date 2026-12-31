---
description: Compose launch-root procedures by unique role, event subscriptions, and on-demand sub-procedures without bloating entry Required reads.
visibility: local
---

# Procedure Composition — Procedure

## Goal

Keep every launch-root procedure (`role` and `subscriptions`) unambiguously owned by one role, free of unintended duplicate event handlers, and lean on activation by loading large branch handling on demand (`general/principle/priming`).

## Preconditions

- Creating or changing a procedure that declares `role` or `subscriptions`, or factoring a large handling path out of an entry procedure.
- Read `general/spec/snippet-authoring-schema` for the exact frontmatter fields (`role`, `subscriptions`, `subscription_home`, `subscription_identity`, `subscription_attendance`, `interruptible`).

## Steps

1. **Distinguish launch from discovery.** `role` and `subscriptions` identify a procedure a session starts in (`general/spec/snippet-authoring-schema`). Apply `general/procedure/index-curation` before giving any procedure an `activation_trigger`. A procedure with that cue carries a `role` only if a dispatcher or connector also launches sessions into it.

2. **Route by owning role.** Before authoring a launch-root procedure, name the standing or dispatched role whose responsibility the new work is:
   - When a role already carries that responsibility, add the new event or trigger as a route in that role's entry procedure. The entry procedure declares every event its role answers, routes each one to the step that handles it, and is the **only** procedure in the corpus declaring that `role`.
   - When no role carries that responsibility, the new launch-root procedure declares a unique `role` of its own.

3. **Check overlapping subscriptions before adding one.** Before a procedure declares `subscriptions`, inspect the published responsibilities and the events they answer, and verify whether another procedure already answers that event in the same kind of home. Every procedure subscribing to an event starts its own agent for it — duplicate subscriptions are valid only when separate agents are explicitly intended.

4. **Factor large routes into on-demand sub-procedures.** Handling too large to stay a step in the entry procedure becomes a sub-procedure in the group folder the entry procedure heads, carrying none of the root frontmatter (`role`, `subscriptions`, `activation_trigger`).
   - The entry procedure's route instructs its agent to read the sub-procedure by ID only when that route is taken.
   - **Never list a sub-procedure in the entry procedure's `## Required reads`** (Required reads are inlined into every activation and validation rejects an entry procedure requiring its own sub-procedure).
<!-- planned-change:standing-procedure-workspaces -->
   - Shared handling that other procedures also use (such as event-handling instructions) stays a `Required read`. One agent then holds the shared focus of its role while event-specific handling enters awareness only when that event arrives (`general/principle/priming`).
<!-- change:standing-procedure-workspaces -->
   - Shared handling that specific procedures opt into (such as `general/procedure/working-tools` or shared domain policies) stays a `Required read`, while standing activation delivers the applicable shared event-handling instructions automatically (`general/spec/snippet-authoring-schema`). One agent then holds the shared focus of its role while event-specific handling enters awareness only when that event arrives (`general/principle/priming`).
<!-- /planned-change:standing-procedure-workspaces -->

## Outputs

- Launch-root procedure declarations with unique roles, intentional subscriptions, and on-demand sub-procedures passing `instrukt docs validate`.

## Recovery

- If `instrukt docs validate` reports a duplicate `role` or an entry procedure requiring its own sub-procedure, consolidate routes under the owning role's single entry procedure and replace the Required read with an on-demand route instruction by ID.
