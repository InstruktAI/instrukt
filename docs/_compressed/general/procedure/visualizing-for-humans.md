---
source_sha256: 408018e0e7eaa04e7afb31e9f9d169a30072f5a704b9c9ea5040c63e780fc419
model: gpt-6.2-sol
---
- goal = cheapest sufficient rendered picture readable on human's device incl. phones; agent authors, human reads/reacts; charts/data viz out of scope.
- preconditions = known question or ask before drawing; grounded material, never draw unverified structure.
## Steps
1. MUST name question (wiring, sequence/passed data, decision, states, ownership); ask if unclear rather than default boxes/lines.
2. MUST relations determine arrangement -> Mermaid (sequence/decision/state/dependency/entity); arrangement itself information (containment/zones/adjacency/relative size/peers) -> hand-placed canvas only step 5 test; enumeration -> markdown table (ownership/layers/gates).
3. PREFER Mermaid; source artifact fenced block in owning document | `.mmd` beside work; prefer `LR` vs `TD` for long decision chains/vertical sprawl.
4. MUST deliver rendered: settled one-off self-contained HTML inline visual where runtime offers; moving/revisited/extended material -> living workspace page (`general/procedure/living-workspace`), `index.html` links pages, static web server on workspace folder where runtime exposes local servers; revision + refresh; retain source in place; deliver openable result never remote path or install/learn requirement.
5. MUST before canvas server test BOTH arrangement contains meaning not in relations AND person will actually manipulate shapes; request words collaborate/scratchpad/whiteboard/diagram insufficient; viewer-only -> Mermaid; if test passes use available canvas, retain editable source beside shared working material.
6. MUST revise from human prose: show -> react -> agent reauthor/rerender; NEVER wait for human drawing or assume tool learning.
7. NEVER promote by default; picture aid not contract; durable material follows owner's doc rules, Mermaid source inside snippet, exploratory renders living workspace.
- outputs = rendered cheapest sufficient form inline one-off | served living page; source owning snippet | workspace.
## Recovery
- Mermaid parse failure -> simplify labels first (parentheses, `+`, `--` in message text).
- hand placements collide/coordinates need tuning -> Mermaid.
- subgraphs cannot express containment/adjacency -> rerun step 5 before canvas.
- human got source (raw table/Mermaid/path) -> render per step 4.
- repeatedly revised inline material -> living workspace served page.
- canvas server started without test -> stop, deliver Mermaid, clean workspace.
