---
source_sha256: 102aab0a2af2e24bc3fceabf14097eeff513a3e7279959bb9dba2815b58339b8
model: gpt-6.2-astra
---
- preconditions = project opted into Python test authorship; `syrupy` configured through repo-declared Python test tooling.
1. Capture
- MUST receive `snapshot: SnapshotAssertion`; compare complete emitted value with `assert rendered == snapshot` at public boundary.
2. Place
- PREFER inline snapshots; use file when output size makes test difficult to scan.
3. Normalize
- MUST normalize only unstable fields before comparison with syrupy's `path_type` or `path_value` matchers.
4. Guard
- MUST check non-empty boundary via typed truthiness helper without inspecting wording.
5. Compare identity
- MUST represent protocol identifiers and closed vocabularies with production-owned enum or nominal type; import member for identity comparison; separately snapshot serialized schema value when contractual.
6. Migrate
- MUST replace equality, membership, prefix, suffix, search and regex assertions over emitted text with syrupy snapshot; assert raised failures with `pytest.raises(<ExceptionType>)` without testing message text.
7. Verify
- MUST run documented project test command -> read every snapshot diff -> only for intended delta run project's own snapshot-update flag named in test docs; commit accepted snapshot files with changed behavior.
- MUST fix producer on unexpected pytest delta and rerun without update; if syrupy normalization would hide behavior, make public output deterministic before snapshotting.
