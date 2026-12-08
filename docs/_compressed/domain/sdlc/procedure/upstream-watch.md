---
source_sha256: 21614ce78fa1a089b555637ad249db5bcd5cff57dcf6235d490dc67a89dbe311
model: gemini-4-neon
---
- goal = assess upstream changes against project contracts, route warranted work to owning delivery path, report assessment/disposition.
- preconditions = runner delivered `runner.upstream_changed` for project, remote, ref, observed revision; project checkout and relevant upstream history accessible.
## Steps
1.
- MUST read event project, remote, ref, revision; read project extension fill if present using id from project baseline; absent fill -> report absence and ground assessment in available project contracts + dependency evidence.
2.
- MUST inspect upstream change against affected project contracts incl. language-specific contracts engaged; establish changed consumed surfaces and needed adaptation (if any); fork reconciliation -> identify local modifications to preserve.
3.
- MUST apply admission, evidence, duplicate checks before filing/amending work (`sdlc/policy/todo-creation-discipline`); reconcile repeated events with existing work; record observed revision, affected contracts, bounded outcome in appropriate artifact; file warranted work via admitted route, else record no-change disposition in report.
4.
- MUST route admitted work via owning project's normal preparation, build, independent review, integration; carry fork-preservation requirements into work; report assessment, disposition, routed work addresses, upstream revision.
- MUST reach human only for reserved input/exposure (`general/policy/human-contract`), continue settled work while that part open.
## Project extension point
- `project/<slug>/spec/upstream-watch-focus` = upstream dependencies, consumed surfaces and project contracts to assess.
- outputs = report naming observed revision, project focus used | absence, affected contracts, assessment/disposition; existing/newly admitted work addresses + routing incl. fork-preservation requirements.
## Recovery
- MUST if history, checkout | declared focus fill unreadable report missing evidence + unfinished assessment.
- MUST if equivalent work exists use admitted amendment | routing path and report address.
- MUST report remaining human-owned question + affected work portion under `general/policy/human-contract`.
