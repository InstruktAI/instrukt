---
description: Reuse, evolve, and prune lightweight on-demand working scripts in a home's shared tools workspace for recurring external formats.
delivered_by:
  - standing-procedure-workspaces
---

# Working Tools — Procedure

## Required reads

- [general/spec/living-workspaces](../spec/living-workspaces.md)

## Goal

Retain, share, and evolve lightweight local ETL and conversion scripts in a
home's conventional `tools` living workspace so replacement sessions and
sibling procedures serving that home reuse consistent helpers on recurring
external formats instead of reinventing slightly different one-off scripts
(`general/spec/living-workspaces`).

## Preconditions

- The governing procedure includes this snippet in `## Required reads` because
  its work handles recurring external inputs or outputs (such as external PDFs,
  CSVs, or exports) whose formats evolve outside the repository.
- In a software project, durable project automation belongs in the project's
  Git repository rather than a local workspace; procedures opt into this
  procedure only where local evolving helpers fit external inputs.

## Steps

1. **Check the home's shared `tools` workspace before writing a new script.**
   Run `instrukt workspace show tools` (or `instrukt workspace list`) in your
   current home's scope (`general/spec/living-workspaces`). When `tools`
   exists, read its `index.md` and reuse or adapt a matching helper rather than
   inventing another script for the same shape. Create `tools` with
   `instrukt workspace init tools` only once a recurring external shape
   warrants a reusable helper, keeping it discoverable across replacement
   sessions and sibling procedures serving that same home while other homes
   stay isolated.
2. **Write lightweight, fail-loud helpers without SDLC ceremony.** Save a
   helper only for genuinely recurring shapes, not one-off tasks, so the
   workspace stays free of dead clutter. Assert the exact structure and
   invariants the helper relies on up front — expected headers or columns,
   required non-empty fields, expected date, number, or currency formats, and
   cross-checks such as line items summing to totals — and exit non-zero naming
   what drifted instead of falling back silently (empty strings, zero defaults,
   swallowed exceptions, or blind positional columns when named headers exist),
   so format changes break visibly rather than returning quiet wrong output
   (`general/principle/grounding`). Skip test suites and repository
   scaffolding: helpers are throwaway evolving ETL tools, not software
   products.
3. **Keep `index.md` concise and honest.** Record one short entry per helper in
   `index.md`: what input or source it handles, how to invoke it, what it
   outputs, and any known assumptions or limits. Organize script files freely
   beside `index.md`, update the entry when a script changes, and remove
   helpers that are no longer used (`general/spec/living-workspaces`).
4. **Invoke on demand and keep intelligence in charge.** Run helpers explicitly
   during an active turn — never create daemons, background loops, or
   independent schedules. Sanity-check helper output against the input before
   acting on it, rely strictly on the invoking session's existing tools and
   authority without storing credentials or secrets in workspace files
   (`general/spec/living-workspaces`, `system/policy/information-boundaries`),
   and keep business rules and decisions in the governing procedure rather than
   hard-coding policy judgments into a parser
   (`general/principle/intelligence-boundaries`).
5. **Evolve or replace helpers when inputs drift.** When a helper exits
   non-zero on a changed format, inspect the diagnostic alongside the raw
   input, patch or replace the helper in place, update `index.md`, and re-run
   against the current input.

## Outputs

- One discoverable, up-to-date `tools` workspace (created only when earned)
  whose `index.md` and fail-loud helpers are reusable by later sessions and
  sibling procedures serving the same home.

## Recovery

- **A helper fails on a changed input format.** Treat the failure as normal
  format drift: inspect the raw input, fix or replace the helper in place,
  update `index.md`, and verify the output before acting.
- **A workspace command refuses write access.** Focused roles without
  workspace-write authority preserve their declared boundary
  (`general/principle/trust-and-guardrails`); continue the task without saving
  a workspace helper and report the limit through the governing procedure.

## See Also

- [general/procedure/living-workspace](living-workspace.md)
