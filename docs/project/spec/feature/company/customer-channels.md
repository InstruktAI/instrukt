---
description: Customer channels — on request the company's agent creates or adopts one internal channel per customer in the company's messaging workspace, remembers which channel is whose, brings in the company's own people and says who still lacks access.
delivered_by: [customer-channel-provisioning]
---
# Customer Channels — Spec

## What it is

A company keeps everything about one customer in one internal channel of its
messaging workspace, across all of that customer's projects
(`company/principle/working-in-the-open`). When someone asks the agent to set
that channel up, `instrukt company customer-channel` creates it or adopts one
that exists, remembers that it is this customer's, and invites the company's
own people.

A customer record, a new project or a conversation about work creates no
channel. Who may ask, how channels are named and which customers get one are the
company's choices, kept in its knowledge and applied by its agent
(`company/procedure/customer-channels`).

Being in a customer's channel gives nobody access to business records, files or
any connected service.

## Canonical fields

### Turning it on

`connectors.<name>.customer_channels` in the company home turns the capability
on for that connector and says who is invited. Without it, `ensure` and `invite`
are refused and name the setting. A connector kind that cannot provide customer
channels does not take the field.

| Value | Who is invited |
| --- | --- |
| `[members]` | Every full member of the workspace. |
| A list of email addresses | Those of them who are full members. An address that belongs to no full member is reported. |
| `[]` | Nobody. |

A full member is a person the connector would answer
(`project/instrukt/spec/feature/company/conversations`, Who is answered).
Guests, bots, deactivated accounts and people from other organizations are never
invited.

The setting limits invitations. It hides nothing: every full member can find and
read a public channel. A company that wants a customer's work out of sight of its
own members does not use customer channels for that customer.

### The customer and its channel

A customer is named by `<source>:<id>`: the connected service that keeps the
company's customers and the customer's own identifier there, such as
`erpnext:CUST-0001`. A display name is no identifier.

The association of a customer with a channel is recorded once the channel is
known to be that customer's, and before anyone is invited. It holds the
connector, the workspace and the provider's channel id
(`project/instrukt/spec/feature/work/state-database`).

- A customer has one channel, and a channel belongs to one customer.
- The association follows the channel through renames. It outlives projects,
  sessions, restarts, archiving, and the setting being turned off.
- Only `forget` ends it, also for a channel recorded through a connector the
  company no longer has. `forget` changes nothing at the provider.

### Commands

Each command resolves its company and connector as direct outreach does
(`project/instrukt/spec/feature/company/conversations`, Direct outreach and
target discovery) and takes `--json`.

| Command | What it does |
| --- | --- |
| `customer-channel ensure --customer <ref> [--name <name> \| --channel <#name \| id>]` | Reuses the recorded channel. Without one, creates a public channel with `--name`, or adopts the existing channel `--channel` names. |
| `customer-channel invite [--customer <ref>] [--member <email>]` | Invites the people who are not in it yet to one customer's channel, or one colleague to every recorded channel, or both. |
| `customer-channel show [--customer <ref>]` | With a customer: the channel as the provider shows it now, whether it can be used and who is not in it. Without: the recorded associations, asking the provider nothing. |
| `customer-channel forget --customer <ref>` | Removes the association. |

- **A recorded channel is reused** whatever it is called now. `--name` then
  changes nothing. `--channel` naming another channel is refused.
- **Reusing invites nobody.** The provider does not tell a colleague who left
  from one who was never invited, so `ensure` on a recorded channel reports who
  is not in it, and `invite` brings them in when that is wanted.
- **A taken name adopts nothing.** Creation is refused, nothing is recorded and
  nobody is invited. The refusal describes the channel that has the name, when
  the agent can see it, and says how to adopt it once a person has confirmed that
  it is this customer's. This also covers a channel whose creation succeeded
  while its answer was lost.
- **A channel that belongs to another customer** is refused, naming that
  customer.
- **The agent joins** a public channel it is not in when it adopts or reuses it,
  after the checks below.
- **A provider that keeps the agent from creating channels** is reported with
  the way around it: a person creates the channel and has it adopted.

### What is checked, and when

Before a channel is adopted, and before every invitation, the connector reads the
channel from the provider by its id. It can be used only when all of this is
established:

- it lies in the connector's own workspace and in no other;
- it is public, not archived, and not the workspace's general channel;
- it is not shared with another organization or another workspace of the same
  one, and no such sharing is pending;
- nobody in it is a guest or from outside the workspace. Other apps in the
  channel do not count.

Anything the provider leaves open counts as not established. A channel that
fails a check is not adopted, joined or invited to. A recorded channel that fails
one keeps its association, is reported as not usable with every reason, and makes
the command fail. instrukt never changes a channel's visibility or sharing,
restores an archived one, removes anyone or looks for a replacement.

A list of people or readers the connector cannot read to its end supports no
answer: the command fails and says so. The workspace's people are read before
anything is created, joined or recorded.

### What is reported

The report names the channel and its current address, whether it was created,
adopted or reused, who was invited, how many of the audience were in it already,
and everyone of the audience who is not in it, with the provider's reason when it
gave one. After inviting, the connector reads the channel's readers again, and
that reading decides who is in. When it cannot be read, the report says that the
invitations are unconfirmed.

An invitation the provider refuses for one person does not hold back the others.
The command succeeds when the channel can be used, also when someone is still
missing for that reason. When inviting fails as a whole, such as for a missing
permission or an unreachable provider, the report says so, still names who is
not in it, and the command fails. With several channels, a failure on one leaves the others to be done, is
reported on its own, and makes the command fail.

### Cost

No call is made unless someone asks. `ensure`, `invite` and `show` each read the
workspace's members once per command, and per channel its record and its readers.
Creating, joining and inviting add one call each, creating, adopting and joining
one more reading of the record, and inviting one more reading of the readers. A
channel given by `#name`, and a taken name, add a search through the workspace's
channels. Every call is counted for its caller, `company.customer-channel`
(`sdlc/policy/outside-call-cost`).

## Use cases

### UC-CC1: Set up the channel for a customer

```gherkin
Given a company that turned customer channels on for all its members
And a workspace with full members, a guest, an app and a former colleague
When a member has the agent set up the channel for a customer
And the messaging provider refuses to invite one of the colleagues
Then the customer has a public channel with the agent and every other full member in it
And the guest, the app and the former colleague were not invited
And the report names the colleague who is not in it yet and the provider's reason
When that colleague can be invited and the agent is asked to bring in who is missing
Then that colleague is in the channel too
```

### UC-CC2: Keep one channel for a customer's later projects

```gherkin
Given a customer whose channel was renamed since it was set up
And another channel that now carries its former name
And a colleague who has left the customer's channel
When the agent is asked again to set up the channel for that customer
Then the customer's own channel is reported under its present name
And no channel is created and nobody is invited
And the report names the colleague who is not in it
But when the customer's channel is archived
Then the report says that a person has to restore it, and no channel takes its place
```

### UC-CC3: Adopt a channel people already use for a customer

```gherkin
Given a public channel that colleagues made for a customer and the agent is not in
When the agent is asked to set up that customer's channel under the same name
Then nothing is created or recorded and nobody is invited
And the report describes the existing channel as one to confirm
When a person confirms that it is this customer's channel
Then the agent joins it and the company's other members are invited
And the same channel is refused for another customer
```

### UC-CC4: Keep a customer's channel inside the company

```gherkin
Given a customer's channel that is about to be shared with another organization
When the agent is asked to bring in the colleagues who are missing
Then nobody is invited
And the report says why the channel cannot be used
```

### UC-CC5: Bring a new colleague into the customer channels

```gherkin
Given a company with channels for several customers, one of them archived
And a new full member of the workspace
When the agent is asked to bring that colleague in
Then the colleague is in every customer channel that can be used
And the report names the archived one as not done
But when the agent is asked to bring in a guest
Then nobody is invited
```

### UC-CC6: Learn what stands in the way when the agent is denied access

```gherkin
Given a customer's channel that a colleague is not in
And a messaging app that has lost the permission to invite people and make channels
When the agent is asked to bring in the colleague who is missing
Then the request fails, naming the missing permission and how it is granted
When the agent is asked to set up another customer's channel
Then nothing is created or recorded, and the same permission is named
But when the app has the permission and the workspace keeps it from making channels
Then the report says that a person can make the channel
When the agent is asked to adopt a private channel
Then it is refused, and nothing is recorded
When the company turns customer channels off and the agent is asked to set one up
Then the request is refused, naming the setting
```

## Known caveats

- Between the last check and an invitation the provider can still change: no
  provider offers both in one step.
- When the provider created a channel and its answer was lost, the channel
  exists without an association until a person confirms it.
- A customer whose identifier changes in the company's system keeps its channel
  under the old one until it is forgotten there and adopted under the new one.
- Two requests for the same customer at the same time can leave a second, empty
  channel. The later request reports it and invites nobody.

## See Also

- company/principle/working-in-the-open
- project/instrukt/spec/feature/company/slack-connector
- project/instrukt/spec/feature/company/conversations
