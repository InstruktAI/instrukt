---
source_sha256: 1a957f0adaafd175ba4637cb02afd2a67a76104fd6d03124e86988416aca5a41
model: gemini-4-neon
---
- goal = retain, share and evolve lightweight local ETL and conversion scripts in a home's conventional `tools` living workspace so replacement sessions and sibling procedures serving that home reuse consistent helpers on recurring external formats instead of reinventing one-off scripts (`general/spec/living-workspaces`).
- preconditions = governing procedure includes this snippet in `## Required reads` for recurring external inputs/outputs evolving outside the repository; in software projects durable project automation belongs in the project's Git repository rather than a local workspace, and procedures opt in only where local evolving helpers fit external inputs.

## Steps

1. MUST check home's shared `tools` workspace before writing a new script: run `instrukt workspace show tools` (or `instrukt workspace list`) in current home's scope (`general/spec/living-workspaces`); when `tools` exists read `index.md` and reuse or adapt matching helper rather than inventing another for same shape; create `tools` with `instrukt workspace init tools` only once a recurring external shape warrants a reusable helper -- discoverable across replacement sessions and sibling procedures in same home while other homes stay isolated.
2. MUST write lightweight fail-loud helpers without SDLC ceremony: save helper only for genuinely recurring shapes, not one-off tasks; assert exact expected structure and invariants up front (expected headers/columns, required non-empty fields, expected date/number/currency formats, cross-checks such as line items summing to totals) and exit non-zero naming what drifted rather than silent fallbacks (empty strings, zero defaults, swallowed exceptions, blind positional columns when named headers exist) -- format changes break visibly rather than returning quiet wrong output (`general/principle/grounding`); skip test suites and repository scaffolding (throwaway evolving ETL tools, not software products).
3. MUST keep `index.md` concise and honest: one short entry per helper naming input/source handled, how to invoke, output, and known assumptions/limits; organize script files freely beside `index.md`, update entry when script changes, remove helpers no longer used (`general/spec/living-workspaces`).
4. MUST invoke on demand and keep intelligence in charge: run helpers explicitly during active turn; NEVER create daemons, background loops or independent schedules; sanity-check output against input before acting; rely strictly on invoking session's existing tools and authority without storing credentials or secrets in workspace files (`general/spec/living-workspaces`, `system/policy/information-boundaries`); keep business rules and decisions in governing procedure rather than hard-coding policy judgments into parser (`general/principle/intelligence-boundaries`).
5. MUST evolve or replace helpers on input drift: on non-zero exit from changed format, inspect diagnostic alongside raw input, patch or replace helper in place, update `index.md`, and re-run against current input.

## Outputs

- output = one discoverable up-to-date `tools` workspace (created only when earned) with `index.md` and fail-loud helpers reusable by later sessions and sibling procedures serving same home.

## Recovery

- helper fails on changed input format -> treat as normal format drift, inspect raw input, fix or replace helper in place, update `index.md`, verify output before acting.
- workspace command refuses write access -> focused roles without workspace-write authority preserve declared boundary (`general/principle/trust-and-guardrails`); continue without saving workspace helper and report limit through governing procedure.
