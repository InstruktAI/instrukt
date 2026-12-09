---
description: Find, join and maintain scoped living workspaces with native documents and intelligence-owned selective extraction.
activation_trigger: Durable evolving research, a brainstorm, design or handoff needs a workspace, or joining, resuming or extracting from an existing living workspace.
visibility: internal
---

# Living Workspace — Procedure

## Required reads

- [general/spec/living-workspaces](../spec/living-workspaces.md)
<!-- planned:restore-company-analysis -->
- [general/spec/source-records](../spec/source-records.md)
<!-- /planned:restore-company-analysis -->

## Goal

A reader finds and continues the subject's current understanding from one
entry document and its linked topical files, with source and contributor
provenance (`general/principle/intent-first-documentation`).

## Preconditions

- The material belongs in a living workspace under
  `general/spec/living-workspaces`.
- The assignment admits the project's scope or global scope being used.

## Steps

### Configured runtime operations

Apply these configured action values to the identified assignment and session.

<!-- @config: runtime.read_thread -->

1. **Find and join before creating.** Read `instrukt workspace` help. Choose
   the scope belonging to the subject and use `instrukt workspace list` to
   find existing work on it. Inspect a candidate with `instrukt workspace show`.
   Join the existing workspace with `instrukt workspace init`, or initialize
   one with its title and summary when absent. Reuse relevant tags from the
   listing. Keep required workflow deliverables in their owning artifact store
   (`general/spec/living-workspaces`).
2. **Resume from the settled basis.** In a workspace recording human intent,
   read **Last agreed** first. Work from covered records as they stand. The
   first non-author session receiving an open record compares it once to the
   actual originating conversation and records the result under Last agreed
   (`general/policy/human-contract`). When the necessary source is unavailable,
   leave that record open, report the gap to its originating session and
   continue unaffected work. On context resumption, continue from Last agreed
   without repeating covered entry checks.
3. **Maintain the entry with native tools.** Read existing files before
   editing. Keep the conventional entry document a concise map; link detailed
   topical files instead of duplicating them. Include the information below
   where it exists, omitting empty sections:
   - **Purpose:** the subject and outcome the work serves.
   - **Last agreed:** covered intent records, the receiving session and date
     of their entry check, and the written contract commit with its independent
     review; later records remain listed as open.
   - **Grounding:** state and solution sources, with ungrounded claims named
     (`general/principle/grounding`).
   - **Participants:** session identity, agent/model, role and contributions.
     Consult a contributor's conversation through the configured read operation
     when its reasoning is needed; report unavailable evidence
     (`general/concept/lineage-vs-authorship`).
   - **Files:** links and purposes, showing current, superseded and extracted
     material.
   - **Human statements:** dated intent and constraints with their
     qualifications, distinguishing exploration, suggestions and decisions.
   - **Agent conclusions:** findings and recommendations with evidence,
     distinct from human statements (`general/policy/human-contract`).
   - **Decisions and open questions:** grounds, status, participants agreeing
     and any known owner. Agreement follows
     `general/principle/attunement`.
   - **Withdrawn conclusions:** what was retracted, by whom and why.
   - **Extracted results and related work:** canonical destinations and links
     to related workspaces.
4. **Keep topical files current.** Name files for their subjects; revise in
   place and update the map as findings change. Preserve a predecessor only
   when useful, with an explicit superseding link. Keep human statements apart
   from agent derivations inside supporting files as well
   (`general/principle/intent-first-documentation`).
5. **Change metadata through the CLI.** Use `instrukt workspace update` for
   envelope changes. Share the workspace address with collaborators; they
   inspect its entry and add their contributor provenance before authoring.
   Visual material follows `general/procedure/visualizing-for-humans`; an HTML
   view is optional supporting material, with the native documents as source.
<!-- planned-change:restore-company-analysis -->
6. **Extract agreed knowledge selectively.** Follow the procedure owning the
   canonical destination and `general/procedure/doc-snippet-authoring` for
   documentation. Record the resulting snippet identities and commits in the
   map, and use `instrukt workspace update` for extraction breadcrumbs. Archive
   through the same CLI when active work ends; recovery and explicit removal
   use `instrukt workspace` (`general/spec/living-workspaces`).
<!-- change:restore-company-analysis -->
6. **Extract agreed knowledge selectively.** Follow the procedure owning the
   canonical destination and `general/procedure/doc-snippet-authoring` for
   documentation. Record the resulting snippet identities and commits in the
   map, and record the extraction in the workspace's source record through
   `instrukt workspace record` (`general/spec/source-records`). Archive
   through `instrukt workspace update` when active work ends; recovery and
   explicit removal use `instrukt workspace`
   (`general/spec/living-workspaces`).
<!-- /planned-change:restore-company-analysis -->

## Outputs

- One discoverable workspace whose entry links the current subject knowledge,
  supporting evidence, provenance, open questions and extracted results.

## Recovery

- **A command refuses scope or capability.** Return its diagnostic to the
  dispatcher; keep unaffected work in its admitted scope
  (`general/principle/trust-and-guardrails`).
- **The entry is incomplete.** Reconstruct the map from the existing files;
  record unknown attribution as unknown rather than guessing.
- **Session narrative displaces knowledge.** Retain substantive findings,
  consequences and evidence in topical files; put execution bookkeeping in
  the session or workflow record (`general/spec/living-workspaces`).
- **Later human input contradicts a covered record.** Record it as new open
  intent and preserve the covered record (`general/policy/human-contract`).

## Discipline

Join the subject's existing workspace before creating another. Keep its map
useful to the next reader, change the envelope through the CLI, and carry
the settled intent unchanged (`general/spec/living-workspaces`).
