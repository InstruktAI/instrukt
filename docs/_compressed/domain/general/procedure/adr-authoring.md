---
source_sha256: 614846835a6bb2822c7ddab43be3b6239dfb6152cc1069f07d2b06829407a2e2
model: gemini-4-neon
---
- Required reads = [general/policy/adr-discipline](../policy/adr-discipline.md).
- ADR = atomic discoverable frozen decision timeline report: one non-trivial contestable decision, context/forces at time, choice, consequences; no reasoning logs in primary artifacts.
- NEVER edit ADR body after authoring, cite later ADR in body, name work/todo/slug/`delivered_by`/delivery/TBD; earlier ADR references MAY support decision; sole forward link = later `## Status` supersession pointer.
- cohesive cross-referencing contract = spec/domain doc; constituent individual decisions each standalone ADR.
- preconditions = non-trivial decision committed to docs/agent artifacts/architecture (future agent asks why); read ADR discipline and snippet schema `adr` type; inspect highest number and increment.
## Steps
1. MUST list `docs/project/adr/`, highest `NNNN-` -> `NNNN+1` zero-padded 4 digits.
2. MUST choose short action-oriented decision kebab-case title.
3. MUST create `docs/project/adr/NNNN-kebab-case-title.md` with only frontmatter `visibility: internal`, `number: NNNN`, `date: YYYY-MM-DD`, `description: <one-line summary of the decision>`; NEVER author `id`, `type`, `domain`, `scope` (path-derived).
4. MUST write H2 in order: `## Context` brief factual situation/goal/constraints/forces not conversation history; `## Decision` active voice choice, one paragraph or tight list, reflected in justified artifact; `## Consequences` positive/negative, easier/harder/precluded/invariants; PREFER `## Alternatives Considered` honest paths and reasons rejected, never retroactive justification; omit fresh `## Status` (absence live accepted).
5. MUST sanity-check decision reevaluable, negative consequences included, filename/path-derived id and `number` match, correct date ISO-8601; if project domain specs follow `sdlc/spec/domain-spec`, same commit list ADR in governing context domain spec | context map if cross-cutting.
6. MUST reversal/narrowing = new ADR; NEVER delete prior ADR or change its body; only set older `## Status` to `Superseded by ADR-NNNN` | `Superseded in part by ADR-NNNN` (one clause naming part) | `Deprecated`; relationship reasoning in new ADR backward reference.
- MUST before completion check filename `NNNN-kebab-case-title.md`, number/date, Context/Decision/Consequences, exactly one decision, only earlier references, no work, decision not question/narrative, both consequence directions, no prior body edits.
- MUST name pressure and known costs where applicable, write for future agent lacking context, not self-defense.
- output = `docs/project/adr/NNNN-<title>.md` with required sections, optional Alternatives Considered, Status only later.
- MAY correct wrong number by rename/update frontmatter `number` (id re-derived) AND references in other ADRs/snippets.
- MAY retroactively write missing ADR; `date` actual decision date not writing date, note retroactive nature in Context.
