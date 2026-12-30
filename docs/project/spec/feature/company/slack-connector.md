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

<!-- planned-change:one-agent-per-channel -->

| Field | Contract |
| --- | --- |
| `connectors.<name>` | Company home only; `<name>` is a slug identifying the connector within the company home. |
| `kind` | Optional registered connector kind (`slack`); defaults to `<name>` when omitted. |
| `role`, `admit`, `session_scope` | Common connector settings whose behavioral semantics (including `admit` and `session_scope` defaults) are owned by `project/instrukt/spec/feature/company/conversations` and whose `connectors:` map validation and common-field schema (with `role` default) are declared in `project/instrukt/spec/feature/configuration/layered-configuration`. |
| `app_token` | Reference to the Slack app's connection token in the home's secrets file. Required. |
| `bot_token` | Reference to the Slack app's bot token in the home's secrets file, used to read a conversation and to post. Required. |
| `context_messages` | Positive whole number capping how many earlier messages accompany an addressed message. |
| `customer_channels` | Optional list that turns customer channels on and names who is invited (`project/instrukt/spec/feature/company/customer-channels`). |

<!-- change:one-agent-per-channel -->

| Field | Contract |
| --- | --- |
| `connectors.<name>` | Company home only; `<name>` is a slug identifying the connector within the company home. |
| `kind` | Optional registered connector kind (`slack`); defaults to `<name>` when omitted. |
| `role`, `admit`, `session_scope` | Common connector settings whose behavioral semantics (including `admit` and `session_scope` defaults) are owned by `project/instrukt/spec/feature/company/conversations` and whose `connectors:` map validation and common-field schema (with `role` default) are declared in `project/instrukt/spec/feature/configuration/layered-configuration`. |
| `app_token` | Reference to the Slack app's connection token in the home's secrets file. Required. |
| `bot_token` | Reference to the Slack app's bot token in the home's secrets file, used to read a conversation and to post. Required. |
| `context_messages` | Positive whole number capping how many earlier messages accompany an addressed message. |
| `customer_channels` | Optional list that turns customer channels on and names who is invited (`project/instrukt/spec/feature/company/customer-channels`). |
| `channel_agents` | Optional list of channel ids that each have one agent for the whole channel (`project/instrukt/spec/feature/company/channel-agent`). |

<!-- /planned-change:one-agent-per-channel -->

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

The Slack declaration supplies the full app manifest, explains the read
scopes for public channels, private channels and direct messages, and names
`reactions:write` as the scope that places a requested reaction and
`channels:manage` and `channels:join` as the scopes that serve customer channels
alone. After a
scope change, a person who may manage the workspace's Slack apps updates the
app to the manifest and reinstalls it. When Slack then shows another bot token
than the stored one, its holder enters it through private entry. This includes
upgrading an app that lacks access to shared files, to reactions
or to customer channels
(`sdlc/policy/security-awareness`).

The app token is generated in the app's settings as an app-level token with
the scope `connections:write`. The bot token is issued when the app is
installed. The agent hears a channel only once it is in it: a person
invites it, or it enters a customer's channel it sets up.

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
connector with a finding naming it, except `files:read`,
`reactions:write`, `channels:manage` and `channels:join`. The last two are
checked only where `customer_channels` is declared. A bot token without any of
these still serves:
the connector names what is missing and how it is granted in a finding, until
the app is reinstalled with the manifest's scopes. Without `files:read`, every
file it is asked to fetch is one it is not permitted to fetch (Files a message
carried, below). Without `reactions:write`, a requested reaction fails
(Reactions, below). Without `channels:manage` or `channels:join`, what needs it
for a customer channel fails (Customer channels, below). If Slack cannot provide the scope list,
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
ends. A missing `files:read` or `reactions:write` is waited out as the scope
check in the same way while the connector serves: it is checked again when the
wait ends, and the finding clears once Slack names both scopes for the bot
token.

<!-- planned-change:one-agent-per-channel -->

The Slack app is subscribed to mentions of the agent, direct messages to it,
and the notice that a person joined the workspace. Slack sends instrukt nothing
else from the workspace.

<!-- change:one-agent-per-channel -->

The Slack app is subscribed to mentions of the agent, direct messages to it,
the messages of the channels it is in, and the notice that a person joined the
workspace. Slack sends instrukt nothing else from the workspace.

The messages of channels serve only the channels that have one agent
(`project/instrukt/spec/feature/company/channel-agent`): Slack reports a removal,
and an edit in an old thread, in no other way while it happens. Slack sends them
for every channel the app is in. instrukt drops those of other channels, and
those that call nobody start and wake nothing. The subscription uses the scopes
`channels:history` and `groups:history`, which the manifest already holds. An app
created before the manifest named it receives them once an administrator adds
`message.channels` and `message.groups` to its event subscriptions; no reinstall
and no new token is needed.

<!-- /planned-change:one-agent-per-channel -->

### What reaches the agent

| Where | A message is addressed when | The conversation is |
| --- | --- | --- |
| A channel | it tags the agent | the thread the tag is in; a tag outside a thread starts the thread under itself |
| A direct message to the agent | always | that direct-message channel |

<!-- planned-change:one-agent-per-channel -->

A message that does not tag the agent in a channel never reaches instrukt,
whether or not the agent already takes part in that thread.

<!-- change:one-agent-per-channel -->

A message that does not tag the agent in a channel is not addressed, whether or
not the agent already takes part in that thread. In a channel with one agent it
is among what that agent is given when it is next called
(`project/instrukt/spec/feature/company/channel-agent`).

<!-- /planned-change:one-agent-per-channel -->

Live intake, reconnect scans and earlier-message records use the same test
for a newly addressed message. A person writes a new message with no subtype
or with `file_share`, `me_message` or `thread_broadcast`. A direct message
needs no tag. A channel message needs a tag for this app, whether signalled
by a mention event or recorded in the message. Files do not change the test.
A deletion, an app's own post or a bot message does not qualify.

A message Slack marks as edited (`edited`) is reported as an edit, with the
time Slack gives for it, and handled as an edited message
(`project/instrukt/spec/feature/company/conversations`). It does not count as
newly addressed among earlier messages, where it can still contribute its text.

<!-- planned-change:one-agent-per-channel -->

| Where | The connector receives | It does not receive |
| --- | --- | --- |
| A channel | an edited message that tags the agent, as another mention event with the message's own time and the time of the edit | an edit without a tag, one that removes the tag included |
| A direct message | every edit, as a `message_changed` record; one that names no edit, such as an added link preview, is ignored | |

<!-- change:one-agent-per-channel -->

| Where | The connector receives | It does not receive |
| --- | --- | --- |
| A channel | an edited message that tags the agent, as another mention event with the message's own time and the time of the edit | as an edit that concerns the agent: an edit without a tag, one that removes the tag included. In a channel with one agent it is a change that agent is given (`project/instrukt/spec/feature/company/channel-agent`) |
| A direct message | every edit, as a `message_changed` record; one that names no edit, such as an added link preview, is ignored | |

<!-- /planned-change:one-agent-per-channel -->

The event does not say whether the tag is new. The recorded turns decide that.

To tell whether an edited message was the latest in its conversation, the
connector reads what was written after it, up to the edit: the thread for a
reply, the direct-message channel for a direct message, and for a message at
the top of a channel the top-level messages and the replies under it. A thread
reply also sent to the channel belongs to its thread. Messages Slack no longer
has count for nothing. If ten pages do not settle it, it is not established.
The history scopes in the manifest cover these reads; no scope and no event
subscription is added. An edited mention of a message the agent never received
costs one such read for a reply or direct message, two for a top-level message
that has replies, and one more for each further page. Every other edit costs
no read.

### A person joins the workspace

Slack's `team_join` notice carries the record of the person who joined. When
that record meets every requirement of Who is answered, the connector hands the
person's Slack id to the company context, and acknowledges the notice to Slack
only once the join is recorded
(`project/instrukt/spec/feature/company/conversations`, A person joins). A join
that cannot be recorded stays unacknowledged, so Slack sends it again. Any
other record is acknowledged and starts nothing. Reading the notice calls
Slack for nothing.

The notice needs the scope `users:read`, which the manifest already holds. An
app created before the manifest named the notice receives it once an
administrator adds `team_join` to its event subscriptions; no reinstall and no
new token is needed.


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

The sender's name and email address come from that same record and are kept
with the message. The name is the person's display name, their real name when
that is empty, and their Slack id when Slack gives neither. The sender's
administrator flag (`is_admin`) comes from that same freshly read `users.info`
record — `true` when `is_admin`, `is_owner`, or `is_primary_owner` is `true`,
and `false` otherwise, never cached across messages. `is_direct` is `true` for
a direct-message (`im`) conversation and `false` for any channel or group
conversation. The connector posts the refusal supplied by the conversation
core in that same place (`project/instrukt/spec/feature/company/conversations`).

### While the agent works

While a message is unfinished the connector displays the status supplied by
the conversation core (`project/instrukt/spec/feature/company/conversations`)
on Slack's status line. It clears that line when the core clears the status.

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

For a direct message the connector reads that direct-message channel. For a
reply it reads the thread, including the root. When a tag starts a thread
it reads preceding channel history as surrounding discussion. Tags in other
threads do not address this new conversation.

The connector supplies the range before the addressed message, newest first,
to the conversation core and stops when the core has enough
(`project/instrukt/spec/feature/company/conversations`). It identifies the
posting app by its bot or user identity and supplies `context_messages` as
the limit. It excludes Slack notices, private platform messages, and its own
platform voice transcript echo posts. On ordinary posts by this app it passes
any session authorship marker back to the core using the same metadata read.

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

<!-- planned:one-agent-per-channel -->

In a channel with one agent the connector instead supplies the channel as a
whole, and the core decides what of it the agent is given
(`project/instrukt/spec/feature/company/channel-agent`): the top level with
`conversations.history`, back to the time the core names, and a thread from its
root to its end with `conversations.replies`. Both use pages of 200 and
`include_all_metadata`. A thread reply also sent to the channel belongs to its
thread. Of a removed message that had replies Slack keeps a placeholder
(`tombstone`), which the connector reports as removed. A listing that cannot be
read to its end fails the read.

<!-- /planned:one-agent-per-channel -->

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

The connector prefixes the unavailable notice supplied by the conversation
core with the waiting person's Slack mention and a space, and makes one
bounded plain-text post (`project/instrukt/spec/feature/company/conversations`).
For explicit replies and outreach, the connector carries the core's opaque
marker in Slack message metadata on each piece. The marker contains no
member information or message text, and it recognizes the writing session
during context selection. It contains the session's identifier only when that
session asked for the answer (`--reply-to-me`), so that the answer can be
brought back to it.
Answer posts return Slack's raw `ts`, when present, as the
opaque provider message id and its parsed posting time when available. A
successful response without a timestamp still confirms acceptance. No outbound
receipt metadata or provider-history receipt search is used. An uncertain post
is retried from the retained answer and can duplicate an already delivered piece.
The post uses the existing `chat:write` bot scope.

Voice transcript echoes (`project/instrukt/spec/feature/company/message-attachments`)
post via `chat.postMessage` using a Block Kit `rich_text` block: when the
speaker's Slack profile carries a non-blank display name (or real name when
display name is empty), a `rich_text_section` with the unaltered name as a
bold literal `text` element followed by `" said:"` in normal weight, then one
`rich_text_quote` literal `text` element per transcript in message order.
`mrkdwn`, `link_names`, `unfurl_links`, and `unfurl_media` are `false` and
`parse` is `"none"`, with an accessible fallback `text` escaping only `&`,
`<`, and `>`. Each post carries Slack metadata `event_type:
"instrukt_voice_transcript"` with an empty payload so `read_context` excludes
own-app transcript posts. Long transcripts split across ordered pieces under a
conservative 4,000-character piece budget.

### Reading back after a connection

After every connection is established, the connector reads back what was written
while it was not connected:

- For each conversation the app is in (`users.conversations`, types
  `public_channel`, `private_channel` and `im`), it reads recent parent
  messages (`conversations.history`, `limit=200`, newest first, no `oldest`
  cutoff on parents so recent replies to older parent threads remain
  recoverable, bounded to at most `MAX_HISTORY_PAGES_PER_CHANNEL` = 50 API
  calls — the 10,000 most recent top-level messages — per channel, counting
  `invalid_cursor` fallback retries against the cap), the replies after the
  read window's start of each parent whose `latest_reply` is after it
  (`conversations.replies`), and the top-level and direct messages after it. If
  Slack reports replies without a latest reply time, the connector reads those
  replies within the window. A connection still delivers live messages while
  read-back pages through Slack.
- A thread Slack reports missing ends its listing. When a large channel holds
  older history beyond the 50-page (10,000-parent) per-channel bound, the
  connector logs a warning and stops paginating older parents in that channel
  while still recovering all addressed messages and thread replies found within
  its 50 pages and completing the rest of the workspace cleanly so the
  connector's reconnect watermark advances (replies to parent threads older
  than a channel's 10,000 most recent top-level messages fall outside reconnect
  lookback while live Socket Mode still delivers them in real time). An
  unavailable channel or other listing error is reported visibly to the
  operator and leaves the connector's reconnect watermark unadvanced so a later
  reconnect scan retries it (with no per-channel gap-repair tables, retired-gap
  ledgers, or mid-scan page-cursor persistence).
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
- **Outside-call cost and scaling (`sdlc/policy/outside-call-cost`):** A
  reconnect read-back issues `L + C * P + R` Web API reads per reconnect, where
  `L` is `users.conversations` pages, `C` is joined channels/DMs, `P <= 50` is
  bounded `conversations.history` pages per channel (at 200 parents/page, the
  10,000 most recent top-level messages per channel, newest first — omitting
  `oldest` on parents so replies to months-old parent threads stay recoverable
  while strictly capping per-channel scan cost and allowing workspaces with
  large historical channels to complete recovery cleanly), and `R` is
  `conversations.replies` pages for threads with `latest_reply >= from`. Zero
  idle calls occur while Socket Mode stays connected; every call passes through
  the outside gate and is counted under the connector's outside-call meter.

<!-- planned:one-agent-per-channel -->

In a channel with one agent the scan also reads to its end every thread whose
latest reply is of the last thirty days, because an edited or removed reply shows
in no other listing. The core compares it with what the agent was given
(`project/instrukt/spec/feature/company/channel-agent`). That adds, for each
reconnect and each such channel, one `conversations.replies` call per thread and
200 messages in it.

<!-- /planned:one-agent-per-channel -->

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
    a hard page bound of 25 pages; reaching the bound with more pages remaining
    refuses rather than returning a partial list) under `users:read` and
    `users:read.email`, filtering every user object through the exact
    full-member admission predicate of `### Who is answered` (excluding
    deactivated accounts, bots, Slackbot, guests, and external workspace users)
    and normalizing each supplied email address to lowercase, returning each
    member's `id`, `name`, optional canonical `email`, and `is_admin`.
- **Channel listing (`list_channels`):**
  - Lists reachable joined channels by paginating `users.conversations`
    (`types=public_channel,private_channel`, `exclude_archived=true`,
    `limit=200`, with a hard page bound of 25 pages; reaching the bound with
    more pages remaining refuses rather than returning a partial list) under
    `channels:read` and `groups:read`, returning every non-archived channel the
    bot belongs to with `address = #<name>`, `group = None`, opaque `id`, and
    `is_private`.

Neither command makes idle calls. Under `sdlc/policy/outside-call-cost`,
`instrukt-outside::CallMeter` counts the requests each CLI caller sends.

- `company.members` makes one `auth.test` identity lookup and one `users.list`
  call per page requested, up to 26 charged calls and no `users.conversations`.
- `company.channels` makes one `users.conversations` call per page requested,
  up to 25 charged calls and no `auth.test` or `users.list`.
- `mcp.sign-in` with `--to <email>` makes one `auth.test` and one
  `users.lookupByEmail` call (`resolve_target`, Email), and one
  `chat.postMessage` when it sends a link, whatever the size of the workspace.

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
- **Unattended reply destination confirmation (`confirm_reply_destination`):**
  When `instrukt company reply` runs outside an active addressed turn, the
  connector verifies the destination via raw conversation resolution above and,
  when a `<thread_ts>` is present, confirms via `conversations.replies`
  (`limit=1`, under the existing history scopes) that the thread root still
  exists and is not a `tombstone` before posting (adding 1 `conversations.info`
  call, plus `auth.test` + `users.info` for DMs or 1 `conversations.replies`
  call for threads). Missing, archived, unjoined, revoked-DM, or deleted/tombstoned
  thread-root destinations fail closed with zero posts.
- **Ordinary DM and channel outreach posting:** Direct outreach posts through
  the ordinary `### Posting` path (`chat.postMessage` with `markdown_text` and
  no `instrukt_private` metadata) under the existing `chat:write` scope. When
  the resolved `conversation` is a verified Slack user ID (from email
  resolution), Slack routes `chat.postMessage(channel: <user_id>)` to that
  member's 1:1 direct message channel natively without calling
  `conversations.open`. The app's outreach remains available as context
  to the other session receiving a member's response
  (`project/instrukt/spec/feature/company/conversations`).

- **Whether a conversation has begun:** the connector finds the member's
  direct-message channel through `users.conversations` (`types=im`, `limit=200`,
  with a hard page bound of 25 pages) under `im:read`, and reads one page of
  `conversations.history` under `im:history`. The conversation has begun when
  that page holds any message that is not one of Slack's own notices, a private
  message from instrukt included. A member without a direct-message channel has
  no conversation yet. When the page bound is reached without finding the
  channel, or Slack does not answer, the connector says it cannot tell.
  `company.message` with `--first` makes these up to 26 reads besides the calls
  of the same message without it.


### Scheduled messages

The Slack connector implements native zero-token scheduled chat messages
(`project/instrukt/spec/feature/company/conversations`) strictly under the
existing bot scopes declared in `### The Slack app` (`chat:write`, `im:read`,
`channels:read`, `groups:read`, `users:read`, `users:read.email`) — requiring
no additional OAuth scope (`im:write` is not added) and no reinstall of
existing Slack apps:

- **Scheduling (`chat.scheduleMessage`):** Sends `markdown_text` (capped at
  12,000 characters, mutually exclusive with `text` and `blocks`), `post_at`
  (Unix epoch seconds), and optional `thread_ts` (when targeting a raw
  `<channel>/<thread_ts>` thread) under `chat:write`. As with immediate
  outreach, passing a verified Slack user ID (`U...`) from email resolution
  routes directly to that member's DM without calling `conversations.open`;
  Slack returns the resolved channel ID, `scheduled_message_id`, and `post_at`.
  Slack's `metadata` parameter is intentionally omitted on
  `chat.scheduleMessage` because Slack does not deliver scheduled messages that
  carry `metadata`. Slack enforces its 120-day maximum scheduling horizon
  (`time_too_far`) and per-channel 5-minute rate limit (`restricted_too_many`),
  whose errors surface directly without local retry queues.
- **Listing (`chat.scheduledMessages.list`):** Paginates pending messages
  scheduled by this bot token (`limit=200`, hard page bound of 25 pages;
  reaching the bound with more pages remaining refuses rather than returning a
  partial list), returning each message's `id`, destination `channel_id`,
  `post_at`, `date_created`, and `text`. When filtered by `--to`: a `#channel`
  or raw conversation ID passes its channel ID directly; an email target
  resolves the member's user ID and locates their existing DM channel ID via
  bounded `users.conversations(types=im)` under `im:read` (returning empty when
  no DM channel exists yet).
- **Cancelling (`chat.deleteScheduledMessage`):** Deletes a pending scheduled
  message under `chat:write` using `(channel, scheduled_message_id)` and
  requires an affirmative `ok: true` response (refusing an unconfirmed
  response). When the caller supplies `--conversation`, deletion calls
  `chat.deleteScheduledMessage` directly in one request; when omitted, the
  connector locates the entry's `channel_id` through bounded
  `chat.scheduledMessages.list` pagination first and refuses cleanly if not
  found. Slack refuses cancellation for messages already sent, already
  cancelled, or within 60 seconds of `post_at` (`invalid_scheduled_message_id`).

#### Slack scheduled-message call cost

Scheduled-message operations make zero idle calls (`sdlc/policy/outside-call-cost`);
every outside request is counted under its CLI caller on `instrukt-outside::CallMeter`:

- `company.message` with `--at`: target resolution (`auth.test` +
  `users.lookupByEmail` for email, up to 25 `users.conversations` pages for
  `#channel`, or `conversations.info` plus optional `auth.test` and `users.info`
  for raw conversation ID) plus 1 `chat.scheduleMessage` call; zero
  `conversations.open` calls.
- `company.scheduled.list`: without `--to`, 1 `chat.scheduledMessages.list`
  call per page up to 25 charged calls; with `--to`, target resolution (plus up
  to 25 `users.conversations(types=im)` pages for an email filter, returning
  with 0 list calls when no DM channel exists) plus 1 to 25
  `chat.scheduledMessages.list` page calls.
- `company.scheduled.cancel`: with `--conversation`, 1
  `chat.deleteScheduledMessage` call; without `--conversation`, 1 to 25
  `chat.scheduledMessages.list` page calls (stopping on match) plus 1
  `chat.deleteScheduledMessage` call when found (0 delete calls when absent).

### Reactions

The connector places a requested reaction
(`project/instrukt/spec/feature/company/conversations`, Reaction on a message)
with `reactions.add`, the bot token and the scope `reactions:write`.

- **The message.** A Slack message is its channel and its own time (`ts`),
  which is the id the envelopes show. The connector passes that time on
  unchanged. In a conversation `<channel>/<thread_ts>` only the channel counts.
  A message link is an `https` address on a `slack.com` workspace host whose
  path is `/archives/<channel>/p<digits>`: the digits are the message's time
  without its point. The link of a reply also names its thread in a query,
  which selects nothing.
- **The conversation** is checked as a raw conversation identifier is under
  `resolve_target` above, before anything is placed.
- **The reaction** is a Slack emoji name, with or without its colons. Without
  one the connector places `white_check_mark`.
- **The answer.** Only `ok: true` confirms a reaction, and only
  `already_reacted` reports it as already present. `missing_scope` names the
  reinstall that grants the scope. Every other answer fails the request with
  Slack's own error.

`company.react` makes one `conversations.info` and one `reactions.add` call.
A direct message adds one `users.info` and one `auth.test` call. The cost
grows only with the reactions people ask for; there are no idle calls, and a
failed call is not repeated.

### Customer channels

The connector provides the channel operations of
`project/instrukt/spec/feature/company/customer-channels` with the bot token.

- **The channel** is read with `conversations.info` for its id. Its concerns come
  from `is_archived`, `is_private` and `is_channel`, `is_general`,
  `is_ext_shared`, `is_pending_ext_shared` with `pending_shared` and
  `pending_connected_team_ids`, `is_org_shared` with `is_shared` and
  `shared_team_ids`, and `context_team_id` against the workspace the app is
  installed in. A flag Slack leaves out counts as undecided. A channel named by
  `#name` is found in `conversations.list`, archived channels included, which
  shows every public channel and the private ones the app is in.
- **Creating** uses `conversations.create` under `channels:manage`. Only
  `name_taken` means that a channel has the name. Slack does not say which, nor
  whether it is archived or private.
- **Joining** uses `conversations.join` under `channels:join`.
- **Inviting** uses `conversations.invite` under `channels:manage`, at most 1,000
  people a call, with `force`, so that one refused person holds back no other.
  Slack documents no answer for a partly refused call with `force`. The members
  read afterwards decide who is in. An answer whose `errors` name people refuses
  those people, each for its own reason; any other error is a failure of the
  call.
- **People** are the records of `users.list`. A full member is who would be
  answered (Who is answered, above). Bots, Slackbot and deactivated accounts are no
  readers. Everyone else, and an id in `conversations.members` that `users.list`
  does not hold, is from outside.
- **`missing_scope`** names the reinstall that grants the scope, and
  `restricted_action` says that the workspace keeps the app from doing it.

Each listing is read in pages of 200, at most 25 of them. One that goes on after
that fails the command.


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

### UC-SL2: Reach the agent in a channel only by tagging it

```gherkin
Given people talk in a channel thread where the agent has answered before
When they write messages that do not tag the agent
Then none of them starts a turn
When someone then tags the agent in that thread in a message that carries a file
Then the agent receives the text with the most recent discussion since the later of the receiving session's last post and the previous tag in that thread
And the receiving session's own posts are absent from that discussion
```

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
When they edit one of those messages and delete another
Then nothing more reaches the agent
And one fixed reply says that corrections need a new message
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

### UC-SL8: Keep a company's Slack serving until its app is granted new permissions

```gherkin
Given a company's Slack connector serves its members through an app installed before it could read files or place reactions
When the runner admits that connector
Then members who address the agent keep being answered
And the operator sees a finding naming both missing permissions and how they are granted
But a requested reaction fails and names the missing permission
When the app is reinstalled with the manifest's scopes
Then the finding clears, the files members send can be fetched and a requested reaction is placed
```

### UC-SL9: Be met by the company's agent on joining the workspace

```gherkin
Given a company whose agent serves its Slack workspace
When a person joins that workspace as a full member
Then the company's agent is set to work for that person without anyone asking
And it is set to work once, however often Slack reports that person's joining
But when a guest joins
Then the agent is not set to work
```

### UC-SL10: Tag the agent afterwards while the channel moves on

```gherkin
Given a member's reply is the last message in a Slack thread and does not tag the agent
And people keep writing in the channel and in other threads
When the member edits that reply to tag the agent
Then the agent receives the edited reply and answers in that thread
```


### Conversation display facts

The connector supplies the channel name or direct-message counterpart from
Slack and its name cache when available. It supplies `Slack thread` as the
fallback label. Missing optional scope permits normal delivery.

## Known caveats

- A person who joins while the connection is down is reported only if Slack
  sends the notice again after it returns. A guest who later becomes a full
  member is not reported. Both are met when an administrator asks or when they
  write to the agent.
- Slack does not document whether it sends the notice when a person is invited
  or when they first sign in. An invited person who has not signed in yet counts
  as a full member here.


- Slack documents neither that editing a tag into a message sends another
  mention event nor that this event carries the time of the edit. The connector
  relies on both. If Slack sends no event, the edit goes unnoticed.
<!-- planned-change:one-agent-per-channel -->

- An edit that removes the tag, or that never had one, does not reach instrukt
  from a channel.

<!-- change:one-agent-per-channel -->

- An edit that removes the tag, or that never had one, gets no reply in a
  channel. In a channel with one agent, that agent is given it when it is next
  called.

<!-- /planned-change:one-agent-per-channel -->

<!-- planned-change:one-agent-per-channel -->

- An edit made while the connection is down is found by the reconnect scan on
  the top-level and direct messages it reads, however old they are, and on
  thread replies written since the start of its window. An edit of an older
  thread reply goes unnoticed.

<!-- change:one-agent-per-channel -->

- An edit made while the connection is down is found by the reconnect scan on
  the top-level and direct messages it reads, however old they are, and on
  thread replies written since the start of its window. An edit of an older
  thread reply goes unnoticed, except in a channel with
  one agent (`project/instrukt/spec/feature/company/channel-agent`).

<!-- /planned-change:one-agent-per-channel -->

- Replies in a thread under a direct message do not count when the connector
  looks for later messages in that direct-message channel.

- A message written while the connection is down is read back after it returns,
  as far as Slack still serves it; one older than the answering bound is named to the operator,
  not answered.

<!-- planned-change:one-agent-per-channel -->

- The agent reads no more of a conversation than what accompanies an addressed
  message.

<!-- change:one-agent-per-channel -->

- The agent reads no more of a conversation than what accompanies an addressed
  message, except in a channel with one agent
  (`project/instrukt/spec/feature/company/channel-agent`).

<!-- /planned-change:one-agent-per-channel -->

- Reactions people place do not reach the agent. A message's audio files are transcribed and its
  other files reach the agent readable
  (`project/instrukt/spec/feature/company/message-attachments`).
- An image the agent writes in an answer shows as a link with its text, not as
  an image.
- Formatting of anything that crosses a split can be lost: a code block, a
  table, a list, a quote, and inline formatting such as bold text, inline code
  or a link. Nothing is repaired.
- How Slack renders HTML, and its own mention syntax, inside an answer is not
  documented; the connector passes them on unchanged.
- An app post without usable authorship metadata can appear as context even
  if the receiving session wrote it. Slack's rendering can differ from the
  original text. The app identity alone cannot distinguish sessions.
- Multiple named Slack apps may serve one company home when declared under distinct `connectors.<name>` entries with `kind: slack`.
- Workspace members whose Slack records carry email addresses are distinguished
  by canonical email in conversation envelopes; only entries whose provider
  record carries no email address remain distinguished by display name or Slack
  ID alone.
- Slack can deliver messages out of order. Each addressed message still
  gets its own turn. The context window follows writing order
  (`project/instrukt/spec/feature/company/conversations`).
- Messages scheduled via `chat.scheduleMessage` omit Slack `metadata` (Slack
  drops scheduled messages carrying `metadata`), so a delivered scheduled
  message carries no session-authorship marker and can appear as ordinary app
  context in later turns.
- Slack limits scheduled messages to 120 days ahead and rejects cancellation
  within 60 seconds of `post_at`.

## See Also

- [project/instrukt/adr/0001-slack-socket-mode-transport](../../../adr/0001-slack-socket-mode-transport.md)
- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- https://docs.slack.dev/apis/events-api/using-socket-mode/ — Slack's Socket Mode: the app opens the connection and acknowledges each envelope.
- https://docs.slack.dev/reference/events/app_mention/ — the mention event the app subscribes to.
- https://docs.slack.dev/reference/events/message.im/ — the direct-message event the app subscribes to.
- https://docs.slack.dev/reference/events/team_join/ — the notice that a person joined, with their user record, under `users:read`.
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
- https://docs.slack.dev/reference/methods/chat.scheduleMessage/ — native scheduled message delivery with `markdown_text`, `post_at` (up to 120 days), optional `thread_ts`, DM delivery by user ID, and documented `metadata` drop bug.
- https://docs.slack.dev/reference/methods/chat.scheduledMessages.list/ — paginated pending scheduled message listing for the app's bot token.
- https://docs.slack.dev/reference/methods/chat.deleteScheduledMessage/ — cancelling a pending scheduled message under `chat:write` (refused within 60 seconds of delivery).
- https://docs.slack.dev/reference/methods/reactions.add/ — placing a reaction on a message by channel and `timestamp` under `reactions:write`, with its errors, among them `already_reacted`.
- https://docs.slack.dev/reference/methods/conversations.create/ — creating a public channel, its name rules and `name_taken`.
- https://docs.slack.dev/reference/methods/conversations.invite/ — inviting up to 1,000 people, and `force`.
- https://docs.slack.dev/reference/methods/conversations.join/ — entering a public channel under `channels:join`.
- https://docs.slack.dev/reference/objects/conversation-object/ — the flags that say who a channel is shared with.
