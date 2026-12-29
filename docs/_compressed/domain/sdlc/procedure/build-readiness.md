---
source_sha256: 71c0b77d3a50f7844b29810871af955bcd4c4e9ea0888270bbc0210089ed2ea7
model: claude-opus-5-6
---
- goal = known whether this computer can do one project's work because the work was done here once: code fetched, built, tested, verified; computers handing out todos read the recorded result and choose by it.
- preconditions = runner delivered `runner.build_readiness_owed` with project, reason and, where known, project's repository; this computer is a build computer: its developer lets todos of their other computers run here.
## Steps
1. MUST read event and present result via `instrukt fleet readiness`; result recorded after this event -> event is answered.
2. MUST find project's checkout among the runtime's projects on this computer; none -> clone the repository the event names beside the computer's other projects, register it in the runtime, publish with `instrukt sync`; no repository named | no access -> record that in step 9.
3. MUST fetch, work in a one-off worktree of current default branch.
4. MUST establish project's needs from its own files and documentation: toolchain and tool versions, commands that install, build, lint, test and verify, services those use; note which files state this -- the result depends on them.
5. MUST install what is missing at versions the project states; MAY install development tools that install without this computer's password; leave settings, services and versions other projects here use as they are.
6. MUST do the work once: install, build, lint, whole test suite, exercise product as project's verification substrate describes; heavy work waits while the computer is busy with its owner's work.
7. MUST judge what a failure says about the computer: run failing test again alone; passes alone | fails on project's own continuous integration as well -> says something about the project: report per `sdlc/policy/todo-creation-discipline`, leave out of the result.
8. MUST check agents can work here: a model of project's `todo-owner` role available (`instrukt agents availability`), `instrukt config validate` accepts configuration in project's checkout; finding only todos recorded on this computer need (e.g. missing `llm.screening`) = no obstacle -- todos that run here are recorded elsewhere. `instrukt fleet members` MUST answer from this conversation -- shows a session here reaches the todos' home; outbound filter holds a connection back -> `sdlc/procedure/network-access-rules`.
9. MUST record result from the worktree: can do the work -> `instrukt fleet ready` naming files of step 4; cannot -> `instrukt fleet not-ready` with obstacle in one line the project's developer can act on, naming same files; without project's code, naming the project instead.
10. MUST when password, licence, account | secret stands in the way first record not ready, then ask owner in this conversation and alert them per `general/procedure/event-handling/overview`; continue at step 5 once provided.
11. MUST remove worktree and build leftovers; keep project's checkout and tools.
- outputs = one recorded result for the project on this computer; needed tools installed; report of what was installed, what ran with which outcome, what stands in the way.
## Recovery
- interrupted check continues from what is installed; MUST repeat step 6 work as a whole -- a result stands for one complete run.
- MUST when default branch moved meanwhile and files of step 4 changed repeat from step 4 before recording.
- check without result is asked for again after six hours once a todo of the project comes up; MUST then continue from what is recorded in this conversation.
- MUST when result cannot be recorded report the command's answer; until a result is there no todo of the project starts here.
- failure mode = result that follows from what is installed instead of work that was done, or that blames the computer for a test failing under load -- both send todos to the wrong place.
