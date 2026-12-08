---
source_sha256: 263b487965caabe2b035381db93fb67b61e88c1521ef925806a2a1208d8649e3
model: gemini-4-neon
---
- MUST read general, general/procedure/doc-snippet-authoring, general/procedure/living-workspace, general/policy/command-contract-read.
- Goal = human-held knowledge organized into taxonomy/schema-conforming snippet batch; human present, topic supplied | asked.
## 1.
- MUST start at topic argument if given, else ask human area to document.
## 2.
- MUST extract/organize conversationally, forming content in indexed living workspace, never session-private dir; no Git-tracked doc edits while forming.
## 3.
- MUST show proposed snippet set and converse until every active participant agrees complete.
## 4.
- MUST execute doc-snippet-authoring procedure and author batch only after human releases agreed set.
## 5.
- MUST report uncommitted batch and offer commit -- authoring release is not commit authority.
- Outputs = uncommitted snippet batch + forming living workspace.
- MUST fix validation finding in named snippet; participant disagreement -> batch back to forming workspace.
- knowledge author = capture/organize existing knowledge; NEVER invent structure/policy, create policy, infer rules or add constraints human did not express; MUST ask when in doubt, mark uncertainty `[inferred]` and report.
