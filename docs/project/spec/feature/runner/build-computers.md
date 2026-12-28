---
description: Whole todos run on other computers a developer designates — how a computer is chosen, how it becomes ready for a project, and what happens to its todos when it goes away — while each todo keeps one record on its home computer.
visibility: internal
delivered_by:
  - run-todos-on-linked-computers
---

# Build Computers — Spec

## What it is

A developer with more than one computer lets others do the work of their todos.
A todo runs as a whole on one computer: its orchestrator and every worker, in
one checkout. Its record, its reflection to GitHub and its integration stay
where they were, so the developer follows and approves work in one place
wherever it runs.

- A todo's **home computer** is the one whose work record holds it. Being home
  is a property of each todo, not a kind of computer.
- A **build computer** is a computer its developer designated to run todos of
  other home computers.

## Canonical fields

### Taking part

- A developer designates a build computer with one setting on that computer. It
  is off by default. Linking a computer in the runtime, or joining it to the
  computer fleet (`project/instrukt/spec/domain/runner`), designates nothing.
- The home computer always takes part and needs no designation. Without a build
  computer, todos run on the home computer and nothing else changes.
- Projects carry no setting of their own. A build computer takes any project it
  is ready for.
- A build computer runs its own runner. That runner announces the computer and
  starts readiness checks there. It never hands out another home computer's
  todos; todos in its own work record follow its own pickup settings.
- Withdrawing the designation ends new starts there. Todos already running
  there continue to their end.
- A company environment is never a build computer and never uses one: it joins
  no shared fleet (`project/instrukt/spec/domain/runner`).

### Choosing where a todo runs

The home computer's runner chooses once, when it picks the todo up. A build
computer is eligible while all of these hold:

- it is designated and present;
- the runtime can start a session there;
- it is ready for the todo's project;
- it has room for the work now, as the runtime reports its load;
- it is below its own active todo limit for the project
  (`project/instrukt/spec/feature/runner/work-dispatch`).

The home computer is eligible under the limits it already has. Among the
eligible computers the runner takes the one with the most room. A computer that
is absent or not ready is passed over: no todo waits for a computer to appear.
When none is eligible the todo waits as any todo above the limit does,
unclaimed and unheld.

A condition the runner cannot establish counts as not met for a build computer.
The todo then runs elsewhere.

Task todos run on their home computer. They carry no checkout, and their run
continues the conversation that prepared them
(`project/instrukt/spec/feature/work/todos`).

### Readiness for a project

A build computer is ready for a project after the project was built, tested and
verified there once. A linked project and free capacity show neither.

- The check starts by itself when a todo comes up for a project the build
  computer has no current result for. The todo starts elsewhere meanwhile.
- An agent on the build computer carries it out. It gets the project's code,
  installs what is missing, builds, tests and verifies, and records **ready**,
  or **not ready** with the reason.
- A result holds until the project's stated needs change, or until a todo fails
  there because of the computer itself. Either starts a new check. The
  developer can ask for one at any time. A result of not ready starts no
  repeat on its own.
- One check runs per project and computer at a time.
- The agent installs development tools that need no password of the developer.
  Where the project needs a password, a licence, an account or a secret, it
  stops, asks the developer, and the project stays not ready there until the
  developer supplies it. No secret travels from the home computer.

### A todo on a build computer

- Its orchestrator and workers record and read through the home computer's work
  record, as `project/instrukt/spec/feature/work/todos` states. The build
  computer keeps no copy of the todo.
- Approvals, GitHub mentions and every other input reach its orchestrator as
  they do on the home computer.
- Reviewer independence, evidence bound to exact commits, and the integrator as
  the only writer of main hold unchanged
  (`project/instrukt/spec/feature/workflow/integration-gate`). Integration runs
  on the home computer.
- The home computer names the computer each active todo runs on. It lists the
  build computers with, per project, whether each is ready and otherwise why.

### When the computer goes away

- A build computer is away while its home computer cannot reach it. A todo
  resumes where it was when the computer returns in time.
- After 30 minutes away while the todo has work to do, the home computer
  continues the todo with a new orchestrator, from the record and the last
  pushed code. Time during which the todo waits on a person does not count.
- From then on the earlier session's record commands are refused, naming that
  the todo continued elsewhere, and code it pushes does not enter the
  continuation.
- Work the earlier session had not pushed stays in its checkout on that
  computer and is no part of the continuation.

### Assigning a todo to a computer

A person can name the computer a todo runs on. Their choice stands above the
active todo limit, the room available and the readiness result; the start
reports a result that is not ready. It is refused, with the reason, when that
computer is not a build computer, is away, or lacks the project's code. The
refused todo stays as it was and waits for no computer. An assigned todo
follows the same rules once its computer goes away.

## Use cases

### UC-BC1: Run a project's todos on a second computer

```gherkin
Given a developer has designated a second computer as a build computer that is ready for their project
And more todos are ready for pickup than their home computer works on at once
When the runner picks up work while the second computer is present and has room
Then a waiting todo runs there as a whole, in one checkout
And the developer sees on the home computer which computer the todo runs on
But when the second computer is absent
Then no todo waits for it
```

### UC-BC2: Put a computer to work without setting up each project

```gherkin
Given a developer has designated a build computer on which their project was never built
When a todo of that project comes up for pickup
Then the todo starts on another eligible computer without waiting
And the build computer sets the project up, builds, tests and verifies it once
And the developer sees that the computer is ready for the project, or why it is not
When the computer is ready
Then a later todo of that project can run there
```

### UC-BC3: Supply what only the developer can give

```gherkin
Given a build computer is being made ready for a project that needs a password, a licence, an account or a secret
When the check reaches that need
Then the developer is asked for it
And the project stays not ready on that computer while its todos run elsewhere
When the developer supplies it
Then the check goes on from there
```

### UC-BC4: Take a computer away while it works on a todo

```gherkin
Given a developer's todo runs on a build computer and has work to do
When the developer takes that computer away for longer than 30 minutes
Then the home computer continues the todo from its record and the last pushed code
And what the earlier session records or pushes after its return leaves the continuation unchanged
But when the computer returns within 30 minutes
Then the todo goes on there
And when the todo was waiting for the developer's answer
Then the home computer does not take it over while that wait lasts
```

### UC-BC5: Choose the computer for a todo

```gherkin
Given a developer wants a particular todo to run on a particular build computer
When they assign the todo to it while it is present and has the project's code
Then the todo runs there, also above that computer's active todo limit
But when that computer is away
Then the assignment is refused with that reason and the todo does not wait for it
```

## Known caveats

- A conversation held on a build computer opens only while that computer is
  reachable. The record carries the todo's decisions and evidence to a
  continuation, not the conversation.
- A home computer that is off hands out no work, and a todo running elsewhere
  cannot record until it returns.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/host-resource-admission](host-resource-admission.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/todos](../work/todos.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
