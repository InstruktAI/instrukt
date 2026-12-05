---
source_sha256: 71d5d460a90c13c62bdef91a7ac09666bc2753e8b4b24e314a74c94b5ffc17d5
model: gpt-6.2-sol
---
- MUST read general/procedure/doc-snippet-authoring, general/procedure/living-workspace, general/policy/command-contract-read.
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
