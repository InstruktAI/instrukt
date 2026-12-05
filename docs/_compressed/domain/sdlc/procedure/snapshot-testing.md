---
source_sha256: 3fee7ac146c08542634f2fbd17adcca4179158f051724a3974d59f19c3e16165
model: gpt-6.2-sol
---
- goal = semantic assertion for emitted string content, language-owned implementation, intent-reviewed snapshot acceptance.
- preconditions = project not opted out of test authorship under `sdlc/policy/testing`; observe public-boundary behavior; applicable language testing + snapshot guidance loaded.
## Steps
1.
- MUST snapshot emitted content when full value is contract; narrow non-empty guard only when accidental erasure is failure mode; compare imported production member only when behavior turns on protocol identity.
2.
- MUST snapshot complete rendered message, command output, error envelope | other public value, not internal fragments.
3.
- MUST normalize timestamps, generated identifiers and other unstable values before capture via applicable language snapshot matcher | serializer; NEVER weaken assertion for instability.
4.
- MUST replace literal, substring, prefix, suffix, search and regex checks of emitted content with selected semantic move; assert exceptions by type; structure protocol identifiers as production-owned members.
5.
- MUST follow applicable language snapshot procedure for imports, matcher syntax, inline/file placement, runner commands and update mechanics.
6.
- MUST review every diff against active intent before acceptance; inspect missing blocks, empty output, stale interpolation, placeholders, garbling; update only after review; CI NEVER accepts automatically.
- outputs = string assertions as snapshots | narrow non-empty guards | imported production members per semantics; updates carry reviewed diff + why delta intended.
## Recovery
- MUST if diff mismatches intent fix producing behavior and rerun without accepting snapshot.
- MUST if language guidance missing add | obtain language-owned procedure before selecting concrete syntax/tooling.
