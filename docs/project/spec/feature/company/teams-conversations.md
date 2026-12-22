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

The setup lists each required permission, its purpose, reach and approver.
The tenant administrator authorizes Microsoft Graph reads for files,
tenant membership and the configured Entra administrator mapping. The app
requests resource-specific consent for channel messages in the installed
team (`ChannelMessage.Read.Group`) and group chat messages in the installed
chat (`ChatMessage.Read.Chat`). Setup identifies the corresponding owner’s
installation consent and makes clear that this includes unmentioned messages.
Missing grants are identified before setup is reported complete.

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

The connector supplies earlier discussion from the consented group chat or
channel thread, including messages without a mention. It preserves speakers,
addressing and authorship evidence and supplies the context limit. Reading
a message for context never starts a turn or authorizes its writer to act.
No other chat or thread, private platform message or service notice enters
that discussion. A failed required read is distinct from an empty discussion.
Admission, context selection and explicit replies follow
`project/instrukt/spec/feature/company/conversations`. Personal chat answers
are posted as native Teams Markdown; shared group-chat and channel answers are
rendered in Adaptive Cards that carry authorship evidence so the connector can
reconcile its own posts when reading discussion context.

<!-- planned:voice-transcript-echo -->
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
<!-- /planned:voice-transcript-echo -->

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
  page fetched and one per selected speaker who needs enrichment. Personal
  chat needs no history read.
- **Files.** Count one call per drive, folder or item lookup and per page of
  roster, permissions, site group or directory membership. Count each
  association and access recheck again. A personal lookup by relative path
  adds one item read. Content costs up to two requests per fetch, including
  any separate download after a redirect.
<!-- planned-change:voice-transcript-echo -->
- **Posting.** Each answer part, notice, refusal, private message or
  supported status operation costs one send.
<!-- change:voice-transcript-echo -->
- **Posting.** Each answer part, voice transcript echo part, notice, refusal,
  private message or supported status operation costs one send.
<!-- /planned-change:voice-transcript-echo -->
- **Scheduled messages.** Native scheduled chat messages
  (`instrukt company message --at`, `instrukt company scheduled list`, and
  `instrukt company scheduled cancel`) are unsupported on Teams and are refused
  locally with zero Microsoft Graph or Bot Connector requests, allowing company
  agents to fall back cleanly to runtime scheduling
  (`project/instrukt/spec/feature/company/conversations`).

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
