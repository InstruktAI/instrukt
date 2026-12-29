---
description: Find out by doing it whether this computer can do a project's work, install what is missing within limits, and record the result for the computers that hand it todos.
visibility: local
role: build-preparer
subscriptions:
  - runner.build_readiness_owed
subscription_home: platform
subscription_identity: subject
interruptible: false
---

# Build Readiness — Procedure

## Required reads

- general
- [general/procedure/event-handling/overview](../../general/procedure/event-handling/overview.md)
- [sdlc/policy/live-verification](../policy/live-verification.md)

## Goal

It is known whether this computer can do the work of one project, because the
work was done here once: its code was fetched, built, tested and verified. The
computers that hand out todos read the recorded result and choose by it.

## Preconditions

- The runner delivered `runner.build_readiness_owed` with a project, a reason
  and, where it is known, the project's repository.
- This computer is a build computer: its developer lets todos of their other
  computers run here.

## Steps

1. Read the event and the present result with `instrukt fleet readiness`. When
   a result was recorded after this event, the event is answered.
2. Find the project's checkout among the runtime's projects on this computer.
   Without one, clone the repository the event names beside the computer's
   other projects, register it in the runtime, and publish it with
   `instrukt sync`. With no repository named, or no access to it, record that in step 9.
3. Fetch, and work in a one-off worktree of the current default branch.
4. Establish what the project needs from its own files and documentation: its
   toolchain and tool versions, the commands that install, build, lint, test
   and verify it, and the services those use. Note which files state this. They
   are what the result depends on.
5. Install what is missing, at the versions the project states. Development
   tools that install without this computer's password are yours to install.
   Leave settings, services and versions that other projects here use as they
   are.
6. Do the work once: install, build, lint, run the whole test suite, and
   exercise the product as the project's verification substrate describes. Heavy
   work waits while the computer is busy with its owner's work.
7. Judge what a failure says about the computer. Run a failing test again
   alone. One that passes alone, or that fails on the project's own continuous
   integration as well, says something about the project: report it as
   `sdlc/policy/todo-creation-discipline` directs, and leave it out of the
   result.
8. Check that agents can work here too: a model of the project's
   `todo-owner` role is available (`instrukt agents availability`), and
   `instrukt config validate` accepts the configuration in the project's
   checkout. A finding that only todos recorded on this computer need, such as
   missing `llm.screening`, is no obstacle: the todos that run here are recorded
   elsewhere. `instrukt fleet members` answers from this conversation, which
   shows that a session here reaches the todos' home. Where an outbound filter
   holds a connection back, follow `sdlc/procedure/network-access-rules`.
9. Record the result, from the worktree:
   - The computer can do the work: `instrukt fleet ready`, naming the files of
     step 4.
   - It cannot: `instrukt fleet not-ready` with the obstacle in one line that
     the project's developer can act on, naming the same files; without the
     project's code, naming the project instead.
10. When a password, a licence, an account or a secret stands in the way, first
    record that the computer is not ready. Then ask its owner in this
    conversation and alert them as
    `general/procedure/event-handling/overview` describes. Continue at step 5
    once they provided it.
11. Remove the worktree and what the build left behind. Keep the project's
    checkout and the tools.

## Outputs

- One recorded result for the project on this computer.
- The tools the project needs, installed.
- A report of what was installed, what ran with which outcome, and what stands
  in the way.

## Recovery

- An interrupted check continues from what is installed. Repeat the work of
  step 6 as a whole, since a result stands for one complete run.
- When the default branch moved meanwhile and the files of step 4 changed,
  repeat from step 4 before recording.
- A check without a result is asked for again after six hours, once a todo of
  the project comes up. Continue then from what is recorded in this
  conversation.
- When the result cannot be recorded, report the command's answer. Until a
  result is there, no todo of the project starts here.

## Discipline

The failure mode is a result that follows from what is installed instead of
from work that was done, or that blames the computer for a test that fails under
load. Both send todos to the wrong place.
