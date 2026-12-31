---
source_sha256: 361a1b3dc1fde2c9fc2cf13d90c3779aaa91781afe81d5f136790922ce9b9cdb
model: gemini-4-neon
---
- goal = current understanding findable and continuable via one entry document and linked topical files with source and contributor provenance (`general/principle/intent-first-documentation`).
- preconditions = material belongs in workspace under [general/spec/living-workspaces](../spec/living-workspaces.md); assignment admits project or global scope used; procedures opting into reusable on-demand working scripts (primarily company procedures handling recurring external formats) use `general/procedure/working-tools` in their home's `tools` workspace instead of this research-and-extraction procedure, and in software projects durable project automation belongs in the project's Git repository rather than a local workspace.

## Steps

- MUST apply configured action values to identified assignment and session.

<!-- @config: runtime.read_thread -->

1. MUST read `instrukt workspace` help; choose subject's scope, use `instrukt workspace list` before creating, inspect candidate with `instrukt workspace show`; join existing with `instrukt workspace init` | initialize with title and summary if absent; reuse relevant listing tags; keep required workflow deliverables in owning artifact store (`general/spec/living-workspaces`).
2. MUST in workspace recording human intent read Last agreed first; work from covered records unchanged; first non-author session receiving open record compares once to actual originating conversation and records result under Last agreed (`general/policy/human-contract`); unavailable source -> leave record open, report gap to originating session, continue unaffected work; context resumption -> continue from Last agreed without repeating covered entry checks.
3. MUST maintain conventional entry using native tools; read existing files before editing; concise map linking detailed topical files rather than duplicating; include following where present, omit empty sections.
- Purpose = subject and outcome served.
- Last agreed = covered intent records, receiving session and date of entry check, written contract commit and independent review; later records listed as open.
- Grounding = state and solution sources, name ungrounded claims (`general/principle/grounding`).
- Participants = session identity, agent/model, role and contributions; MUST consult contributor conversation via configured read operation when reasoning needed, report unavailable evidence (`general/concept/lineage-vs-authorship`).
- Files = links and purposes, current, superseded and extracted material.
- Human statements = dated intent and constraints with qualifications, distinguish exploration, suggestions and decisions.
- Agent conclusions = evidence-backed findings and recommendations, distinct from human statements (`general/policy/human-contract`).
- Decisions and open questions = grounds, status, agreeing participants, known owner; agreement follows `general/principle/attunement`.
- Withdrawn conclusions = what retracted, by whom and why.
- Extracted results and related work = canonical destinations and links to related workspaces.
4. MUST name topical files for subjects, revise in place and update map as findings change; preserve predecessor only when useful with explicit superseding link; separate human statements from agent derivations in supporting files too (`general/principle/intent-first-documentation`).
5. MUST change envelope via `instrukt workspace update`; share workspace address with collaborators, who inspect entry and add contributor provenance before authoring; visual material follows `general/procedure/visualizing-for-humans`; HTML view optional supporting material, native documents authoritative.
6. MUST extract agreed knowledge selectively following canonical destination's owning procedure and `general/procedure/doc-snippet-authoring` for documentation; record resulting snippet identities and commits in map; record extraction in workspace source record via `instrukt workspace record` (`general/spec/source-records`); archive via `instrukt workspace update` when active work ends; recovery and explicit removal via `instrukt workspace` (`general/spec/living-workspaces`).

## Outputs

- output = one discoverable workspace with entry linking current subject knowledge, supporting evidence, provenance, open questions and extracted results.

## Recovery

- MUST on scope or capability refusal return diagnostic to dispatcher; keep unaffected work in admitted scope (`general/principle/trust-and-guardrails`).
- MUST if entry incomplete reconstruct map from existing files, record unknown attribution as unknown, never guess.
- MUST if session narrative displaces knowledge retain substantive findings, consequences and evidence in topical files; execution bookkeeping in session or workflow record (`general/spec/living-workspaces`).
- MUST if later human input contradicts covered record record new open intent, preserve covered record (`general/policy/human-contract`).
