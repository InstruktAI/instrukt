---
source_sha256: e278208266ed124ec9970e56aaf6217a8cdbea0f51a9853ea98f2bdfc2cc3db9
model: gpt-6.3-astra
---
- goal = execute authorized `kind=task` against durable `task-plan`, continuity via `log`, predictable workspace outputs and task-record outcome per firing; non-SDLC, no build/review/finalize/repository commit or implementation.
- preconditions = prepared, authorized, unheld task; you wrote human-approved current plan directly | delegated; settlement, completed preparation attempt and approval elsewhere preserve responsibility. NEVER delegate execution. Runner applies pickup controls, all prerequisite deliveries and optional schedule; request or wake alone grants nothing.
## Steps
### 1. Verify run before acting
- MUST use runner assignment slug/occurrence, read `instrukt todo show {slug}` and `log` if present; match task, plan version and `occurrence:` to this session's outstanding run. Stop on hold, changed authority, conflicting claim or completed occurrence.
- MUST `instrukt todo stamp {slug} --task-firing-started --occurrence <occurrence>` using supplied instant; refusal -> preserve evidence and stop. Repeated start confirms same run only.
### 2. Read plan
- MUST read `task-plan` and current `input`; approved plan governs output, operations, handoff, timing, log; human approval never inferred from agent suggestion/schedule.
### 3. Execute firing
- MUST execute plan with available capabilities, method unbounded (query, services, research, content); plan bounds outcome, no fixed menu; repository implementation outside task kind.
- MUST on resumption recheck Step 1, reconcile prior effects with log/outputs/destination, reuse operation identity where supported, continue unfinished work only. Uncertain effect -> preserve evidence, resolve before retry. Ask for needed human input here, wait with run open and resume here on answer.
### 4. Handoff
- MUST report to person/channel/external recipient via appropriate available capability iff plan directs; silent plan -> no outward send.
- MUST filesystem outputs under `{project_root}/.instrukt/workspace/{slug}/`, reuse across firings, organize per plan incl. dated subfolders for distinct snapshots; record references on task.
### 5. Durable record
- MUST append concise dated `log` entry: firing acts, output refs, recoverable obstacles, occurrence satisfied; preserve platform-written firing entries verbatim in place; record/outputs carry continuity across executions.
### 6. Lean log
- MAY summarize older own entries when useful; NEVER roll up, rewrite, reorder or remove recorded firing lines.
### 7. Outcome
- MUST `instrukt todo stamp <slug> --task-outcome success|error --occurrence <occurrence> [--reason <text>]` bound to this execution; `success` iff authorized intent achieved; `error` with reason iff blocked.
- success = one-shot delivered | recurring occurrence recorded, task stays live; error = hold with reason, unresolved evidence in session; worked-around recoverable obstacle not error; turn without required record evidence incomplete, not success.
### 8. Resolve then rest
- after success MAY settle; runner wakes same conversation for next due occurrence; held task never refires.
- MUST resolve error with responsible agent owner; missing intent/human-owned decision -> ask here and leave thread waiting as `needs-input`; failed task without waiting thread = anomaly.
- runner MAY notify session reference only, never content; NEVER invoke separate notification command.
## Recovery
- MUST absent/unreadable plan -> `instrukt todo stamp <slug> --task-outcome error --occurrence <occurrence> --reason <text>` with blocker, never improvise; preserve session for recovery.
- MUST capability failure recover within plan where possible; intent unachievable -> `instrukt todo stamp <slug> --task-outcome error --occurrence <occurrence> --reason <text>`, never fabricate success; technical failure alone does not make human owner.
- MUST failed outcome write retain execution/evidence; unrecorded outcome establishes no completion; runner one-send recovery for missing evidence, continued absence anomaly.
- MUST ambiguous handoff send nothing beyond plan sanction, record result/refs, ask genuinely missing intent here; no notification substitutes for question.
- outputs = updated `log`, workspace deliverables, firing outcome, waiting session for human question | anomaly reference for unattended failure subject to runner notification policy.
- NEVER confuse prior conversation with remembered execution, start stamp with completion, recurrence with permission to repeat in-flight firing; ordinary human interaction stays session thread, never outward send beyond plan sanction.
