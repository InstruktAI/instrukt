---
description: Whole todos run on other computers a developer designates — how a computer is chosen, how it becomes ready for a project, and what happens to its todos when it goes away — while each todo keeps one record on its home computer.
visibility: internal
---

# Build Computers — Spec

## What it is

A developer with more than one computer lets others do the work of their todos.
A todo runs as a whole on one computer: its orchestrator and every worker, in
one checkout. Its record, its reflection to GitHub and its integration stay
where they were, so the developer follows and approves work in one place
wherever it runs.

<!-- planned-change:work-from-any-computer -->

- A todo's **home computer** is the one whose work record holds it. Being home
  is a property of each todo, not a kind of computer.
- A **build computer** is a computer its developer designated to run todos of
  other home computers.

<!-- change:work-from-any-computer -->

- A project's **home computer** is the one of a developer's computers that keeps
  the project's todos.
- A **build computer** is a computer its developer designated to work for their
  other computers. It runs todos of their projects, and an agent there works
  with a project's list on its home computer as an agent on that computer does
  (`project/instrukt/spec/feature/work/todos`). It is itself the home computer
  of a project that was started on it.

<!-- /planned-change:work-from-any-computer -->

## Canonical fields

### Taking part

<!-- planned-change:work-from-any-computer -->

- A developer designates a build computer with one setting on that computer. It
  is off by default. Linking a computer in the runtime, or joining it to the
  computer fleet (`project/instrukt/spec/domain/runner`), designates nothing.
- The home computer always takes part and needs no designation. Without a build
  computer, todos run on the home computer.
- Projects carry no setting of their own. A build computer takes any project it
  is ready for.
- A build computer runs its own runner. That runner announces the computer and
  starts readiness checks there. On both sides installation keeps that runner
  running (`project/instrukt/spec/feature/runner/module-installation`). It never hands out another home computer's
  todos; todos in its own work record follow its own pickup settings.
- Withdrawing the designation ends new starts there. Todos already running
  there continue to their end.
- A company environment, virtual or a computer of its own, is never a build
  computer and never uses one: it joins no shared fleet
  (`project/instrukt/spec/domain/runner`). The setting is refused there, and it
  announces nothing. An environment that cannot tell whether it is a company's
  counts as one.
- The shared messaging endpoint refuses a company environment's key on
  everything build computers use, so the separation does not depend on that
  environment. The home computer uses no build computer while the endpoint lets
  a key speak under another computer's name, and says so
  (`project/instrukt/spec/domain/runner`). Which keys hold a grant at all is the
  endpoint's own configuration, reviewed with its deployment.

<!-- change:work-from-any-computer -->

- A developer designates a build computer with one setting on that computer. It
  is off by default. Linking a computer in the runtime, or joining it to the
  computer fleet (`project/instrukt/spec/domain/runner`), designates nothing.
- The home computer always takes part and needs no designation. Without a build
  computer, todos run on the home computer.
- Projects carry no setting of their own. A build computer takes any project it
  is ready for.
- A build computer runs its own runner. That runner announces the computer and
  starts readiness checks there. On both sides installation keeps that runner
  running (`project/instrukt/spec/feature/runner/module-installation`). It
  never hands out another home computer's todos; todos in its own work record
  follow its own pickup settings.
- Withdrawing the designation ends new starts there. Todos already running
  there continue to their end.
- A company environment, virtual or a computer of its own, is never a build
  computer and never uses one: it joins no shared fleet
  (`project/instrukt/spec/domain/runner`). The setting is refused there, and it
  announces nothing. An environment that cannot tell whether it is a company's
  counts as one.
- The shared messaging endpoint refuses a company environment's key on
  everything build computers use, so the separation does not depend on that
  environment. The home computer uses no build computer while the endpoint lets
  a key speak under another computer's name, and says so
  (`project/instrukt/spec/domain/runner`). Which keys hold a grant at all is the
  endpoint's own configuration, reviewed with its deployment.
- A build computer finds a project's home computer by itself. It is the
  developer's computer, other than a build computer, that has todos of the
  project, or that has the project while no todos of it exist anywhere.
  Otherwise the build computer the project was started on is its home. When more
  than one other computer qualifies, a command on the list is refused with that
  reason.
- What goes with a project's list, handing out its todos, integration and
  automatic review, is its home computer's. A build computer does none of it
  for a project with todos switched on until it has that project's first todo.
- Before a build computer keeps the first todo of a project it needs the answer
  of the developer's other home computer. Without it the command is refused and
  nothing is recorded. What was established is kept, so an unreachable computer
  never leads to a second list, and a project whose home is the build computer
  goes on without the others.
- The list of a project whose home is a build computer is used there only. A
  first todo on another computer that finds that list is refused, naming the
  build computer.
- Installing on a build computer asks for what keeping todos needs only when it
  is a project's home. It names the open todos it holds for a project whose home
  is another computer. They stay in that record and are in no project's list.

<!-- /planned-change:work-from-any-computer -->

### Choosing where a todo runs

The home computer's runner chooses once, when it picks the todo up. It judges
every computer that takes part, itself included, by the same conditions:

- it is present, and the runtime can start a session there. A build computer
  names its own runtime; the home computer signs in to it and uses the computer
  only once it has shown that it knows of that sign-in, so that none can name
  another computer (`project/instrukt/spec/domain/runner`);
- it is ready for the todo's project; the home computer counts as ready;
- it has room;
- it is below its own active todo limit for the project
  (`project/instrukt/spec/feature/runner/work-dispatch`).

A computer has room while the runtime reports no pressure on its processor,
memory or disk. The runtime's reading is the only source for this, for every
computer: instrukt measures no processor load, memory, power source or sleep,
and no rule depends on what kind of computer it is. Keeping a computer awake
while agents work is the runtime's.

Among the computers that meet the conditions the runner takes the one with the
most room, which is the most idle processor capacity; the home computer comes
first when it has as much. A condition it cannot establish counts as not met. When no computer
meets them, the todo waits unclaimed and unheld and is considered again on a
later wake, and the developer sees why. No todo waits for a particular computer
to appear. Room, like the limit, decides only whether another todo starts:
running todos go on.

Task todos run on their home computer. They carry no checkout, and their run
continues the conversation that prepared them
(`project/instrukt/spec/feature/work/todos`).

### Readiness for a project

Whether a build computer can do a project's work is a recorded result per
project and computer: **ready**, or **not ready** with the reason. Without a
current result the computer is not ready.

- When a todo comes up for a project a build computer has no current result
  for, the runner starts a readiness check there and the todo starts elsewhere
  without waiting. A developer can also ask for a check.
- An agent carries the check out on the build computer under
  `sdlc/procedure/build-readiness`, started by the event
  `runner.build_readiness_owed`, and records the result with
  `instrukt fleet ready` or `instrukt fleet not-ready`. It names the files and
  folders that state what the project needs. Which these are is the agent's
  judgment.
- A result stops being current when the project's code there holds other
  content under those names. Whoever finds that work failed because of the
  computer itself asks for a new check with `instrukt fleet check`, as a
  developer can. A current result of not ready starts no new check by itself.
- At most one check runs per project and computer, unless one is asked for. A
  check that brought no result within six hours is asked for again when the next
  todo of the project comes up.
- The home computer sends no secret to a build computer, for a check or for a
  todo.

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
- The home computer names the computer each active todo runs on. With
  `instrukt fleet computers` it lists the build computers and, per project,
  whether each is ready and otherwise why. Computers go by the name they have in
  the runtime.

- After a finalize-ready handoff the build computer's runner treats the todo's
  checkout there as a submitted worktree
  (`project/instrukt/spec/feature/runner/worktree-reclamation`): it reclaims its
  regenerable output while the work waits and removes it once the work is on
  the canonical branch. The checkout of a todo that was withdrawn, or continued
  elsewhere, stays for the developer to remove.
- Delivery and withdrawal delete the Git refs the todo's commits arrived on.

### When the computer goes away

- A build computer is away while its home computer cannot reach it. A todo
  resumes where it was when the computer returns in time.
- A computer that leaves before the todo started there is not waited for: the
  todo is considered anew. When it cannot be learned whether it started, the
  90 minutes below count from its placement.
- After 90 minutes away while the todo has work to do, the home computer
  continues the todo with a new orchestrator, from the record and the last
  pushed code. Time during which the todo waits on a person does not count.
- From then on the earlier session's record commands are refused, naming that
  the todo continued elsewhere, and code it pushes does not enter the
  continuation.
- Work the earlier session had not pushed stays in its checkout on that
  computer and is no part of the continuation.

### Assigning a todo to a computer

A person can name the computer a todo runs on: its home computer or a build
computer. Their choice stands above the active todo limit, the room available
and the readiness result; the start reports a result that is not ready. It is
refused, with the reason, when that computer does not take part, is away, or
lacks the project's code. The refused todo stays as it was and waits for no
computer. An assigned todo follows the same rules once its computer goes away.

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
Given a developer has designated a build computer that has no readiness result for their project
When a todo of that project comes up for pickup
Then the todo starts on another computer that has room, without waiting
And a readiness check for the project starts on the build computer
When the check records that the computer is ready
Then a later todo of that project can run there
But when it records that the computer is not ready
Then the developer sees the reason and the project's todos keep running elsewhere
```

### UC-BC4: Take a computer away while it works on a todo

```gherkin
Given a developer's todo runs on a build computer and has work to do
When the developer takes that computer away for longer than 90 minutes
Then the home computer continues the todo from its record and the last pushed code
And what the earlier session records or pushes after its return leaves the continuation unchanged
But when the computer returns within 90 minutes
Then the todo goes on there
And when the todo was waiting for the developer's answer
Then the home computer does not take it over while that wait lasts
```

### UC-BC5: Choose the computer for a todo

```gherkin
Given a developer wants a particular todo to run on a particular computer that takes part
When they assign the todo to it while it is present and has the project's code
Then the todo runs there, also above that computer's active todo limit
But when that computer is away
Then the assignment is refused with that reason and the todo does not wait for it
```

### UC-BC6: Keep a busy computer from being overloaded

```gherkin
Given a developer's computer is under pressure on its processor, memory or disk
And a todo is ready for pickup
When the runner considers that todo
Then the todo does not start on that computer, whether it is the home computer or a build computer
And the todos already running there go on
When the pressure has passed
Then the waiting todo can start there
```

## Known caveats

<!-- planned-change:work-from-any-computer -->

- A conversation held on a build computer opens only while that computer is
  reachable. The record carries the todo's decisions and evidence to a
  continuation, not the conversation.
- The home computer asks for no confirmation of a build computer. A compromised
  computer that was admitted to the fleet can present itself as one.
- The runtime reports no power source. A computer that takes part is assumed to
  have power, and keeping it powered is its developer's responsibility.
- A home computer that is off hands out no work, and a todo running elsewhere
  cannot record until it returns.

<!-- change:work-from-any-computer -->

- A conversation held on a build computer opens only while that computer is
  reachable. The record carries the todo's decisions and evidence to a
  continuation, not the conversation.
- The home computer asks for no confirmation of a build computer. A compromised
  computer that was admitted to the fleet can present itself as one. It can then
  change every todo and give the evidence and approvals a todo needs, and so set
  agents to work on the home computer.
- The runtime reports no power source. A computer that takes part is assumed to
  have power, and keeping it powered is its developer's responsibility.
- A home computer that is off hands out no work, and the list can be neither
  read nor changed until it returns.

<!-- /planned-change:work-from-any-computer -->

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/work-dispatch](work-dispatch.md)
- [project/instrukt/spec/feature/runner/host-resource-admission](host-resource-admission.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/work/todos](../work/todos.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
