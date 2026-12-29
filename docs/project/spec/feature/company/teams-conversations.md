---
description: Members bring their company’s agent into a Teams discussion with its context and files, and designated Entra administrators can act for the company.
---
# Microsoft Teams Conversations — Spec

## What it is

Members can ask the company’s agent for help without leaving Teams. They
choose the audience by asking privately or bringing the agent into a shared
discussion. The answer stays with that audience.

## Canonical fields

### Company and bot

The Teams setup available through
`project/instrukt/spec/feature/configuration/configuration-editing` identifies
how to register the company’s Azure-managed bot and its Entra application,
enable Teams, route the public HTTPS endpoint, and package and install the
Teams app. It names each credential and its company secret. Setup and
diagnostics never display credential values.


The setup lists each permission, its purpose, reach and approver.
The tenant administrator authorizes Microsoft Graph reads for files,
tenant membership and the configured Entra administrator mapping, and
optionally for the messages of chats the app is installed in
(`Chat.Read.WhereInstalled`). The app requests resource-specific consent for
channel messages (`ChannelMessage.Read.Group`) and channel names
(`ChannelSettings.Read.Group`) in the installed team and group chat messages in
the installed chat (`ChatMessage.Read.Chat`). Setup identifies the corresponding
owner’s installation consent and makes clear that this includes unmentioned
messages. Missing required grants are identified before setup is reported
complete. Without an optional grant, or in a team that installed the app
before it asked for channel names, everything else keeps working and what needs
the grant is refused with its name.


Only authenticated Teams deliveries for the configured tenant and bot can
reach the declaring company. A request that cannot be verified or matched
unambiguously produces no conversation or post. The connector uses only a
verified destination for replies. It never falls back to a wider audience
when the intended conversation is unavailable
(`sdlc/policy/security-awareness`).

### Address and audience

A person addresses the bot by writing to it in personal chat or by mentioning
that bot in a group chat or channel. A name in plain text, a mention of the
team or a reply without a bot mention does not address it in a shared space.
The bot’s own posts and service notices never start turns.

The connector preserves the sender, message, time, conversation and any
channel thread. It distinguishes the addressing mention from the member’s
words. It checks for current full membership in the configured tenant.
Guest access or participation in a chat alone does not establish membership.
For each addressed message the connector checks the speaker’s Entra identity
against the directory roles or security groups the company designates in
that tenant. Only a full member with a current active assignment to a
designated role or current membership in a designated group qualifies as
an administrator. Team ownership and installation consent confer no such
authority. An unavailable check leaves standing unresolved
(`sdlc/policy/security-awareness`).

Teams reports an edit of a message as a message update of type `editMessage`,
in personal chat and, under the installed consent, for every message in the
group chat or team. The connector reports it as an edit
(`project/instrukt/spec/feature/company/conversations`), with the time of the
update. In a shared space it addresses the bot when the update mentions the
bot; an update without that mention is passed on without its text. A restored
message is no edit, and it starts nothing.


To tell whether an edited message was the latest in its conversation, the
connector reads the discussion it already has consent for: the group chat, the
channel thread of a reply, or for a post at the top of a channel the replies
under it and the channel's posts. It counts what people wrote between the
message and its edit. A deleted message counts for nothing. An edited post that
is missing from the posts read counts as not established. In personal chat it
does not establish this.


The agent receives the text of the update it accepted. When Microsoft's record
of an addressed message shows an edit, the connector keeps the text from the
notification, so a later edit changes neither the request nor whether it is
delivered. An edited message does not count as newly addressed among earlier
messages, where it can still contribute its text.


The connector supplies earlier discussion from the consented group chat or
channel thread, including messages without a mention. It preserves speakers,
addressing and authorship evidence and supplies the context limit. Reading
a message for context never starts a turn or authorizes its writer to act.
No other chat or thread, private platform message or service notice enters
that discussion. A failed required read is distinct from an empty discussion.
Admission, context selection and explicit replies follow
`project/instrukt/spec/feature/company/conversations`. Personal chat answers
are posted as native Teams Markdown. Group-chat and channel answers, and
outreach everywhere, are rendered in Adaptive Cards that carry authorship
evidence, because Microsoft Graph returns that evidence from a card alone.

In a personal chat the connector supplies the outreach posted there since the
member last wrote. The answers given there are not supplied again, and neither
is a private platform message. When Microsoft does not let the connector read
that chat, nothing earlier is supplied, the operator's log says why, and the
message is delivered all the same. Only a temporary failure makes it wait.


Voice transcript echoes (`project/instrukt/spec/feature/company/message-attachments`)
render as an Adaptive Card across personal chats, group chats, and channel
threads using `RichTextBlock` `TextRun` elements (which do not parse Markdown)
so unaltered Entra `displayName` text renders bold (`weight: "bolder"`) before
normal-weight `" said:"`, and each verbatim transcript renders inside an
emphasized `Container` with typographic quote runs. Each card carries the
non-visible element ID `"instrukt:voice-transcript:v1"` so shared-space
discussion capture excludes own-bot transcript posts. Long transcripts split
across ordered cards within `TEAMS_MESSAGE_LIMIT` and the Bot Connector
Adaptive Card payload ceiling.


### Writing to members and channels

The connector implements the member and channel listing, target resolution and
first-contact check of `project/instrukt/spec/feature/company/conversations`.
Microsoft confirms each destination when it is resolved. A destination that is
not confirmed is refused, and no other takes its place.

- **Members** are the tenant's enabled `Member` accounts, the rule that also
  admits a speaker, with their primary mail address and their standing under
  the configured administrator mapping.
- **A member by email** is the one full member with that primary mail address.
  The connector opens their personal chat, which posts nothing. A member who
  never wrote to the bot is reached the same way. When the app is not installed
  for them, Teams opens no chat and the call is refused saying so.
- **Channels** are the standard channels of the teams that installed the app,
  without the archived ones. When no team shows its channels, the listing is
  refused with what is missing, and is not empty.
- **A channel by name** is `#<team>/<channel>`, or `#<channel>` when only one
  team has a channel of that name. With more, the call is refused and names
  them. The message starts a new post in the channel.
- **A conversation by its id** is a channel, a thread, or a chat the bot has
  answered in. The thread's first post, the group chat's roster or the member's
  standing is read before anything is posted. A deleted thread or a chat the app
  has left is refused.
- **A private platform message** (`project/instrukt/spec/domain/company`) goes to
  the recipient's personal chat, opened for them when they never wrote.
<!-- planned-change:slack-teams-connector-parity -->
- **First contact and the answer brought back** need `Chat.Read.WhereInstalled`.
  Without it a first message, and a question whose answer has to come back, are
  refused before anything is posted.
<!-- change:slack-teams-connector-parity -->
- **First contact and the answer brought back:** In personal chats, `--first`
  and `--reply-to-me` need `Chat.Read.WhereInstalled`. In shared spaces,
  `--reply-to-me` verifies the installed RSC message-read consent
  (`ChatMessage.Read.Chat` for group chats, `ChannelMessage.Read.Group` for
  channels and threads) before posting. Without the required read consent,
  nothing is posted and the refusal names the missing consent.
- **Unattended replies:** When `instrukt company reply` runs outside an active
  addressed turn (such as a runtime scheduled wakeup), the connector confirms
  the held destination through Microsoft before posting — full enabled Entra
  membership and personal app installation for personal chats, roster access
  for group chats, and team access plus an undeleted thread root for channel
  threads — while preserving native personal Markdown rendering and failing
  closed on revoked access or unavailable verification
  (`sdlc/policy/security-awareness`).
- **Outage notices and status:** After one minute of unavailability, the
  connector posts one best-effort Adaptive Card notice in the exact
  conversation or channel thread mentioning only the verified waiting member's
  Entra object ID (`msteams.entities`), without fabricating a mention for
  another member. When the waiting member's mention cannot be verified (for
  example when the activity carries no usable display name and the fallback
  directory lookup fails, the account is missing, or the person is no longer an
  enabled full member), the notice still posts without a mention and the
  operator log records the omission once with company, connector, conversation,
  message, item, and a distinguishing cause, without message text, raw response
  bodies, URLs, or credentials; a notice that keeps its mention produces no
  such record. Status updates (`instrukt company status`) emit best-effort
  ephemeral typing indicators only; curated status text is ignored and clearing
  is a no-op because Teams exposes no editable thread status bar.
<!-- /planned-change:slack-teams-connector-parity -->

A destination belongs to the bot it was resolved for. Another bot in the same
tenant has its own personal chats and installations, and neither its references
nor its destinations are accepted here (`sdlc/policy/security-awareness`).



### Reactions

The connector places a requested reaction
(`project/instrukt/spec/feature/company/conversations`, Reaction on a message)
as the bot itself, with the Bot Connector's call for one reaction on one
message. That call needs no consent of its own. A reaction placed through
Microsoft Graph is a signed-in person's and is not used.

- **The message** is its conversation and its own id, as the envelopes show
  them. In a channel the conversation names the thread, and the message is the
  post it began with or one of its replies. When only the channel is named, the
  message is the post at the top of a thread.
- **A message link** is an `https` address on a Teams host whose path is
  `/l/message/<conversation>/<message>`. For a channel its `parentMessageId`
  names the thread and selects nothing else. A link that names another tenant is
  refused. The link of a personal chat names that chat as Microsoft Graph does,
  and is accepted only for a chat with this bot.
- **The conversation** is resolved as an outreach target is, before anything is
  placed: under the current registration, with the reference held for it if
  there is one. No other conversation takes its place.
- **The reaction** is one of Microsoft's reaction ids, such as `like`. Without
  one the connector places `2705_whiteheavycheckmark`, the green check mark. A
  name that cannot be such an id is refused with the address of Microsoft's
  list. Other reactions on the message stay, the bot's own included.
- **The answer.** Only Teams' success status confirms a reaction. Teams gives
  the same answer when the bot had placed it before, so the connector reports
  that as not known. When Teams gives no answer or fails while handling the
  request, the reaction may have been placed. The refusal says so, and that
  asking again cannot place it twice.


### Files

The connector identifies files attached to the addressed Teams message in
personal chats, group chats and channels, including stored documents absent
from the bot notification. It uses consented Microsoft Graph access only
for files verified as shared with that audience on that message. A pasted
URL or an attachment on a context message does not authorize retrieval.
It fetches content only after admission and reports inaccessible files
under `project/instrukt/spec/feature/company/message-attachments`.

### Microsoft call cost

Count every Microsoft request as charged, including failures after sending,
under its caller (`sdlc/policy/outside-call-cost`). A healthy idle connector
makes zero calls per hour, regardless of the number of registrations, people
or installed conversations. Schema inspection and validation are local.

- **Startup and credentials.** Each registration needs one token exchange
  per required audience and one read per mapping probe or page. A missing
  or expired token adds one exchange for that audience on demand.
- **Intake.** A signing-key refresh costs up to two reads for discovery
  and keys. Concurrent verifications share a refresh. With current keys,
  an ignored activity costs zero calls.


- **Standing and discussion.** Each addressed question costs one speaker
  lookup and one call per mapping read, membership batch or active assignment
  page, including batches for groups assigned a role. After admission, add
  one team lookup when needed, one read per addressed record or discussion
  page fetched and one per selected speaker who needs enrichment. In personal
  chat, add one read per page back to what the member wrote before, also when
  the chat consent is missing.


- **Edited messages.** An edit that mentions the bot, of a message the agent
  never received, adds one read per page of the group chat or thread. A post at
  the top of a channel adds one team lookup when needed, one page of channel
  posts and one read per page of its replies. Reading stops after the page
  bound for discussion. Every other edit costs no read.

- **Files.** Count one call per drive, folder or item lookup and per page of
  roster, permissions, site group or directory membership. Count each
  association and access recheck again. A personal lookup by relative path
  adds one item read. Content costs up to two requests per fetch, including
  any separate download after a redirect.
- **Posting.** Each answer part, voice transcript echo part, notice, refusal,
  private message or supported status operation costs one send.


- **Members.** Listing costs one read per page of members, one per administrator
  group, one per page of a role's assignments, and one per page of the members
  of each group so designated. It does not grow per member.
- **Channels.** Listing costs one read per page of the tenant's teams, one per
  page of each team's channels, whether or not the app is installed there. A
  code-owned bound on the number of teams refuses the listing in a larger
  tenant. A channel's name alone costs the same
  reads, and its id those up to the team it is found in. An address that names
  its team reads that team alone.
<!-- planned-change:slack-teams-connector-parity -->
- **Outreach.** An email costs one member lookup and one opening of the chat. A
  thread costs one read of its first post, and a group chat one roster read.
  `--first` adds one read, and `--reply-to-me` to a member one per part.
  A private message to a member who never wrote costs one member lookup and
  one opening.
<!-- change:slack-teams-connector-parity -->
- **Outreach and unattended replies.** An email costs one member lookup and one
  opening of the chat. A thread costs one read of its first post, and a group
  chat one roster read. `--first` adds one read; `--reply-to-me` adds one
  history-readability check per part for personal chats, group chats, and
  named channels (threads reuse the thread-root check). An unattended or
  cross-conversation `instrukt company reply` adds the same destination
  confirmation calls as a held conversation target before posting. A private
  message to a member who never wrote costs one member lookup and one opening.
  An outage notice reuses the activity-recorded display name when the waiting
  member matches the stored reply reference (zero Graph calls) and otherwise
  makes at most one best-effort user lookup.
<!-- /planned-change:slack-teams-connector-parity -->


- **Scheduled messages.** Native scheduled chat messages
  (`instrukt company message --at`, `instrukt company scheduled list`, and
  `instrukt company scheduled cancel`) are unsupported on Teams and are refused
  locally with zero Microsoft Graph or Bot Connector requests, allowing company
  agents to fall back cleanly to runtime scheduling
  (`project/instrukt/spec/feature/company/conversations`).


- **Reactions.** `instrukt company react` costs what resolving the conversation
  costs as an outreach target, and one Bot Connector call. A failed call is not
  repeated.


Each repeated attempt costs the requests it actually sends. Growth follows
the registrations started and the batches, pages, files and posts needed
for active requests. No periodic tenant scan contributes to the count.

## Known caveats

Every Teams answer — personal and shared-space alike — splits strictly by
character count at the connector's declared per-message character limit,
regardless of formatting. Shared group-chat and channel replies additionally
render inside Adaptive Card `TextBlock` elements rather than plain Markdown
messages so each bot post carries structured authorship evidence readable back
through Microsoft Graph; Adaptive Card `TextBlock` elements support a narrower
Markdown subset than personal chat (for example, no arbitrary HTML or complex
nested tables) and enforce a fixed card payload size ceiling.

An edited message has these limits:

- Microsoft documents the message update without showing its text or mentions.
  An update without them counts as one that does not mention the bot.
- In personal chat an edit of a message the agent never received always leads
  to the request for a new message, because the connector cannot establish that
  it was the latest.
- Microsoft orders a channel's posts by the latest activity in each thread. The
  connector reads the first 50. In a channel where more than 50 threads were
  active since the message was written, a later post can be missed.
- The files of an accepted message come from Microsoft's current record. A file
  that a later edit removed is not available.
- An edit Teams fails to deliver is not read back later.


Writing to members and channels has these limits:

- Microsoft documents `Chat.Read.WhereInstalled` for one-to-one chats where the
  app is installed, and Graph names it among the permissions that read a chat's
  messages. Its page for that read does not list it. A tenant's own test
  establishes that it works there.
- Graph and the Bot Connector name a personal chat differently. The connector
  derives Graph's name from the member and the bot. If Graph does not know it,
  `--first` answers that it cannot tell.
- Private and shared channels are out of reach. Microsoft lets a bot into both
  kinds or neither, and a shared channel can have readers from other
  organizations, so the app package does not ask for them.
- Teams puts each part of a long message to a channel in a post of its own.
- Outreach goes through Microsoft's public-cloud endpoint, unless the
  conversation has brought its own. Tenants in the government clouds are not
  covered.



Reactions have these limits:

- Microsoft documents that a reaction fails when the message is deleted or the
  app is no longer in the conversation. It does not document which status Teams
  answers with, nor what it does with an id outside its list. A tenant's own
  test establishes both.
- A link from a personal chat carries the message id of the Teams app. Where the
  Bot Connector knows the message under another id, Teams does not find it and
  the reaction is refused.
- Teams accepts two reactions per second from one bot.


<!-- planned:slack-teams-connector-parity -->
Provider differences compared to Slack and outstanding live-tenant checks:

- **Native scheduled chat messages:** Neither Microsoft Bot Framework nor
  Microsoft Graph exposes a bot scheduled-send, list, or cancel API (the Teams
  desktop "Schedule send" control is human-client-only). Teams refuses
  `instrukt company message --at` and `instrukt company scheduled list|cancel`
  locally with zero Microsoft calls; supported alternatives are documented
  runtime scheduling (`company/procedure/scheduling`) and committed
  `company.yaml` scheduled routines.
- **Automatic workspace-join events (`company.member_joined`):** Microsoft
  Teams has no tenant-wide workspace-join event; `installationUpdate` and
  `conversationUpdate` fire for existing employees during app rollouts and are
  documented by Microsoft as delayed or omitted under admin-policy installs.
  Supported alternatives are administrator-triggered welcomes
  (`instrukt company members` + `instrukt company message --to <email> --first`)
  and welcoming members on their first direct message (`company/procedure/onboarding/person`).
- **Customer channel provisioning:** Unsupported on Teams (distinct from
  disabled). Teams standard channels inherit parent Team membership rather than
  per-channel invitations, and channel creation requires additional Microsoft
  Graph write consent (`Channel.Create` / `Channel.Create.Group`) not requested
  by the app package.
- **Status bar and reactions:** Teams exposes only ephemeral typing indicators
  (no persistent editable status bar) and does not report whether the bot had
  previously placed a reaction; neither Slack nor Teams removes reactions.
- **Thread archival on held replies:** Live destination confirmation for a
  held channel thread confirms team access and an undeleted thread root under
  `ChannelMessage.Read.Group` without requiring `ChannelSettings.Read.Group`;
  if Microsoft rejects a post to an archived channel, the send fails closed
  without falling back to another destination.
- **Synthetic vs. live-tenant verification:** Repeatable parity tests run
  against synthetic identities, controlled mock Microsoft/Slack/T3 fixtures,
  and isolated homes. Real Entra tenant consent behavior, real Teams client
  rendering of Adaptive Card `msteams.entities` mentions, and live runtime
  scheduled-task timer persistence across real runtime restarts remain
  live-tenant checks performed on the tenant during onboarding.
<!-- /planned:slack-teams-connector-parity -->

## Use cases

### UC-TM1: Ask privately in Teams

```gherkin
Given a company member has a personal chat with the company’s Teams bot
When the member asks a question there without mentioning the bot
Then the question is addressed to the agent
And the agent’s answer appears only in that personal chat
```

### UC-TM2: Bring the agent into a channel thread

```gherkin
Given a company member is discussing a question in a Teams channel thread
And the team has granted access to the discussion
And a message in that thread names the bot in plain text
When the member mentions the bot in a follow-up question
Then only the follow-up addresses the agent
And the connector supplies the earlier discussion in that thread as context
And the agent’s answer appears as a reply in that thread
```

### UC-TM3: Share a document with the agent in a group chat

```gherkin
Given a company member can ask the agent for help in a connected Teams group chat
When the member mentions the bot and attaches a document shared with that chat
Then the connector makes the attached document available with the question
```

### UC-TM4: Identify a company administrator in Teams

```gherkin
Given the company designates an Entra security group for its administrators
And a full tenant member belongs to that group without owning the team
When the member addresses the Teams bot
Then the connector identifies that speaker as a company administrator
```

### UC-TM5: Mention the bot in a message already sent

```gherkin
Given a member's reply is the last message in a Teams channel thread and does not mention the bot
And people keep writing in other threads of that channel
When the member edits the reply to mention the bot
Then the agent receives the edited reply and answers in that thread
When the member then edits the mention out again
Then one fixed reply in that thread says that corrections need a new message
And nothing more reaches the agent
```


### UC-TM6: Write to a colleague who has never used the bot

```gherkin
Given a colleague has the company's app in Teams and has never written to it
When the agent writes to them by their email address
Then the message appears in their personal chat with the bot and nowhere else
And when they answer there, the agent sees the message it answers
But when the app is not installed for a colleague, or the address is a guest's
Then the agent learns why the message cannot be sent and nothing is posted
```

### UC-TM7: Post in one channel among several teams

```gherkin
Given two teams that added the bot each have a channel with the same name
When the agent posts to that channel by its name alone
Then it is told which channels the name could mean and nothing is posted
When the agent names the team as well
Then the message starts a new post in that team's channel and nowhere else
When the agent writes to a thread of that channel
Then the message appears as a reply in that thread
But a channel of a team without the bot, or a deleted thread, is refused and nothing is posted
```

