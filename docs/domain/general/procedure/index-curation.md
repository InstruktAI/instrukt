---
description: Curate a position's index.yaml (expanded, listed, agents), procedure activation triggers, and project extension points without bloating ambient baselines.
visibility: public
---

# Index Curation and Triggers — Procedure

## Goal

Keep every position's ambient set (`index.yaml` selections and procedure `activation_trigger` lines) minimal so agents load only what every session in that position genuinely needs before a task begins (`general/policy/snippet-value-contract`).

## Preconditions

- Changing a position's `index.yaml`, adding or changing a procedure's `activation_trigger`, or declaring/filling a project extension point.
- Read `general/spec/snippet-authoring-schema` for the exact `index.yaml` schema and frontmatter fields.

## Steps

1. **Decide whether a snippet belongs in `index.yaml` at all.** A snippet reaches agents through `expanded`, `listed`, or `agents` in its position's `index.yaml`, through a procedure's `activation_trigger` (rendered automatically in its position without an `index.yaml` entry), or through another snippet's `## Required reads`; every other snippet on disk is discovered on demand through `instrukt docs index`.
<!-- planned-change:system-bootstrap-and-on-demand-general -->
   - Every `expanded` entry (with its whole prerequisite closure) and every `listed` line is **ambient** — read by every agent the position reaches (`docs/general/` on every adopting computer, `docs/domain/<x>/` on every domain entry, and `docs/project/` on every session landing in that repository) — and every `agents` entry by every session of that CLI before any task begins (`general/policy/snippet-value-contract`).
<!-- change:system-bootstrap-and-on-demand-general -->
   - Every `expanded` entry (with its whole prerequisite closure) and every `listed` line is **ambient** — read by every agent the position reaches (`docs/system/` on every adopting computer, `docs/domain/<x>/` on every domain entry, and `docs/project/` on every session landing in that repository) — and every `agents` entry by every session of that CLI before any task begins (`general/policy/snippet-value-contract`).
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
   - Put a snippet in `expanded` **only** when every one of those agents acts on it in ordinary work.
   - Put a snippet in `listed` **only** when every one of those agents needs to know it exists before a task names it (such as a project extension-point fill).
   - **Otherwise leave it out of `index.yaml`** so it stays discoverable via `instrukt docs index`, a `## See Also` pointer, or the overview/procedure that requires it.
   - Keep ADRs, feature specs, subsystem designs, reference specs, and procedures that already carry `activation_trigger` outside `listed`. Keep every `listed` id outside the `expanded` prerequisite closure.
   - An `agents` entry is a correction for one agent CLI's observed default, written as a `policy` snippet. Never edit the generated documentation index; publication writes it.

2. **Curate project baselines (`docs/project/index.yaml`).** Put what every agent landing in the repository needs on every run in `expanded` (including policies and contracts mandatory routines always apply); put in `listed` only project extension-point fills and rare ambient pointers every session needs to know exist before a task names them. Leave every other project snippet out of `index.yaml` so progressive retrieval works through `instrukt docs index`. Project baseline rendering is owned by `general/policy/agent-artifact-governance`.

3. **Declare and fill project extension points cleanly.** Ask: "Does this general procedure have to behave differently per project?" If so, declare an extension point with a fixed name and purpose in the general procedure itself (its single owner), carry no project-specific content there, instruct the agent to read the project fill when it runs (`general/policy/referencing-doc-snippets`), and report when no project fill exists. A project that needs it authors the fill under that declared name and lists it in `docs/project/index.yaml` (`listed` when only that procedure needs it; `expanded` only when every agent in the project needs it on every run).

4. **Earn every `activation_trigger`.** Give a procedure an `activation_trigger` only when an agent must recognize on its own that the procedure applies from what a user asks or from a situation it meets. Every trigger adds an ambient line to every session that loads its position (`general/policy/snippet-value-contract`), so it names that exact moment and nothing wider. A procedure reached only through a workflow, a dispatcher, or another procedure is reached through that starter and carries no `activation_trigger`.

5. **Renew units and verify ambient budget.** Adding or promoting a snippet into an ambient set requires independent review (`general/policy/documentation-discipline`). Run `instrukt docs validate`, `instrukt docs units`, `instrukt docs budget`, and a read-only check through `instrukt docs render` (see its built-in help for check mode) before committing.

## Outputs

- Minimal, validated `index.yaml` selection, justified `activation_trigger` cues, and clean extension-point declarations/fills within ambient budgets.

## Recovery

- If `instrukt docs validate` reports closure overlap between `expanded` and `listed`, or `instrukt docs budget` reports an overrun, demote non-ambient entries out of `index.yaml` or tighten triggers before committing.
