---
description: Generate and show an evaluation report with process-change commit provenance and the limits of the recorded evidence.
visibility: internal
activation_trigger: Use when the human asks to see evals or an evaluation report.
---
# Evaluation Report — Procedure

## Goal

The human sees recorded delivery outcomes and agent behavior (governed actions
and runtime activity) over time across every deployment, relates changes to
the process-document set and models used, and reviews concrete doctrine or
workspace-extraction proposals grounded in recorded evidence before deciding
any change.

## Preconditions

- Evaluation evidence (work record, governed activity, or runtime activity) is
  accessible through `instrukt eval report` or `instrukt eval query`.
- When generating the HTML report, an available browser or HTML-serving
  capability can show the file.

## Steps

1. Establish the project, the requested time range and any computers the
   human asked about from the conversation. Run `instrukt eval report`, using
   `--since <date>` when a range was requested, `--computer <id>` once per
   computer when the human asked about particular computers, and
   `--out <path>` when a destination is needed (required outside a project
   checkout). Without `--computer` the report covers this computer and every
   computer of the fleet (except in a company environment, which covers this
   computer alone). The command's help names the default checkout-local output
   destination. A report covering other computers can take up to two minutes
   while it waits for their answers: run it with a command timeout of at least
   three minutes, and do not stop or rerun it while it waits.
2. Open the generated HTML in the available browser, or serve it through the
   available HTML-serving capability and open its address. Give the human the
   file path or served address that actually shows the report.
3. Explain the changes visible in the recorded outcomes and behavior measures:
   review verdicts, rounds, findings, returns for repair, human intervention,
   governed actions taken, the share of sessions acting before any governed
   step, and refusal and failure rates. Name the commit SHAs annotated by the
   report as changing the eval set, and distinguish those process changes from
   model and version changes.
4. State missing evidence or incomplete history alongside the comparisons it
   limits, including each computer the report lists without its answer and
   why, and any computer or runtime without runtime activity. Treat the report
   as recorded evidence under `general/principle/grounding`; a comparison alone
   establishes no cause.
5. When the human asks to diagnose agent behavior, inspect doctrine adoption,
   find workspace extraction candidates, or review opportunities to improve
   doctrine, read the relevant lenses through `instrukt eval query` (see
   `instrukt eval query -h` for the available lenses, narrowing options, and
   machine-readable output).
6. Interpret the recorded lens facts by intelligence against the doctrine of
   the window in question (`general/principle/intelligence-boundaries`): examine
   precedence before runtime acts, refusal hot spots, unread current-window
   snippets, and high-reuse unextracted workspaces. Present bounded, specific
   proposals (targeted doctrine refinements or workspace snippet extractions)
   with the supporting evidence and stated limitations for the human to decide
   (`general/policy/human-contract`); leave doctrine and workspace promotions
   unchanged until the human decides.

## Outputs

- An opened or served HTML evaluation report with a reachable address (when
  reporting).
- An explanation of the observed changes, the commit SHAs that changed the
  eval set, and the evidence and limitations available for comparison.
- When running the review loop: concrete, evidence-backed doctrine or
  workspace-extraction proposals presented for the human's decision, with zero
  automatic doctrine edits.

## Recovery

- With no recorded evidence, show the empty-history result and say that no
  comparison is available.
- If generation or a lens query fails, report the command failure and the
  missing record or other prerequisite; do not substitute an earlier report as
  current output.
- If the environment cannot open or serve HTML, give the generated file path
  and state that display remains unavailable.
