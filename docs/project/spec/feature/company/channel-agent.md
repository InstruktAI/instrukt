---
description: Channel agent — in a channel the company chooses, one agent serves the whole channel across all its threads and days, is given what changed there since it was last called, and answers where each question was asked.
delivered_by: [one-agent-per-channel]
---
# Channel Agent — Spec

## What it is

In a messaging workspace every thread of a channel normally has an agent of its
own (`project/instrukt/spec/feature/company/conversations`). In a channel the
company chooses, one agent serves the whole channel instead. It works with what
was said in every thread and at the top level, on earlier days too, so people do
not have to understand threads: when they start several about one matter or
answer in the wrong one, the agent still puts it together.

This spec states what is different in such a channel. Everything it does not
name is as in `project/instrukt/spec/feature/company/conversations`.

## Canonical fields

### Turning it on

`connectors.<name>.channel_agents` in the company home lists the channels that
have one agent, each by the provider's channel id, which
`instrukt company channels` shows. A renamed channel therefore stays the same
one. Without the setting no channel has one.

A connector kind that cannot provide this does not take the field. The setting
together with `session_scope: company` on the same connector is a validation
finding, because that connector already has one agent for everything. So is the
setting together with `admit: public_visitors`, whose visitors reach no such
agent.

The declaration decides for each message as it is delivered:

- **When a channel is added,** its one agent takes over every thread in it,
  including threads that had an agent. A turn that is running there is finished
  by the agent that has it. What an earlier agent did without posting it stays
  with that agent.
- **When a channel is removed,** each thread has an agent of its own again: the
  one it had before, or a new one.

### What the agent serves

- One session serves one channel of one connector. Direct messages and other
  channels keep sessions of their own, and nothing said there is given to it.
- Being called is unchanged: a person tags the agent. A message without a tag
  starts and wakes nothing. The agent sees it when it is next called.
- Its turns run one at a time, in the order the messages that call it were
  written, whatever thread each is in.
- Every message is its own turn with its own speaker. Service calls in it carry
  that person's login (`project/instrukt/spec/feature/runner/mcp-access`).
- When the session has to be replaced, its successor starts with the channel as
  an agent that was never called there.

### What the agent is given when it is called

The channel's changes since the agent was last called accompany the message that
calls it, in place of the earlier messages of one thread. A change is one of:

| Change | What the agent sees |
| --- | --- |
| A new message, at the top level or in any thread however old | Who wrote it, when, its text and its files by name |
| An edited message | The same, with its present text and the time of the edit |
| A removed message | Who wrote it, when, and that it was removed |

- Each names the message by its id and says where it stands: at the top level,
  or as a reply in the thread of a named message. Changes in one thread stand
  together, under the message that thread started with, also when that message
  itself did not change.
- The message that calls the agent is set apart and names its own place.
- What the agent posted itself is left out. A post by another of the company's
  agents, such as a scheduled question, is included and marked as an agent post.
- Provider notices, private platform messages and transcript echoes are left
  out, as everywhere.
- A change is given once. It counts as given when the agent answers, or when its
  turn has ended for good. When a call failed and is tried again, the new attempt
  is given the same changes, together with any that came since, and without those
  a later call was given in the meantime.
- A message that was written and removed between two calls is not mentioned.
- Changes made while instrukt was not connected are included. An edit or a
  removal made in that time is looked for among messages of the last thirty days,
  because finding it takes reading each of them again
  (`sdlc/policy/outside-call-cost`).
- When a required read fails, the call waits, as for any earlier messages.

**How much it is given.** Each thread in which something changed, and the top
level, gives its most recent changes up to the connector's `context_messages`. The
number holds for each of them apart. Where there were more, that thread says that
earlier ones were left out, and those do not come back in a later call. A thread
in which nothing changed is not mentioned.

A thread the agent was given nothing of before gives its most recent messages up
to the same number once something changes in it or the agent is called there. An
agent called in a channel for the first time is given the top level and the
thread it is called in. The threads the agent was given most recently are
remembered, a thousand of them; one beyond those counts as never given.

**What was left out.** `instrukt company read --thread <message-id>` gives the
present messages of one thread, and without `--thread` the channel's top level,
newest page first, with the way to the page before it (`--before <message-id>`).
It changes nothing about what counts as given. Called by a channel's agent it
reads that channel. Every other caller names the channel with `--channel`, by its
address or id, and an unbound one also the company and the connector, as for
direct outreach (`project/instrukt/spec/feature/company/conversations`). Only a
channel the connector reaches is read, never a direct message. When the agent
uses it is direction in its procedure (`company/procedure/assistance`).

**What a call costs** (`sdlc/policy/outside-call-cost`). Each call reads the last
thirty days of the channel's top level, and once every thread in which something
can have changed. It grows with how much is written in the channel, not with how
long the agent has served it. Nothing is read between calls.


### Where the agent answers

- An answer is a reply to the message that asked, made with the provider's own
  reply function. `instrukt company reply` does this without being told where.
- With `--conversation` the agent answers in another thread of its channel, when
  that is where the answer belongs. A place outside its channel is refused.
- A new subject goes to the top level of the channel. `instrukt company reply`
  posts there when no message called the agent, as when a timer wakes it.

What the agent may tell the others in a channel is direction in its procedure
(`company/procedure/assistance`).

### What instrukt keeps

instrukt keeps which messages the agent was given, by id and time of last edit,
with who wrote each, for messages of the last thirty days, and which changes it
has not been given yet, until it has. It keeps no message text. All of it ends
when the channel is no longer listed or its connector is removed, once no call
its agent was given is still to be tried again
(`project/instrukt/spec/feature/work/state-database`).

## Use cases

### UC-CA1: Be understood without minding threads

```gherkin
Given a channel that has one agent
And a member answered yesterday's question in a thread of their own instead of under the question
When a colleague asks the agent in a third thread how that matter stands
Then the answer takes in what was said in all three places
And it is a reply to the message that asked
```

### UC-CA2: Have the agent know what happened since it was last called

```gherkin
Given a channel's agent was called in the morning
And since then a member replied in a thread of last week, another corrected a number in an older message, and a third removed one
When a member calls the agent in the afternoon
Then it has been given the late reply, the corrected message and the removal, each with who, when and where
And when it is called again, none of these is presented to it as new
```

### UC-CA3: Call the agent after busy weeks

```gherkin
Given two threads of a channel each grew by more messages than the agent is given of one thread
And nothing was written in a third thread
When a member calls the agent for the first time in weeks
Then it is given the most recent messages of each of the two, the same number of each
And it is told for each that earlier ones were left out
And the third is not mentioned
When what it was given refers to something it was not given
Then it can open that thread and read what came before
```

### UC-CA4: Try it in one channel

```gherkin
Given a company whose threads each have an agent of their own
When the company chooses one channel to have one agent
Then a member who tags the agent in any thread of that channel reaches that one agent, in threads from before the change as well
And the company's other channels and direct messages work as before
When the company takes the choice back
Then each thread of that channel has an agent of its own again
```

### UC-CA5: Keep a private word out of the channel

```gherkin
Given a member told the company's agent something in a direct message
When a colleague asks about it in a channel that has one agent
Then the channel's agent was given nothing of that direct message
```

## Known caveats

- What a service returned for one member stays in the memory of the agent that
  also serves the others, as in any shared thread. That it is not repeated to
  someone who may not see it is the agent's judgment, not a barrier.
- One agent does one thing at a time, so a question in one thread waits while it
  works on another.
- A reply that does not tag the agent, also one under a question the agent asked,
  is acted on only when the agent is next called.
- The provider's own retention limits what can be read back.

## See Also

- project/instrukt/spec/feature/company/conversations
- project/instrukt/spec/feature/company/slack-connector
- project/instrukt/spec/feature/company/customer-channels
- company/procedure/assistance
