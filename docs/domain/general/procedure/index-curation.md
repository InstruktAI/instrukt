---
description: Curate a position's index.yaml (expanded, listed, agents), procedure activation triggers, and project extension points without bloating ambient baselines.
visibility: local
---

# Index Curation and Triggers — Procedure

## Goal

Keep every position's ambient set (`index.yaml` selections and procedure `activation_trigger` lines) minimal so agents load only what every session in that position genuinely needs before a task begins (`general/policy/snippet-value-contract`).

## Preconditions

- Changing a position's `index.yaml`, adding, changing, removing or relying on a procedure's `activation_trigger`, or declaring or filling a project extension point.
- Read `general/spec/snippet-authoring-schema` for the exact `index.yaml` schema and frontmatter fields.

## Steps

1. **Start where the reader starts.** Use `## Required reads` for a prerequisite of every run. When only one branch needs the detail, direct the reader to it by id at that decision. Check that the caller itself is reached. Use the index for knowledge the whole position needs before the task is known.
   - Every `expanded` entry (with its whole prerequisite closure) and every `listed` line is **ambient** — read by every agent the position reaches (`docs/system/` on every adopting computer, `docs/domain/<x>/` on every domain entry, and `docs/project/` on every session landing in that repository) — and every `agents` entry by every session of that CLI before any task begins (`general/policy/snippet-value-contract`).
   - Put a snippet in `expanded` **only** when every one of those agents acts on it in ordinary work.
   - Put a snippet in `listed` **only** when every one of those agents needs to know it exists before a task names it (such as a project extension-point fill).
   - Leave optional background to discovery through `instrukt docs index` or `## See Also`.
   - Keep ADRs, feature specs, subsystem designs, reference specs, and procedures that already carry `activation_trigger` outside `listed`. Keep every `listed` id outside the `expanded` prerequisite closure.
   - An `agents` entry is a correction for one agent CLI's observed default, written as a `policy` snippet. Never edit the generated documentation index; publication writes it.

2. **Curate project baselines (`docs/project/index.yaml`).** Put what every agent landing in the repository needs on every run in `expanded` (including policies and contracts mandatory routines always apply); put in `listed` only project extension-point fills and rare ambient pointers every session needs to know exist before a task names them. Leave every other project snippet out of `index.yaml` so progressive retrieval works through `instrukt docs index`. Project baseline rendering is owned by `general/policy/agent-artifact-governance`.

3. **Declare and fill project extension points cleanly.** Ask: "Does this general procedure have to behave differently per project?" If so, declare an extension point with a fixed name and purpose in the general procedure itself (its single owner), carry no project-specific content there, instruct the agent to read the project fill when it runs (`general/policy/referencing-doc-snippets`), and report when no project fill exists. A project that needs it authors the fill under that declared name and lists it in `docs/project/index.yaml` (`listed` when only that procedure needs it; `expanded` only when every agent in the project needs it on every run).

4. **Leave `activation_trigger` out unless the operation would be missed.** Every
   reader of the position sees the cue (`general/policy/snippet-value-contract`).
   Use one only when an agent must recognize a distinct operation on its own
   from a request or situation it encounters. Identify the outcome, the exact
   occasion, and why an existing caller or a narrower instruction cannot lead
   the agent there. If any of these is missing, omit the cue. A rule needed
   before choosing an action belongs where that choice is made.

   A workflow, dispatcher, schedule, event or parent procedure already names
   its work. A separate on-demand use must pass the same test independently.
   Keep the cue narrow enough to exclude a nearby request for another outcome.
   Before withdrawing a cue, preserve every needed route to the procedure,
   including its availability in any skill that relies on it.

5. **Renew units and verify ambient budget.** Adding or promoting a snippet into an ambient set requires independent review (`general/policy/documentation-discipline`). Run `instrukt docs validate`, `instrukt docs units`, `instrukt docs budget`, and a read-only check through `instrukt docs render` (see its built-in help for check mode) before committing.

## Outputs

- Minimal, validated `index.yaml` selection, justified `activation_trigger` cues, and clean extension-point declarations/fills within ambient budgets.

## Recovery

- For closure overlap or a budget overrun, remove redundant entries or narrow cues. Recheck that each affected reader still reaches the required work before committing.
