---
source_sha256: 496caab75e57bf6516ea777dfa240b34af49271f6120c090111e904d9d7cba03
model: gemini-4-neon
---
- goal = show human recorded delivery outcomes and agent behavior (governed actions, runtime activity) over time across every deployment relative to process-document set and models, and present evidence-grounded doctrine or workspace-extraction proposals for human decision.
- preconditions = evaluation evidence (work record, governed activity, runtime activity) accessible via `instrukt eval report` | `instrukt eval query`; browser | HTML-serving capability when generating HTML report.
## Steps
1.
- MUST derive project, time range and computers from conversation; run `instrukt eval report` with `--since <date>` if range requested, `--computer <id>` once per requested computer, `--out <path>` if destination needed (required outside project checkout).
- absent `--computer` = this computer + entire fleet (company environment covers this computer alone); command help names default checkout-local destination.
- MUST allow timeout >=3 minutes for reports covering other computers (answers take up to 2 minutes); NEVER stop or rerun while waiting.
2.
- MUST open generated HTML in browser | serve via available capability and open address; give human file path | served address actually showing report.
3.
- MUST explain observed outcome and behavior changes (review verdicts, rounds, findings, repair returns, human intervention, governed actions taken, share of sessions acting before any governed step, refusal/failure rates); name commit SHAs report annotates as changing eval set; distinguish process changes from model/version changes.
4.
- MUST state missing evidence/incomplete history alongside affected comparisons, including every unanswered computer and reason, and any computer/runtime without runtime activity; treat report as recorded evidence under `general/principle/grounding`; comparison alone establishes no cause.
5.
- MUST when human asks to diagnose behavior, inspect doctrine adoption, find workspace extraction candidates or review doctrine improvements, read relevant lenses via `instrukt eval query` (`instrukt eval query -h` owns available lenses, narrowing options, machine-readable output).
6.
- MUST interpret recorded lens facts by intelligence against window doctrine (`general/principle/intelligence-boundaries`): examine precedence before runtime acts, refusal hot spots, unread current-window snippets, high-reuse unextracted workspaces; present bounded, specific doctrine-refinement or workspace-extraction proposals with supporting evidence and stated limitations for human decision (`general/policy/human-contract`); leave doctrine and workspace promotions unchanged until human decides.
- outputs = opened/served HTML report with reachable address (when reporting); explanation of observed changes, eval-set commit SHAs, evidence and limitations; when running review loop: concrete evidence-backed doctrine or workspace-extraction proposals for human decision with zero automatic doctrine edits.
## Recovery
- MUST show empty-history result and say no comparison available if no recorded evidence.
- MUST report command failure and missing record | other prerequisite if generation or lens query fails; NEVER substitute earlier report as current.
- MUST give generated path and state display unavailable if unable to open or serve HTML.
