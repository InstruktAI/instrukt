---
source_sha256: aae2d15929a62886c35038c6ffbbb4117118e89b9596b3132c0cc0d9c0388ec4
model: gemini-4-neon
---
- MUST read `general/spec/agent-shorthand` and `general/spec/snippet-authoring-schema`.
- MUST produce current lossless independently reviewed units in `general/spec/agent-shorthand` notation; scope/placement per `general/spec/snippet-authoring-schema`; source prose stays authority.
- Preconditions = source repository checkout + instrukt binary; no home/publication/configuration/network needed; commit authority in source-changing authoring worktree | dedicated renewal worktree acting for maintainers.
## 1. Determine scope
- MUST run `instrukt docs units` in checkout (`--json` for program); exit 0 -> nothing to compress, stop; 3 -> stale/missing source ids, files, unit locations, digests and orphaned units; 1 -> additionally findings, repair unit findings by renewal here.
- MUST work only on named units, one per source; leave all others byte for byte unchanged.
## 2. Pending delivery
- MUST when source carries own todo's pending docs run `instrukt docs units --target <slug>` instead in todo worktree -- pending applied, delivered digest named; plain `instrukt docs units` sees that unit stale and rendering holds prose until fold.
## 3. Read source
- MUST open named file, not rendering; preserve every `@config` directive exactly; compress body after frontmatter excluding `planned` additions and taking current side of `planned-change`; for step 2 instead apply own todo's `planned` content, replacement side of its `planned-change` and companion replacing parent; `instrukt docs get <id> --target <slug>` shows delivered text with configured values resolved.
## 4. Extract
- MUST retain every behavioral rule and preserve exact source modality: `MUST`/`NEVER` for inviolable invariants only, `PREFER` for `SHOULD`/rebuttable defaults/craft preferences, `MAY` for permissions, and plain declarative form for heuristics, open questions and descriptive context rather than forcing a rule keyword onto them; retain conditions, exceptions, scope, thresholds, owners and order; deduplicate repeated rules flat retaining one-clause reason; source order, headings only for needed distinctions, ordered steps numbered.
- NEVER upgrade a `SHOULD`, default or craft preference into `MUST` or `NEVER` (`general/spec/agent-shorthand`) -- modality inflation is a fidelity defect on par with dropping an invariant.
- NEVER weaken/drop invariant for byte target, compression ratio or runtime cap (`general/principle/communication-compression`).
## 5. Notation
- MUST use `general/spec/agent-shorthand` Compressed-unit notation every line, plain ASCII; omit reasoning beyond one-clause reason, purely illustrative examples, history, See Also; no new reference, required read or directive.
## 6. Provenance
- MUST write at location named by `instrukt docs units`, exactly two frontmatter keys: `source_sha256` named digest and `model` writing model identifier (`general/spec/snippet-authoring-schema`).
## 7. Fidelity
- MUST self-check unit against prose rule by rule then have independent reviewer compare same pair: every invariant retained, no rule added, no `SHOULD`/default/craft preference upgraded to `MUST`/`NEVER`; reviewer returns concrete findings, author repairs and returns until clean, no artificial retry cap or discard-to-prose branch (`general/principle/intelligence-boundaries`).
## 8. Orphans
- MUST remove every orphan named by `instrukt docs units`.
## 9. Confirm and commit
- MUST rerun `instrukt docs units` (with `--target <slug>` for step 2); renewed sources and findings on own units absent; commit units with renderings (`pre-commit` section renders root `AGENTS.md` from commit; absent hook run `instrukt docs render` first).
## 10. Budget
- MUST separately run `instrukt docs budget` after committing units/renderings; cap overrun fails check without withholding units; return overrun for selection or prose changes, retain fidelity (`general/principle/communication-compression`).
## Recovery
- MUST on `instrukt docs units` exit 1 on own unit repair named finding (extra frontmatter key, malformed digest, added/dropped configured-value directive, absent source reference, `@exec` or `@include`) and rerun.
- MUST restart at step 1 if named digest moves -- source changed.
- MUST keep condition however long unit grows if compression would lose it.
