---
source_sha256: dff79b01f5c55d7915c4045d1e48232323562b2a7b7f4544fc484d5074d263f5
model: gemini-4-neon
---
- goal = execute authorized `kind=task` against durable `task-plan`, continuity via `log`, predictable workspace outputs and task-record outcome per firing; non-SDLC, no build/review/finalize/repository commit or implementation.
- preconditions = prepared, authorized, not held `kind=task`; eligible runner occurrence under `runner.autostart` (boolean | per-kind map) | deliberate dispatch; due time not authorization/pickup policy; human approved plan against current `input`, creation alone authorizes nothing; `task-plan` exists, `log` may hold prior firing evidence; recorded session binding/current firing available; runner never refires in-flight occurrence, failed dispatch not fired.
## Steps
### 1. Stamp start then read evidence
- MUST `instrukt todo stamp {slug} --task-firing-started --occurrence <occurrence>` using opening message `occurrence:` value; preserve recording failure, failed stamp not completion evidence.
- MUST read task record and `log` for prior outcomes/continuity; never repeat completed occurrence or manufacture another scheduled instant on resumed/fresh execution.
### 2. Read plan
- MUST read `task-plan` and current `input`; approved plan governs output, operations, handoff, timing, log; human approval never inferred from agent suggestion/schedule.
### 3. Execute firing
- MUST execute plan with available capabilities, method unbounded (query, services, research, content); plan bounds outcome, no fixed menu; repository implementation outside task kind.
### 4. Handoff
- MUST report to person/channel/external recipient via appropriate available capability iff plan directs; silent plan -> no outward send.
- MUST filesystem outputs under `{project_root}/.instrukt/workspace/{slug}/`, reuse across firings, organize per plan incl. dated subfolders for distinct snapshots; record references on task.
### 5. Durable record
- MUST append concise dated `log` entry: firing acts, output refs, recoverable obstacles, scheduled instant satisfied; preserve platform-written firing entries verbatim in place; record/outputs carry continuity across executions.
### 6. Lean log
- MAY summarize older own entries when useful; NEVER roll up, rewrite, reorder or remove recorded firing lines.
### 7. Outcome
- MUST `instrukt todo stamp <slug> --task-outcome success|error --occurrence <occurrence> [--reason <text>]` bound to this execution; `success` iff authorized intent achieved; `error` with reason iff blocked.
- success = one-shot delivered | recurring occurrence recorded, task stays live; error = hold with reason, unresolved evidence in session; worked-around recoverable obstacle not error; turn without required record evidence incomplete, not success.
### 8. Resolve then rest
- MUST after success end execution; runner owns next due occurrence/recorded-session reuse under continuity contract; held task never refires.
- MUST resolve error with responsible agent owner; missing intent/human-owned decision -> ask here and leave thread waiting as `needs-input`; failed task without waiting thread = anomaly.
- runner MAY notify session reference only, never content; task runner never invokes separate notification command.
## Recovery
- MUST absent/unreadable plan -> `instrukt todo stamp <slug> --task-outcome error --reason <text>` with blocker, never improvise; preserve session for recovery.
- MUST capability failure recover within plan where possible; intent unachievable -> `instrukt todo stamp <slug> --task-outcome error --reason <text>`, never fabricate success; technical failure alone does not make human owner.
- MUST failed outcome write retain execution/evidence; unrecorded outcome establishes no completion; runner one-send recovery for missing evidence, continued absence anomaly.
- MUST ambiguous handoff send nothing beyond plan sanction, record result/refs, ask genuinely missing intent here; no notification substitutes for question.
- outputs = updated `log`, workspace deliverables, firing outcome, waiting session for human question | anomaly reference for unattended failure subject to runner notification policy.
- NEVER confuse prior conversation with remembered execution, start stamp with completion, recurrence with permission to repeat in-flight firing; ordinary human interaction stays session thread, never outward send beyond plan sanction.
