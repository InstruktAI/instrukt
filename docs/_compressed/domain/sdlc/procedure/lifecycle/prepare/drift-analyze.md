---
source_sha256: 587507a94935f905a6ba7417fe2417ea0fa20d1aec9154aa6af7a79920740426
model: gpt-6.2-astra
---
- preconditions = active undelivered slug; factual ledger identifies pending artifacts and evidence classes. Preparation hold and work-entry return use identical per-class judgment and per-artifact stamp. Individual command help = `instrukt <command> -h`.
### 1. Identify pending artifacts and classes
- MUST read `instrukt todo show {slug} --json`; enumerate every pending class per artifact -- collapsed status shows only most blocking.
- code = `codebase_sha_at_write` vs current `origin/main` HEAD within `referenced_paths`.
- upstream-artifact = persisted `upstream_digests` (spec name `upstream_artifact_digests`) vs each named upstream artifact's current digest.
- owned-snippet = `owned_snippet_digests` vs current digest of each snippet owned by todo via write-time `delivered_by` membership.
- upstream-snippet = `referenced_snippet_digests` vs current digest of non-owned snippets referenced by validator-accepted inline references under `general/policy/referencing-doc-snippets`, mapped to canonical ids.
- dependency-artifact = `dependency_artifact_digests` vs current digests of each recorded dependency's intent and prepared artifacts while undelivered and still in `after`.
### 2. Assess each pending (artifact, class)
- MUST read `instrukt todo artifacts read {slug} <artifact>` and class provenance from `instrukt todo show {slug}`; inspect actual scoped change.
- MUST code: `git fetch origin main` -> `git log <codebase_sha_at_write>..origin/main -- <referenced-paths>` and `git diff <codebase_sha_at_write>..origin/main -- <referenced-paths>`. Compare to `origin/main`, never local HEAD. For deleted/renamed paths inspect code: lost relied-on surface substantive; behavior-preserving rename may be cosmetic.
- MUST upstream-artifact: `instrukt todo artifacts read {slug} <upstream>` at current digest; compare recorded digest's content -- mismatch already detected, judge impact on this artifact.
- MUST owned-snippet: read each current body via `--target {slug}` (default omits pending body); inspect edit via `git log --follow -p <codebase_sha_at_write>..origin/main -- <snippet-file>`; judge change, including sibling edits, against this artifact's reliance.
- MUST upstream-snippet: read each current non-owned body; add `--target <owner-slug>` when `instrukt docs index` shows another delivering todo. Read history as for owned-snippet; assess referenced contract.
- MUST dependency-artifact: read each moved artifact via `instrukt todo artifacts read <dependency> <artifact>`, never rely on plan's account. Dependency artifact itself pending drift -> use dependency Todo's newest intent. Check every task premise, ordering and file-overlap claim: any invalid -> substantive; all hold -> cosmetic.
- cosmetic = actual changed evidence leaves intent and claims valid. Substantive = wrong claims, absent relied-on surface or grounding no longer matches reality; owning layer re-derives.
- MUST assess exact current evidence for every pending class; record unavailable baseline SHA/digest/snippet or unresolved reference and evidence assessed. Missing history alone neither matching digest nor automatic substantive; age alone never triggers drift. Cosmetic only if claims still hold; insufficient evidence for clean classification -> record gap and stamp substantive.
### 3. Stamp verdict per artifact
- MUST stamp once per artifact, naming every evaluated class and its finding in reason: all cosmetic -> `instrukt todo stamp {slug} --drift-reviewed <artifact> cosmetic <reason>`; any substantive -> `instrukt todo stamp {slug} --drift-reviewed <artifact> substantive <reason>`. Substantive clears artifact and every downstream review verdict.
- evidence anchor = record-writing boundary captures assessed artifact, current code, upstream artifacts, snippets, dependency evidence and unavailable provenance/unresolved references at stamp; supply judgment and reason, never invented provenance flags.
- cosmetic stamp = settles unchanged anchored evidence including unresolved condition; movement on any anchored dimension -> lazy expiry at future derivation and re-assessment. Substantive -> owning layer (intake, architecture, diagnosis, plan) re-derives; fresh artifact write clears stamps.
### 4. Continue from updated ledger
- MUST once each pending artifact carries `--drift-reviewed <artifact> cosmetic|substantive <reason>` re-read `instrukt todo show {slug} --json` and continue under `sdlc/procedure/lifecycle/overview`: proceed when all cosmetic, or re-derive invalidated preparation layer(s) (re-engaging human approval on substantive `prd` drift) before crossing build entry.
- MUST finish classifying and stamping every pending artifact before rewriting prepare artifacts or crossing build entry.
