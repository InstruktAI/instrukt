---
description: Slack connector — a company's Slack workspace reaches the company's agent over a connection instrukt opens outward, with no public address; in a channel only a message that tags the agent reaches it, together with what was said before.
---
# Slack Connector — Spec

## What it is

The Slack connector joins one Slack workspace to one company's agent. instrukt
opens the connection to Slack itself, so the computer needs no public address
and no webhook. In a channel the agent hears only what is addressed to it: a
message that tags it, with the conversation around that message. The
conversation contract it serves is
`project/instrukt/spec/feature/company/conversations`; it is a connector of the
company context and implements the connector interface that context defines
(`project/instrukt/spec/domain/company`).

## Canonical fields

### Declaration

A Slack connector is declared under `connectors.<name>` in a company home.
The company context and this Slack connector publish the Slack kind's
declaration data (`project/instrukt/spec/domain/company`),
`project/instrukt/spec/feature/configuration/layered-configuration` validates
the `connectors:` map and declares the common-field configuration schema, and
`instrukt config schema --company <name> connectors.slack` prints the published
declaration and setup (`project/instrukt/spec/feature/configuration/configuration-editing`).
Multiple named Slack apps may be declared in one company home with `kind: slack`
(omitted when `<name>` is `slack`).

| Field | Contract |
| --- | --- |
| `connectors.<name>` | Company home only; `<name>` is a slug identifying the connector within the company home. |
| `kind` | Optional registered connector kind (`slack`); defaults to `<name>` when omitted. |
| `role`, `admit`, `session_scope` | Common connector settings whose behavioral semantics (including `admit` and `session_scope` defaults) are owned by `project/instrukt/spec/feature/company/conversations` and whose `connectors:` map validation and common-field schema (with `role` default) are declared in `project/instrukt/spec/feature/configuration/layered-configuration`. |
| `app_token` | Reference to the Slack app's connection token in the home's secrets file. Required. |
| `bot_token` | Reference to the Slack app's bot token in the home's secrets file, used to read a conversation and to post. Required. |
| `context_messages` | Positive whole number capping how many earlier messages accompany an addressed message. |

A literal token, a missing token, an unsupported `kind`, an invalid common
setting and an unknown field are validation findings naming the company and the
field.

### The Slack app

`instrukt config schema --company <name> connectors.slack` shows this
declaration and the setup below, the manifest in full
(`project/instrukt/spec/feature/configuration/configuration-editing`).

Each company's workspace has its own Slack app, created from this manifest and
installed to the workspace. Its name is `office`: Slack shows that name as the
sender of every answer and in front of the status line. A further connector of
this kind has an app of its own, created from the same manifest with both names
in it replaced by that connector's handle without the `@`.

`crates/instrukt-connector-slack/src/app-manifest.yaml` owns the complete Slack app manifest, and `instrukt config schema --company <name> connectors.slack` prints it in full. Existing installations reinstall from the updated manifest when upgrading so the workspace grants `files:read` for downloading the files members send.

The app token is generated in the app's settings as an app-level token with
the scope `connections:write`. The bot token is issued when the app is
installed. The agent hears a channel only once it has been invited to it.

### Connection

`instrukt run` opens one Socket Mode connection per declared Slack connector,
outward, with the app token. It acknowledges what it receives as Slack
requires and reconnects after a drop. A connection that cannot be established,
or whose tokens Slack refuses, is a visible failure for that company's
connector; other connectors, event readers and local work continue. Where
Slack limits a method and names a wait, the connector does not call that
method for that `(company, connector)` again before the wait is over, for as
long as the runner runs; bot identity caches and rate-limit waits are keyed by
`(company, connector)` so multiple Slack apps in one company home never collide;
after a restart it learns the wait again from Slack's answer.
The runner admits declared connectors when it starts and at every wake: a
connector declared, changed or removed while it runs is connected, reconnected or
disconnected at the wake that admits the change
(`project/instrukt/spec/feature/runner/work-dispatch`: the runner works from its
admitted configuration).

At admission the connector reads the scopes Slack names
for its bot token; one the manifest requires that is missing withholds the
connector with a finding naming it, except `files:read`. A bot token without
`files:read` still serves: the connector names the missing scope in a finding
and every file it is asked to fetch is one it is not permitted to fetch
(Files a message carried, below), until the app is reinstalled with the
manifest's scopes. If Slack cannot provide the scope list,
the connector retries the check before connecting. Scope findings appear
in operator status and send no message to members
(`project/instrukt/spec/feature/configuration/company-homes`). A token Slack
refuses later is retried and reported like a lost connection.

Slack's answers are judged by the outside gate
(`project/instrukt/design/architecture/outside-gate`). Beyond HTTP's own rules,
the body code `ratelimited` limits the method that received it;
`service_unavailable` makes Slack unavailable for every method the connector
calls with the same token; `request_timeout`, `internal_error` and
`fatal_error`, which say Slack could not complete that request, are waited out
by that call alone; and a token Slack refuses is waited out for every method
called with it. At admission a scope list Slack cannot provide and a missing
scope that withholds the connector are waited out as the scope check: the
connector stays withheld with its finding and is checked again when the wait
ends. A missing `files:read` is waited out as the scope check in the same way
while the connector serves: it is checked again when the wait ends, and its
finding clears once Slack names the scope for the bot token.

The Slack app is subscribed to exactly two kinds of message: mentions of the
agent and direct messages to it. Slack sends instrukt nothing else from the
workspace.

### What reaches the agent

| Where | A message is addressed when | The conversation is |
| --- | --- | --- |
| A channel | it tags the agent | the thread the tag is in; a tag outside a thread starts the thread under itself |
| A direct message to the agent | always | that direct-message channel |

A message that does not tag the agent in a channel never reaches instrukt,
whether or not the agent already takes part in that thread.

<!-- planned-change:conversation-context-in-core -->
Only a message a person newly wrote starts a turn, with its text and the files
it carried. This rule decides which messages start a turn; it does not
filter what accompanies an addressed message. A direct message starts a turn
when Slack sends it with no subtype or with one of `file_share`, `me_message`
(written with `/me`) and `thread_broadcast`. A message that carries a file
starts a turn whether Slack sends it with no subtype or as `file_share`;
Slack's pages disagree on which of the two it sends. An edit
(`message_changed`), a deletion (`message_deleted`) and every other record
that is not a newly written message start nothing. In a channel the tag
addresses a message whether or not it carried a file, and an edit starts
nothing.
<!-- change:conversation-context-in-core -->
Live intake, reconnect scans and earlier-message records use the same test
for a newly addressed message. A person writes a new message with no subtype
or with `file_share`, `me_message` or `thread_broadcast`. A direct message
needs no tag. A channel message needs a tag for this app, whether signalled
by a mention event or recorded in the message. Files do not change the test.
An edit, including a message marked as edited, a deletion, an app's own post
or a bot message does not qualify. An edited message can still contribute its
text to the discussion.
<!-- /planned-change:conversation-context-in-core -->

### Files a message carried

The files of an addressed message are the entries Slack lists in its `files`
array, live and read back alike; the connector names each by Slack's file id,
its name, its media type and its size. A voice clip a person records in Slack
is an audio file among them. What reaches the agent of each file is
`project/instrukt/spec/feature/company/message-attachments`.

The connector fetches a file's content with the bot token from the private
download address Slack gives for that file, only when that address is on
Slack's file host over `https`, and follows no redirect: the bot token reaches
no other host (https://docs.slack.dev/messaging/working-with-files/). A file
whose size Slack records above the size the asker allows is refused before it
is fetched, and a download that grows past it stops there. Reading files
needs `files:read`; a file the bot token is not permitted to read, or that
Slack reports as deleted or hidden from the app, is one the connector is not
permitted to fetch. Slack unavailable, limited or unreachable is a wait the
outside gate judges (`project/instrukt/design/architecture/outside-gate`),
as for every other call.

### Who is answered

For each addressed message the connector reads Slack's record of the sender
after the message was written. The sender is one of the company's own only
when that record shows all of the following; a record that leaves one of them
undecided admits no one. When Slack answers that it shows the app no such
user (`user_not_found`, `user_not_visible`), the sender is not one of the
company's own. When Slack gives no answer about the sender, because the
request fails, is limited or Slack refuses the app's own token, nothing is
decided and the message waits; Slack is asked again until it answers
(`project/instrukt/design/architecture/outside-gate`).

| Slack's record | Required |
| --- | --- |
| `deleted` | false: the account is not deactivated. |
| `is_bot` | false, and the sender is not Slackbot. |
| `is_restricted`, `is_ultra_restricted` | both false: the person is no guest. |
| Workspace | The workspace the app is installed in, which the connector learns from Slack for its own bot token. The record's `team_id` equals it, or, in an Enterprise organization, the workspaces the record lists for the person include it. |

<!-- planned-change:conversation-context-in-core -->
The sender's name and email address come from that same record and are kept
with the message. The name is the person's display name, their real name when
that is empty, and their Slack id when Slack gives neither. The sender's
administrator flag (`is_admin`) comes from that same freshly read `users.info`
record — `true` when `is_admin`, `is_owner`, or `is_primary_owner` is `true`,
and `false` otherwise, never cached across messages. `is_direct` is `true` for
a direct-message (`im`) conversation and `false` for any channel or group
conversation. Anyone who is not
one of the company's own (under `admit: members`) gets the fixed reply
`I only answer members of this workspace.`, in a channel and in a direct
message alike. Anyone refused under `admit: admins_only` gets the fixed reply
`I only answer workspace administrators.`, in a channel and in a direct message
alike.
<!-- change:conversation-context-in-core -->
The sender's name and email address come from that same record and are kept
with the message. The name is the person's display name, their real name when
that is empty, and their Slack id when Slack gives neither. The sender's
administrator flag (`is_admin`) comes from that same freshly read `users.info`
record — `true` when `is_admin`, `is_owner`, or `is_primary_owner` is `true`,
and `false` otherwise, never cached across messages. `is_direct` is `true` for
a direct-message (`im`) conversation and `false` for any channel or group
conversation. The connector posts the refusal supplied by the conversation
core in that same place (`project/instrukt/spec/feature/company/conversations`).
<!-- /planned-change:conversation-context-in-core -->

### While the agent works

<!-- planned-change:conversation-context-in-core -->
From the admission of an addressed message until it is complete — its explicit
reply posted, or its standard error reply posted after retries are exhausted on
failure or after an idle-without-reply turn — the connector shows Slack's
status line for it, with the text the message's state gives
(`project/instrukt/spec/feature/company/conversations`):

| The message's state | Text |
| --- | --- |
| its no-work interval is open, the relay-wide failure included (the interval the notice reads) | `is temporarily unavailable — your message is saved` |
| its turn runs and the agent has published a curated update via `instrukt company status` | the latest curated status text recorded by `instrukt company status` |
| otherwise, from its admission | `is working on your request` |
<!-- change:conversation-context-in-core -->
While a message is unfinished the connector displays the status supplied by
the conversation core (`project/instrukt/spec/feature/company/conversations`)
on Slack's status line. It clears that line when the core clears the status.
<!-- /planned-change:conversation-context-in-core -->

Slack puts the app's name in front of it. Each status pass sets the text that
matches the state as it then stands, so a change of state shows at the next
pass. Where one status serves several unfinished messages, the unavailable text
shows while every one of them has its interval open; otherwise the latest
curated `instrukt company status` update, or the calm working text before there
is one. Raw turn output is never relayed into the status line.

| Where | The status sits on | It stays while |
| --- | --- | --- |
| A channel | the conversation's thread | any admitted message of that thread is unfinished |
| A direct message | the addressed message itself | that one message is unfinished |

A posted explicit reply or standard error reply completes the message. A failed
turn awaiting redelivery or an answer awaiting posting leaves it unfinished.

Admitting a message wakes the connector's status pass, so the person normally
sees at once that the request was taken on; that first setting can wait behind
status calls already under way. The status is a courtesy, kept on a best-effort
basis; no timing of it is promised. Slack drops a status after two minutes and
when the app posts, so
while a status stays the connector sets it again about every half minute, and
after a post of the app's own it can be missing until the next setting. When a
status no longer stays the connector clears it; where that does not happen,
Slack drops it within two minutes. After a restart the connector sets the
status again for every message still unfinished and clears nothing it set
before. A status call the outside gate answers with a wait, a clear among
them, is made at a later status pass once the wait is over; a status call
that fails otherwise is not made up for. Setting a status never delays a
message, and a status Slack refuses or the connector skips does not fail the
conversation.

### What accompanies an addressed message

<!-- planned-change:conversation-context-in-core -->
On each delivery (first attempt or JetStream redelivery), the connector reads
the earlier messages in the Slack thread, or in the channel when the addressed
message starts a thread, up to `context_messages` most recent eligible messages
before the addressed message (and after the prior addressed message in that
thread where applicable), including the omission note when the range holds
more. A message that was refused can still accompany an admitted message. No
per-message context-read receipt table is kept in durable storage
(`sdlc/policy/state-storage`). Slack context is read from newest towards
oldest, stopping once the eligible selection and whether earlier messages were
left out are known. An already-seen earlier message within `context_messages`
can reappear in accompanying context across out-of-order arrivals, retries, or
runner restarts.

Each accompanying message carries its speaker, canonical email address
(lowercased) when Slack's user record supplies one (`None` for the agent's own
posts and entries without a provider email), and time; the agent's own posts
are marked as its own. The connector caches each user's `(name, email)` from
the existing `users.info` reads (`users:read` and `users:read.email`), requiring
no additional scopes or API calls. A speaker is named as a sender is, and in
every message the connector supplies, the addressed one included, a mention is
written as `@` and that person's name; nothing else in a text changes. A name
Slack cannot give at that moment is written as the Slack id and holds no message
back. Slack's own notices in a conversation accompany no message and do not
count toward `context_messages`. A notice is what Slack itself writes about a
conversation, and Slack marks it with one of these subtypes: the `channel_`
and `group_` forms of `join`, `leave`, `topic`, `purpose`, `name`, `archive`
and `unarchive`, `channel_convert_to_private`, `channel_convert_to_public`,
`channel_posting_permissions`, `pinned_item`, `unpinned_item` and
`reminder_add`. Everything else is a message, in whatever form Slack records
it: what a person or an integration wrote, and a form the connector does not
know.

The question stays saved until the connector can read the earlier messages
needed for delivery. When Slack cannot supply them, the connector retries and
shows the fixed unavailable status and notice under the conversation rules.
It hands the question and its context to the agent once the read succeeds.
Unresolved names use Slack IDs. Provider errors stay out of Slack.
<!-- change:conversation-context-in-core -->
For a direct message the connector reads that direct-message channel. For a
reply it reads the thread, including the root. When a tag starts a thread
it reads preceding channel history as surrounding discussion. Tags in other
threads do not address this new conversation.

The connector supplies the range before the addressed message, newest first,
to the conversation core and stops when the core has enough
(`project/instrukt/spec/feature/company/conversations`). It identifies the
posting app by its bot or user identity and supplies `context_messages` as
the limit. It excludes Slack notices and private platform messages. On
ordinary posts by this app it passes any session authorship marker back to
the core using the same metadata read.

The connector caches each user's `(name, email)` from
the existing `users.info` reads (`users:read` and `users:read.email`), requiring
no additional scopes or API calls. A speaker is named as a sender is, and in
every message the connector supplies, the addressed one included, a mention is
written as `@` and that person's name; nothing else in a text changes. A name
Slack cannot give at that moment is written as the Slack id and holds no message
back. A notice is what Slack itself writes about a
conversation, and Slack marks it with one of these subtypes: the `channel_`
and `group_` forms of `join`, `leave`, `topic`, `purpose`, `name`, `archive`
and `unarchive`, `channel_convert_to_private`, `channel_convert_to_public`,
`channel_posting_permissions`, `pinned_item`, `unpinned_item` and
`reminder_add`. Everything else is a message, in whatever form Slack records
it: what a person or an integration wrote, and a form the connector does not
know.

If a required Slack read fails, the question stays saved under the conversation
delivery rules. Provider errors stay out of Slack.
<!-- /planned-change:conversation-context-in-core -->

### Posting

An answer is posted with the bot token into the conversation it answers: in
the thread for a channel, in the direct-message channel otherwise. It is
posted as the agent wrote it, as Markdown in the `markdown_text` argument of
`chat.postMessage`, and Slack renders it: bold and italic, links, lists,
headers, inline code, code blocks, quotes, dividers, tables and task lists.
The connector changes nothing in the agent's text.

An answer longer than 12,000 characters, Slack's limit for `markdown_text`, is
split, and each part is posted as it is, in order. While more than 12,000
characters remain to be posted, a part takes the first 12,000 of them and ends
after the last line break among them when that line break lies after the
first 6,000, and after the 12,000th character otherwise. Once at most 12,000
characters remain, that remainder is posted unchanged as the last part and
splitting ends, so an answer that is an exact multiple of the limit is
followed by no empty part. Nothing is inserted, so no part is longer than
12,000 characters.

<!-- planned-change:conversation-context-in-core -->
The one platform notice of `project/instrukt/spec/feature/company/conversations`
is attempted once per outage with an ordinary bounded post, worded
`<@member-id> The assistant is temporarily unavailable. Your message is saved and you'll get the answer here when it's back — no need to send it again.`,
with the waiting person's Slack id. Its failure or lost response is not retried
or reconciled. Answer posts return Slack's raw `ts`, when present, as the
opaque provider message id and its parsed posting time when available. A
successful response without a timestamp still confirms acceptance. No outbound
receipt metadata or provider-history receipt search is used. An uncertain post
is retried from the retained answer and can duplicate an already delivered piece.
The post uses the existing `chat:write` bot scope.
<!-- change:conversation-context-in-core -->
The connector prefixes the unavailable notice supplied by the conversation
core with the waiting person's Slack mention and a space, and makes one
bounded plain-text post (`project/instrukt/spec/feature/company/conversations`).
For explicit replies and outreach, the connector carries the core's opaque
marker in Slack message metadata on each piece. The marker contains no
session name, runtime identifier, member information or message text.
It serves only to recognize the writing session during context selection.
Answer posts return Slack's raw `ts`, when present, as the
opaque provider message id and its parsed posting time when available. A
successful response without a timestamp still confirms acceptance. No outbound
receipt metadata or provider-history receipt search is used. An uncertain post
is retried from the retained answer and can duplicate an already delivered piece.
The post uses the existing `chat:write` bot scope.
<!-- /planned-change:conversation-context-in-core -->

### Reading back after a connection

After every connection is established, the connector reads back what was written
while it was not connected:

- For each conversation the app is in (`users.conversations`, types
  `public_channel`, `private_channel` and `im`), it reads every parent message
  Slack serves (`conversations.history`, no time filter on parents), the replies
  after the read window's start of each parent whose `latest_reply` is after it
  (`conversations.replies`), and the top-level and direct messages after it.
  If Slack reports replies without a latest reply time, the connector reads
  those replies within the window. A connection still delivers live messages
  while read-back pages through Slack.
- A thread Slack reports missing ends its listing. An unavailable channel or
  other listing error is reported visibly to the operator and leaves the
  connector's reconnect watermark unadvanced so a later reconnect scan retries
  it (with no per-channel gap-repair tables, retired-gap ledgers, or mid-scan
  page-cursor persistence).
- A broadcast reply uses its own timestamp and its parent thread, wherever
  Slack lists it. A request the outside gate answers with a wait — Slack's
  retry time, or the pause after Slack could not be reached — waits until the
  wait's moment; operator status shows the wait. If the runner restarts before
  the scan completes, the next reconnect scan starts from the unadvanced
  watermark.
- The window starts at the connector's minimal saved reconnect watermark in the
  primary state database, less its overlap margin; when no prior scan has
  completed, the window starts one answering bound back
  (`project/instrukt/spec/feature/company/conversations`), with no
  pre-first-scan lookback beyond the answering bound if a connector's very
  first scan does not complete within that window. Only a read-back that
  completes advances the watermark; a failed, partial, or interrupted one leaves
  the watermark unchanged.
- Every message read goes through the rules of "What reaches the agent" and "Who
  is answered". Addressed messages written within the answering bound are
  published onto the runner's NATS JetStream conversation lane under
  deterministic provider message identities so JetStream native deduplication
  drops repeats across overlapping or restarted scans; an addressed message
  older than the answering bound (discovered between a previously saved
  watermark and the start of the answering bound) is not published for
  answering and is named to the operator via anomaly notification without
  maintaining a 30-day persistent missed-message ledger in
  `instrukt events status`
  (`project/instrukt/spec/feature/company/conversations`).
- Slack's retention, the app's access and Slack's rate limits are its only
  limits; in a large workspace it runs long, in the background.

### Direct messages from instrukt

When instrukt has something for one person alone, such as a sign-in link
(`project/instrukt/spec/feature/runner/mcp-access`), the connector posts it
with `chat.postMessage` and the bot token to that person's Slack id, which
Slack delivers in the person's direct messages with the agent. It is never
posted in a channel or a thread, whichever conversation the person was in.
A call the outside gate answers with a wait is retried: Slack's
`ratelimited`, Slack unavailable, a failed request or connection, and a token
Slack refuses. Every other error Slack answers for that call fails the
delivery, and the connector never posts the message anywhere else. Such a
message is no answer: it starts no turn and is not delivered to the agent.

Each such message is posted with Slack message metadata whose `event_type` is
`instrukt_private`, and the connector reads conversation history with that
metadata (`include_all_metadata`). A message the app posted that carries it
accompanies no addressed message, also when its post was accepted but the
answer never reached the connector or a retry posted it twice: it is left out
of every range the connector reads, the first of a conversation, a later one
and one read again after a restart, before what accompanies a message is
captured and framed. The connector also keeps the channel and the time Slack
gives each such message it posted.

### Reachable members, channels, and direct outreach

The Slack connector implements the provider-neutral member listing, channel
listing, and target resolution contract of `project/instrukt/spec/domain/company`
exclusively under the existing bot scopes declared in `### The Slack app` —
requiring no additional scope (`im:write` is not added) and no reinstall of
existing Slack apps:

- **Member listing (`list_members`):**
  - Lists full workspace members by paginating `users.list` (`limit=200`, with
    a hard page bound of 25 pages) under `users:read` and `users:read.email`,
    filtering every user object through the exact full-member admission
    predicate of `### Who is answered` (excluding deactivated accounts, bots,
    Slackbot, guests, and external workspace users) and normalizing each
    supplied email address to lowercase, returning each member's `id`, `name`,
    optional canonical `email`, and `is_admin`.
- **Channel listing (`list_channels`):**
  - Lists reachable joined channels by paginating `users.conversations`
    (`types=public_channel,private_channel`, `exclude_archived=true`,
    `limit=200`, with a hard page bound of 25 pages) under `channels:read` and
    `groups:read`, returning every non-archived channel the bot belongs to with
    `address = #<name>`, `group = None`, opaque `id`, and `is_private`.

Neither command makes idle calls. Under `sdlc/policy/outside-call-cost`,
`instrukt-outside::CallMeter` counts the requests each CLI caller sends.

- `company.members` makes one `auth.test` identity lookup and one `users.list`
  call per page requested, up to 26 charged calls and no `users.conversations`.
- `company.channels` makes one `users.conversations` call per page requested,
  up to 25 charged calls and no `auth.test` or `users.list`.

Each listing requests a first page even for an empty result. As the workspace
grows, each additional cursor followed costs one call until the page cap.
[Slack can return short pages with a continuation cursor](https://docs.slack.dev/apis/web-api/pagination/),
and filtering can discard even a whole page. The number of displayed members
or channels therefore cannot predict the cost. Each invocation repeats the
lookup, so the total grows linearly with requests for the same pages.

- **Target resolution (`resolve_target`):**
  - **Email:** Normalizes to lowercase, calls `users.lookupByEmail` under
    `users:read.email`, and verifies the returned user record through the
    full-member admission predicate (`### Who is answered`). `users_not_found`,
    deactivated users, bots, guests, and users outside the installed workspace
    refuse as `TargetError::NotFound`. A verified full member resolves to their
    Slack user ID as both the opaque `conversation` target and
    `TargetKind::Direct { recipient }`.
  - **Channel (`#channel`):** Paginates `users.conversations`
    (`types=public_channel,private_channel`, `exclude_archived=true`) and
    matches channel names case-insensitively, returning the channel ID
    (`TargetKind::Channel`) or refusing as `TargetError::NotFound` when the
    channel does not exist, is archived, or the bot has not been invited to it.
  - **Raw conversation identifier fallback:** Splits an optional
    `<channel>/<thread_ts>` pair (validating `thread_ts` when present), checks
    `conversations.info` under `channels:read`, `groups:read`, and `im:read`,
    refuses archived or unjoined channels/groups (`is_member != true`), and for
    direct-message channels (`is_im = true`) verifies `channel.user` through
    `users.info` and the full-member admission predicate before admitting the
    target with `TargetKind::Direct { recipient: <channel.user> }` (and
    `TargetKind::Channel` for joined channels/groups).
<!-- planned-change:conversation-context-in-core -->
- **Ordinary DM and channel outreach posting:** Direct outreach posts through
  the ordinary `### Posting` path (`chat.postMessage` with `markdown_text` and
  no `instrukt_private` metadata) under the existing `chat:write` scope. When
  the resolved `conversation` is a verified Slack user ID (from email
  resolution), Slack routes `chat.postMessage(channel: <user_id>)` to that
  member's 1:1 direct message channel natively without calling
  `conversations.open`. Because no `instrukt_private` metadata is attached, the
  outreach post remains visible as conversation context when a member addresses
  the agent in that direct message or channel (`### What reaches the agent`).
<!-- change:conversation-context-in-core -->
- **Ordinary DM and channel outreach posting:** Direct outreach posts through
  the ordinary `### Posting` path (`chat.postMessage` with `markdown_text` and
  no `instrukt_private` metadata) under the existing `chat:write` scope. When
  the resolved `conversation` is a verified Slack user ID (from email
  resolution), Slack routes `chat.postMessage(channel: <user_id>)` to that
  member's 1:1 direct message channel natively without calling
  `conversations.open`. The app's outreach remains available as context
  to the other session receiving a member's response
  (`project/instrukt/spec/feature/company/conversations`).
<!-- /planned-change:conversation-context-in-core -->


## Use cases

### UC-SL1: Connect a company's Slack without exposing the computer

```gherkin
Given a developer has declared a company's Slack connector
When the runner is running
Then messages addressed to the agent in that workspace reach the company's agent
And the computer exposes no public address for them
But when Slack refuses the declared tokens
Then that connector's failure is visible and the company's other work continues
```

<!-- planned-change:conversation-context-in-core -->
### UC-SL2: Reach the agent in a channel only by tagging it

```gherkin
Given people talk in a channel thread where the agent has answered before
When they write messages that do not tag the agent
Then none of them reaches the agent
When someone then tags the agent in that thread in a message that carries a file
Then the agent receives that message's text with the most recent messages written there since the previous message that tagged it
```
<!-- change:conversation-context-in-core -->
### UC-SL2: Reach the agent in a channel only by tagging it

```gherkin
Given people talk in a channel thread where the agent has answered before
When they write messages that do not tag the agent
Then none of them starts a turn
When someone then tags the agent in that thread in a message that carries a file
Then the agent receives the text with the most recent discussion since the later of the receiving session's last post and the previous tag in that thread
And the receiving session's own posts are absent from that discussion
```
<!-- /planned-change:conversation-context-in-core -->

### UC-SL3: Bring the agent into a conversation that is already under way

```gherkin
Given people have been talking in a channel without the agent
When someone tags the agent for the first time there
Then the agent receives that message with the most recent messages before it
```

### UC-SL4: Talk to the agent directly without tagging it

```gherkin
Given a company member opens a direct message with the agent
When they write to it, one message with `/me` and one with a file among them
Then each of their messages reaches the agent with its text without a tag
When they edit or delete one of those messages
Then nothing more reaches the agent
```

### UC-SL5: Read the agent's answer as the agent formatted it

```gherkin
Given the agent answers a company member in Slack with bold text, a list, a link and a code block
When the answer is posted
Then the member sees them rendered, not the Markdown that writes them
And an answer longer than Slack takes in one message arrives in parts, in order, with nothing added to what the agent wrote
```

### UC-SL6: Be answered when the earlier messages cannot be read

```gherkin
Given a member asks a question whose earlier messages Slack cannot return
Then the question stays saved and nothing is delivered to the agent
And the member sees the fixed unavailable status and notice
When Slack returns the earlier messages
Then the agent receives the saved question with its context and the answer posts
```

### UC-SL7: Host multiple named Slack apps in one company home with isolated identities and rate limits

```gherkin
Given a company home declares two named Slack connectors with distinct app and bot tokens
When both connectors receive addressed messages and one hits a provider rate limit
Then each connector carries its declared connector name, keeps its own bot identity and rate-limit waits, and answers through its own Slack app without colliding with the other
```

### UC-SL8: Keep a company's Slack serving until its app is granted file reading

```gherkin
Given a company's Slack connector serves its members through an app installed before it could read files
When the runner admits that connector
Then members who address the agent keep being answered
And the operator sees a finding naming the missing file-reading scope
When the app is reinstalled with the manifest's scopes
Then the finding clears and the files members send can be fetched
```

### Conversation display facts

<!-- planned-change:conversation-context-in-core -->
Capture optionally resolves channel name or DM counterpart through existing
Slack APIs and the name cache. Missing optional scope yields absent facts and
normal delivery. Company owns formatting of the captured title; provider IDs
remain opaque to runner. No new required scope is introduced.
<!-- change:conversation-context-in-core -->
The connector supplies the channel name or direct-message counterpart from
Slack and its name cache when available. It supplies `Slack thread` as the
fallback label. Missing optional scope permits normal delivery.
<!-- /planned-change:conversation-context-in-core -->

## Known caveats

- A message written while the connection is down is read back after it returns,
  as far as Slack still serves it; one older than the answering bound is named to the operator,
  not answered.
- The agent reads no more of a conversation than what accompanies an addressed
  message.
- Reactions are not carried. A message's audio files are transcribed and its
  other files reach the agent readable
  (`project/instrukt/spec/feature/company/message-attachments`).
- An image the agent writes in an answer shows as a link with its text, not as
  an image.
- Formatting of anything that crosses a split can be lost: a code block, a
  table, a list, a quote, and inline formatting such as bold text, inline code
  or a link. Nothing is repaired.
- How Slack renders HTML, and its own mention syntax, inside an answer is not
  documented; the connector passes them on unchanged.
<!-- planned-change:conversation-context-in-core -->
- The agent's earlier answers come back among the accompanying messages as
  Slack returns their text, which can differ from what the agent wrote.
<!-- change:conversation-context-in-core -->
- An app post without usable authorship metadata can appear as context even
  if the receiving session wrote it. Slack's rendering can differ from the
  original text. The app identity alone cannot distinguish sessions.
<!-- /planned-change:conversation-context-in-core -->
- Multiple named Slack apps may serve one company home when declared under distinct `connectors.<name>` entries with `kind: slack`.
- Workspace members whose Slack records carry email addresses are distinguished
  by canonical email in conversation envelopes; only entries whose provider
  record carries no email address remain distinguished by display name or Slack
  ID alone.
<!-- planned-change:conversation-context-in-core -->
- Slack does not promise the order in which it sends messages. A message that
  reaches instrukt after a later-written one of its conversation still gets its
  own turn, and may also appear in the accompanying context fetched from Slack
  for the later message.
- Accompanying context is fetched from Slack up to `context_messages` with no
  per-message receipt tracking; an earlier message within that window can
  reappear in accompanying context across retries, out-of-order arrivals, or
  runner restarts.
<!-- change:conversation-context-in-core -->
- Slack can deliver messages out of order. Each addressed message still
  gets its own turn. The context window follows writing order
  (`project/instrukt/spec/feature/company/conversations`).
<!-- /planned-change:conversation-context-in-core -->

## See Also

- [project/instrukt/adr/0001-slack-socket-mode-transport](../../../adr/0001-slack-socket-mode-transport.md)
- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- https://docs.slack.dev/apis/events-api/using-socket-mode/ — Slack's Socket Mode: the app opens the connection and acknowledges each envelope.
- https://docs.slack.dev/reference/events/app_mention/ — the mention event the app subscribes to.
- https://docs.slack.dev/reference/events/message.im/ — the direct-message event the app subscribes to.
- https://docs.slack.dev/reference/events/message/ — the message subtypes, among them `me_message`, `thread_broadcast`, `message_changed` and `message_deleted`.
- https://docs.slack.dev/reference/events/message/file_share/ — says the subtype is no longer served, and shows a direct message that carries a file with `files` and its text and no subtype.
- https://docs.slack.dev/changelog/2018-05-file-threads-soon-tread/ — says the Events API keeps sending the subtype `file_share`, with the files in a `files` array.
- https://docs.slack.dev/reference/methods/chat.postMessage/ — `markdown_text`: Markdown Slack renders, at most 12,000 characters, never together with `text` or `blocks`; `thread_ts` for a reply in a thread.
- https://docs.slack.dev/reference/block-kit/blocks/markdown-block/ — the Markdown Slack renders, and that an image shows as link text.
- https://docs.slack.dev/reference/objects/user-object/ — the fields that tell a full member from a bot, a guest and a member of another workspace.
- https://docs.slack.dev/messaging/message-metadata/ — message metadata: an `event_type` of letters, digits, underscores and hyphens, attached with the `metadata` argument, needing no registration; `conversations.history` returns it with `include_all_metadata`.
- https://docs.slack.dev/reference/methods/conversations.replies/ — thread read-back with `include_all_metadata` and the applicable history scope.
- https://docs.slack.dev/reference/methods/chat.postMessage/#post-to-a-direct-message-channel — a bot posts in its direct messages with a person by passing the person's user id as the channel, with `chat:write`.
- https://docs.slack.dev/reference/methods/assistant.threads.setStatus/ — the status line: its text, its two-minute limit and its removal when the app replies.
- https://docs.slack.dev/reference/methods/users.list/ — paginated workspace user listing with `users:read` and `users:read.email`.
- https://docs.slack.dev/reference/methods/users.lookupByEmail/ — email-to-user lookup under `users:read.email` (`users_not_found` when absent or deactivated).
