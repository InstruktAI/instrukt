---
source_sha256: 54bc81461ee2d513464ea377f049e9530aa2b36b560867c1740caa64ece7c082
model: gpt-6.2-sol
---
- goal = show human recorded delivery outcomes over time relative to process-document set and models.
- preconditions = requested project's work record accessible locally | reflected record; browser | HTML-serving capability.
## Steps
1.
- MUST derive project, time range and computers from conversation; run `instrukt eval report` with `--since <date>` if range requested, `--computer <id>` once per requested computer, `--out <path>` if destination needed.
- absent `--computer` = this computer + entire fleet; command help names default checkout-local destination.
- MUST allow timeout >=3 minutes for reports covering other computers (answers take up to 2 minutes); NEVER stop or rerun while waiting.
2.
- MUST open generated HTML in browser | serve via available capability and open address; give human file path | served address actually showing report.
3.
- MUST explain observed outcome changes (review verdicts, rounds, findings, repair returns, human intervention); name commit SHAs report annotates as changing eval set; distinguish process changes from model/version changes.
4.
- MUST state missing evidence/incomplete history alongside affected comparisons, including every unanswered computer and reason; treat report as recorded evidence under `general/principle/grounding`; comparison alone establishes no cause.
- outputs = opened/served HTML report with reachable address; explanation of changes, eval-set commit SHAs and evidence for comparison.
## Recovery
- MUST show empty-history result and say no comparison available if no recorded work.
- MUST report generation failure and missing record | other prerequisite; NEVER substitute earlier report as current.
- MUST give generated path and state display unavailable if unable to open or serve HTML.
