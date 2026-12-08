---
source_sha256: 9d1c199c5e90330499e4c4c23fc6f69a4b66ef1b9c269ebe1efc337f14b12d4f
model: gemini-4-neon
---
- goal = keep every position's ambient set (`index.yaml` selections and `activation_trigger` cues) minimal (`general/policy/snippet-value-contract`).
- preconditions = changing `index.yaml`, adding/changing procedure `activation_trigger`, or declaring/filling project extension point; read `general/spec/snippet-authoring-schema` for exact fields.
1. `index.yaml` ambient rules:
   - every `expanded` entry (+ full closure) and `listed` line is ambient for every session its position reaches (`docs/system/` all adopting computers, `docs/domain/<x>/` every domain entry, `docs/project/` every repo session); `agents` entry is ambient for every session of that CLI.
   - MUST add to `expanded` ONLY when every reached agent acts on it in ordinary work.
   - MUST add to `listed` ONLY when every reached agent needs to know it exists before a task names it (e.g. project extension-point fill); otherwise leave out of `index.yaml` (discoverable via `instrukt docs index`, `## See Also`, or Required reads).
   - keep ADRs, feature specs, subsystem designs, reference specs, and triggered procedures outside `listed`; keep every `listed` id outside `expanded` closure; `agents` entry = `policy` snippet correcting one CLI default; NEVER edit generated docs index.
2. project baselines (`docs/project/index.yaml`) = `expanded` for what every agent landing in repo needs every run; `listed` only for extension-point fills and rare ambient pointers; leave rest out for `instrukt docs index`; rendering owned by `general/policy/agent-artifact-governance`.
3. project extension points = if general procedure must vary per project, declare fixed name and purpose in general procedure (single owner), carry no project-specific content, instruct reading fill (`general/policy/referencing-doc-snippets`), report when absent; project fill uses declared name and is listed in `docs/project/index.yaml` (`listed` if only that procedure needs, `expanded` only if all agents every run).
4. `activation_trigger` = add ONLY when agent must self-recognize procedure from user intent or situation; names that exact moment and nothing wider; NEVER for procedures reached only via workflow, dispatcher or another procedure.
5. ambient additions/promotions require independent review (`general/policy/documentation-discipline`); MUST run `instrukt docs validate`, `instrukt docs units`, `instrukt docs budget`, and read-only check mode of `instrukt docs render` (see its help) before commit.
- recovery = on closure overlap or budget overrun, demote non-ambient entries out of `index.yaml` or tighten triggers before committing.
