---
source_sha256: 14576f28a13789c7c0602a4dee8f8196582e13212a356ac2aa3c31739b1f509a
model: gpt-6.3-astra
---
- goal = keep every position's ambient set (`index.yaml` selections and `activation_trigger` cues) minimal (`general/policy/snippet-value-contract`).
- preconditions = changing `index.yaml`, adding/changing/removing/relying on procedure `activation_trigger`, or declaring/filling project extension point; read `general/spec/snippet-authoring-schema` for exact fields.
1. MUST start at reader entry, verify caller reached. Use `## Required reads` for every-run prerequisites, direct reader by id at decision for branch-only detail, index for whole position's needs before task known.
- every `expanded` entry (+ full closure) and `listed` line is ambient for every session its position reaches (`docs/system/` all adopting computers, `docs/domain/<x>/` every domain entry, `docs/project/` every repo session); `agents` entry is ambient for every session of that CLI.
- MUST add to `expanded` ONLY when every reached agent acts on it in ordinary work.
- MUST add to `listed` only when every reached agent needs to know reference exists before task names it. Leave optional background to `instrukt docs index` or `## See Also`.
- keep ADRs, feature specs, subsystem designs, reference specs, and triggered procedures outside `listed`; keep every `listed` id outside `expanded` closure; `agents` entry = `policy` snippet correcting one CLI's observed default; NEVER edit generated docs index.
2. project baselines (`docs/project/index.yaml`) = `expanded` for what every agent landing in repo needs every run; `listed` only for extension-point fills and rare ambient pointers; leave rest out for `instrukt docs index`; rendering owned by `general/policy/agent-artifact-governance`.
3. project extension points = if general procedure must vary per project, declare fixed name and purpose in general procedure (single owner), carry no project-specific content, instruct reading fill (`general/policy/referencing-doc-snippets`), report when absent; project fill uses declared name and is listed in `docs/project/index.yaml` (`listed` if only that procedure needs, `expanded` only if all agents every run).
4. MUST omit `activation_trigger` unless reader must independently recognize a distinct operation otherwise missed. Identify outcome, exact request or situation and why existing caller or narrower instruction cannot deliver it. Omit if any missing -- every reader of position sees cue (`general/policy/snippet-value-contract`).
- MUST put rules needed before choosing an action at that choice.
- NEVER add cue for work reached only via workflow, dispatcher, schedule, event or parent procedure. Separate on-demand use MUST independently pass same test.
- MUST exclude nearby requests for other outcomes. Before withdrawal preserve every needed route incl. availability in skills relying on procedure.
5. ambient additions/promotions require independent review (`general/policy/documentation-discipline`); MUST run `instrukt docs validate`, `instrukt docs units`, `instrukt docs budget`, and read-only check mode of `instrukt docs render` (see its help) before commit.
- MUST on closure overlap or budget overrun remove redundant entries or narrow cues, then recheck each affected reader reaches required work before commit.
