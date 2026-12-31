---
description: 'Read before designing, writing, moving or reviewing any test in this repository: the four questions that settle where a test belongs, what it may start, share and wait for, and its time budget.'
---

# Test Design — Policy

## Rules

### Decide before writing the test

For each test, answer these four questions first, in the design note, plan or
commit body the work already has:

1. **Which mistake in instrukt does it catch?** Name the wrong line of code and
   what someone would then see. No answer means no test.
2. **What is the smallest place that catches it?** Take the first that does:

   | The mistake is in | Test it in |
   | --- | --- |
   | a decision or text made from values | the module itself, with the values |
   | what one crate does with a real store, socket, repository or child process | `crates/<owner>/tests/` |
   | the assembled program: a command, a restart, the runner acting between its parts | `crates/instrukt-cli/tests/cases/` |

3. **Why does it need the whole program, if it does?** Name the part of the
   assembly that a smaller test leaves out. "The use case says so" is an answer
   only for the use case's one bound test.
4. **What does it share?** Look for a test that already builds this situation,
   and for one that already catches this mistake.

### Trust software we did not write

A test proves what instrukt does. That git, NATS, GitHub, Slack, T3 or Graphify
keep their promises is not ours to test.

- **The outside answer is an input.** instrukt decides something from a git,
  GitHub or NATS answer: supply the answer as a value and test the decision
  where it is made.
- **The effect on the outside is the outcome.** instrukt creates a branch,
  merges a candidate, or keeps a message across a restart: use a real
  repository or the real `nats-server`, and assert what instrukt caused there.
- **The whole program is running anyway.** It uses real git on a small
  repository, a real `nats-server` when the situation needs one, and network
  fakes for the rest (`project/instrukt/policy/testing`). They are its
  surroundings. Assert nothing about them.

### A test of the whole program is one journey

- It walks through one situation once and checks each promised outcome where it
  appears. Variations of a condition belong to the decision's own tests.
- Every command and every `tick` starts the program again. Check several
  outcomes after one tick, and tick again only when the next outcome needs it.
- It sets up one home, one repository and one runner, and keeps them. A second
  installation, home or runner needs a reason under question 3.
- Setup that several tests need is a helper of the shared harness, building only
  what the situation needs.

### Never wait for time to pass

- Wait for the thing itself: a line of output, a stored fact, a request that
  arrived. The limit on that wait is there for a broken program and is never
  part of a passing run.
- When the rule under test is about time, move the clock the program is given.
- A test that must sit out a window in the program has found a slow program.
  Repair that, or make the window a setting people can use.

### Stay within the time budget

`.config/nextest.toml` holds the time budget of a test, and the run fails a test
that exceeds it. A test that comes near it is redesigned under the questions
above. An exception there names the use case, what takes the time and why it
cannot be less.

### Example

A todo card shows "Needs you" only while someone has to act. That depends on
the kind of hold, the approval gate and the delivery status.

- **Good:** `crates/instrukt-todos/src/work/_ports.rs` has one test per
  condition, such as
  `a_condition_held_active_todo_with_an_open_approval_gate_waits_on_a_person`.
  Each builds one record and asks the rule. All of them together take
  milliseconds. The use case's bound test then needs one todo that gains the
  mark and loses it, to prove that the answer reaches the board.
- **Wasteful:** walking the whole program through every one of those conditions,
  with a tick for each. It takes thousands of git processes and catches nothing
  more.

## Rationale

Every test of the whole program pays for starting it, for its repository and for
every tick, on each run and on every computer that runs it. A small share of such
tests decides how long the whole suite takes, and a release waits for that suite.
Avoiding the cost is cheapest before the test exists.

Outside software has its own tests and its own promises. Repeating them here
costs time and finds nothing we can repair.

## Scope

Every test in this repository, by every author: a todo's owner, a builder, a
planner naming test evidence, a session answering review findings, and ad hoc
work. This is this project's fill for the test-design extension point of
`sdlc/policy/testing`. Where tests live in detail, how they are isolated and what
CI runs is `project/instrukt/policy/testing`.

## Enforcement

The test runner enforces the time budget. Review applies the rest to every added
or changed test, and returns one whose mistake a smaller place catches (`TQ-03`),
that waits on real time (`TQ-09`), or that proves outside software (`TQ-05`).

## Exceptions

None. The checks of outside software that this repository keeps are named with
their reason in `project/instrukt/policy/testing`.
