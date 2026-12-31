---
source_sha256: 62a1c245563fff6c5e2e024e7012fbc04e5986373cbe4a8a9cacc5bce1585354
model: claude-opus-5-6
---
## Decide before writing the test
- MUST answer four questions per test first, in the design note, plan or commit body the work already has:
1. Which mistake in instrukt does it catch: wrong line of code and what someone would then see; no answer -> no test.
2. Smallest place that catches it, first that does: decision or text made from values -> the module itself, with the values | one crate with a real store, socket, repository or child process -> `crates/<owner>/tests/` | assembled program (command, restart, runner acting between its parts) -> `crates/instrukt-cli/tests/cases/`.
3. Why the whole program, if it does: name the part of the assembly a smaller test leaves out; "the use case says so" answers only for the use case's one bound test.
4. What it shares: look for a test already building this situation and one already catching this mistake.

## Trust software we did not write
- a test proves what instrukt does; that git, NATS, GitHub, Slack, T3 or Graphify keep their promises is not ours to test.
- MUST outside answer is an input to an instrukt decision -> supply the answer as a value, test the decision where it is made.
- MUST effect on the outside is the outcome (branch created, candidate merged, message kept across a restart) -> real repository | real `nats-server`, assert what instrukt caused there.
- whole program running anyway = real git on a small repository, real `nats-server` when the situation needs one, network fakes for the rest (`project/instrukt/policy/testing`); surroundings, assert nothing about them.

## A test of the whole program is one journey
- MUST walk one situation once, checking each promised outcome where it appears; variations of a condition belong to the decision's own tests.
- MUST check several outcomes after one tick and tick again only when the next outcome needs it -- every command and every `tick` starts the program again.
- MUST set up one home, one repository and one runner and keep them; a second installation, home or runner needs a reason under question 3.
- setup several tests need = helper of the shared harness, building only what the situation needs.

## Never wait for time to pass
- MUST wait for the thing itself (line of output, stored fact, request that arrived); the limit on that wait is for a broken program, never part of a passing run.
- MUST rule under test is about time -> move the clock the program is given.
- MUST test that must sit out a window in the program -> repair the slow program | make the window a setting people can use.

## Stay within the time budget
- `.config/nextest.toml` holds a test's time budget; the run fails a test that exceeds it.
- MUST redesign a test that comes near it under the questions above; an exception there names the use case, what takes the time and why it cannot be less.

## Example
- todo card "Needs you" depends on kind of hold, approval gate and delivery status. Good: `crates/instrukt-todos/src/work/_ports.rs`, one test per condition such as `a_condition_held_active_todo_with_an_open_approval_gate_waits_on_a_person`, each building one record and asking the rule, all in milliseconds; the bound test then needs one todo that gains and loses the mark, proving the answer reaches the board. Wasteful: whole program through every condition with a tick each -- thousands of git processes, nothing more caught.

- scope = every test in this repository by every author: todo's owner, builder, planner naming test evidence, session answering review findings, ad hoc work; this project's fill for the test-design extension point of `sdlc/policy/testing`; detailed test locations, isolation and what CI runs = `project/instrukt/policy/testing`.
- enforcement = test runner enforces the time budget; review applies the rest to every added or changed test and returns one whose mistake a smaller place catches (`TQ-03`), that waits on real time (`TQ-09`), or that proves outside software (`TQ-05`).
- exceptions = none; checks of outside software this repository keeps are named with their reason in `project/instrukt/policy/testing`.
