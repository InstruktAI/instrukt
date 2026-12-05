---
source_sha256: 0c43c968d8414ec7aac3539d4016cf433b7ca806abc4f8c9e1091daf96d4ec55
model: gpt-6.2-astra
---
- preconditions = project opted into TypeScript test authorship; repo-declared package script exposes Vitest.
1. Capture
- MUST snapshot complete emitted values at public boundary; default `toMatchInlineSnapshot()`, file snapshot when inline output makes test difficult to scan.
2. Normalize
- MUST scope Vitest asymmetric property matchers such as `expect.any(...)` or `expect.stringMatching(...)` to unstable object fields only.
3. Guard
- MUST check non-empty boundary with typed presence helper without grading wording.
4. Compare identity
- MUST represent protocol identifiers and closed vocabularies with production-owned `as const` object or literal-union owner; import member for identity comparison; separately snapshot owner when serialized values contractual.
5. Migrate
- MUST replace equality, containment, prefix, suffix and regular-expression assertions over emitted text with snapshot; assert thrown failures by error type without testing message text.
6. Verify
- MUST run declared package test script via documented project test command -> read every snapshot diff -> only for intended delta run project's own snapshot-update flag named in test docs; commit accepted snapshot files with changed behavior.
- MUST fix producer on unexpected Vitest delta and rerun without update; if matchers would hide meaningful behavior, make public output deterministic before snapshotting.
