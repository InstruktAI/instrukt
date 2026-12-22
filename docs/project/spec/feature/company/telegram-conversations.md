---
description: Telegram conversations — people converse privately with a company's agent through a Telegram bot over an outbound connection with no public address, integrating with public visitor assistance while preserving stable Telegram user identities, formatted replies, attachments, and fail-closed workspace admission.
---

# Telegram Conversations — Spec

## What it is

The Telegram connector joins a company's Telegram bot to that company's
public help desk as one of the company's equal customer channels alongside
WhatsApp and the embeddable website chat widget. instrukt polls Telegram
outward, so the Telegram connector itself needs no public inbound address and
no webhook (public visitor email verification still uses the public HTTPS
landing page owned by `project/instrukt/spec/feature/company/visitor-assistance`).
A person opens a private chat with the bot and every message they
write addresses the agent without needing a mention. The connector acts as a
thin protocol adapter translating Telegram traffic to and from the company
conversation event lane (`project/instrukt/spec/feature/company/conversations`)
and implements the company connector contract
(`project/instrukt/spec/domain/company`).

Telegram is a customer conversation channel, not a company-internal workspace
or owner notification channel. When declared with public visitor admission
(`admit: public_visitors`), private Telegram chats route directly into the
channel-neutral public visitor assistance flow
(`project/instrukt/spec/feature/company/visitor-assistance`), preserving every
sender's stable numeric Telegram identity across returning visits. Under
workspace-only admission policies (`members` and `admins_only`), because
Telegram has no company workspace directory and nobody is listed locally, the
connector fails closed.

## Canonical fields

### Declaration and setup

A Telegram connector is declared under `connectors.<name>` in a company home
(`project/instrukt/spec/feature/configuration/layered-configuration`), with
its published declaration and BotFather setup instructions shown by
`instrukt config schema --company <name> connectors.telegram`
(`project/instrukt/spec/feature/configuration/configuration-editing`).
Multiple named Telegram connectors may be declared in one company home with
`kind: telegram` (omitted when `<name>` is `telegram`), each with its own bot
token, identity, and rate-limit state.

- **Bot token:** Required reference to the Telegram bot token stored in the
  company home's protected secrets file; literal tokens are rejected by
  configuration validation. The bot token is never printed in setup output,
  logs, operator status, error diagnostics, or event payloads, even though
  Telegram's Bot API carries the token in request paths
  (`sdlc/policy/security-awareness`).

### Connection and intake

`instrukt run` verifies the bot token with Telegram at admission and opens an
outbound long-polling loop per declared Telegram connector, needing no public
ingress. A token Telegram refuses, an unreachable Telegram endpoint, or a
conflicting webhook or concurrent poller on the same bot token is surfaced as
a visible connector failure for that company while other connectors and local
work continue.

Every Telegram API request passes through the outside gate
(`project/instrukt/design/architecture/outside-gate`), respecting Telegram
rate-limit retry windows and counting outside calls under the connector's
caller without leaking the bot token.

| Where | A message is addressed when | The conversation is |
| --- | --- | --- |
| A private chat with the bot | always (including an initial `/start` message) | that private chat |
| A group, supergroup, or channel | never | ignored with no reply and no turn |

Edits to earlier messages, messages authored by bots, channel posts, and
non-private chats do not start turns. Live updates are acknowledged to
Telegram only after durable retention onto the local conversation lane;
messages written while the connector was temporarily disconnected arrive
through Telegram's pending update queue on reconnect, and updates older than
the conversation answering bound are not answered and are surfaced to the
operator (`project/instrukt/spec/feature/company/conversations`).

### Sender identity and admission

For every addressed private message, the connector preserves the sender's
stable numeric Telegram user identifier, display name (derived from Telegram's
name or username, falling back to the numeric user identifier when absent),
and stable private-chat conversation identifier — even when the sender has no
Telegram username, no email address, and no company membership. Because
Telegram provides no email address, canonical email is absent on Telegram
sender records.

- **Public visitor admission (`admit: public_visitors`):** Private Telegram
  messages route strictly into the channel-neutral public visitor assistance
  flow (`project/instrukt/spec/feature/company/visitor-assistance`), where the
  email wall links the visitor's stable Telegram sender and private-chat
  conversation identifiers to their verified email address and runs jailed
  assistance — never an unjailed `company-agent` session.
- **Workspace-only admission (`members` and `admins_only`):** Under
  `project/instrukt/spec/feature/company/conversations` (Who is answered),
  membership and administrator standing come strictly from the provider's
  workspace directory, with nobody listed locally. Because Telegram has no
  company workspace directory or administrator membership for a bot, the
  connector treats every sender as not one of the company's own under
  `members` and `admins_only`: the sender receives the conversation core's
  standard fixed refusal, no agent session starts, and no attachments are
  fetched (`sdlc/policy/security-awareness`).

### Context and attachments

Telegram's Bot API does not allow bots to read past chat history. Each
addressed private message therefore delivers without a remote history read;
an empty earlier-message range is valid under
`project/instrukt/spec/feature/company/conversations`.

Voice messages, audio files, documents, and photos carried by an addressed
private message are handed to the conversation core as provider-neutral
attachments with credential-free file locators
(`project/instrukt/spec/feature/company/message-attachments`). The connector
fetches file bytes from Telegram only when requested after admission, strictly
from Telegram's own file host over HTTPS and within the caller's byte cap and
Telegram's Bot API download ceiling, never exposing the bot token in stored
locators or logs. A refused sender's attachments are never fetched.

For `public_visitors`, the shared [visitor assistance flow](visitor-assistance.md)
requests audio for transcription only after email verification and daily-cap
admission. Other files appear as notices without downloading their contents.

### Posting, formatting, and working indicator

Explicit replies and public visitor responses post back strictly into the
private chat they answer (`project/instrukt/spec/feature/company/conversations`,
`project/instrukt/spec/feature/company/visitor-assistance`). Agent Markdown is
rendered cleanly for Telegram with safe escaping and automatic plain-text
fallback if Telegram rejects markup so formatting issues never drop an answer.
Replies longer than Telegram's 4,096-character message limit split cleanly and
post in order.

When Telegram explicitly rejects a post because the recipient blocked the bot
or deactivated their account, the connector reports a closed-channel delivery
failure rather than a transient error so late human replies in
`project/instrukt/spec/feature/company/visitor-assistance` can fall back
cleanly to the visitor's verified email address when zero pieces were
delivered. Transient outages, rate limits, and ambiguous failures never report
a closed channel.

The visitor flow requests Telegram's native typing indicator when a verified
turn starts. While an unfinished turn requests periodic refresh, the connector
sends the indicator on a best-effort basis without posting extra messages.
A typing failure never delays or fails the conversation. Unavailability
notices and standard error replies follow
`project/instrukt/spec/feature/company/conversations`.

### Unsupported workspace-channel operations

Because Telegram is a customer conversation channel rather than a company
workspace or owner notification channel, workspace member listing, reachable
channel listing, proactive direct outreach, private workspace sign-in DMs, and
native scheduled chat messages are unsupported and refuse cleanly without
issuing Telegram API calls. Telegram is also excluded from internal owner
hand-over notification channels
(`project/instrukt/spec/feature/company/visitor-assistance`).

### Telegram call cost

Every Telegram Bot API request is counted under its caller through the outside
gate (`sdlc/policy/outside-call-cost`).

- **Startup:** One bot-identity check per declared connector.
- **Idle polling:** One long-poll request per poll window per declared
  connector while waiting for updates; zero background directory or history
  scans.
- **Per addressed turn:** Zero admission lookup calls, zero history-read
  calls, optional file-metadata plus download calls only when attachments are
  fetched for an admitted message, best-effort periodic typing indicator calls
  when active, and one send call per posted reply part.

## Known caveats

- Telegram's Bot API retains unacknowledged updates on Telegram's servers for
  at most 24 hours and exposes no chat-history read API; messages sent while
  the connector is offline longer than Telegram's retention window cannot be
  read back after reconnect.
- Telegram's standard Bot API caps bot file downloads at 20 MB; larger files
  are marked not delivered under
  `project/instrukt/spec/feature/company/message-attachments`.
- Telegram's typing indicator does not display custom progress text.
- Formatting spanning a 4,096-character split boundary can lose markup across
  the split; plain-text fallback guarantees delivery if markup is rejected.
- Group, supergroup, and channel chats are ignored in this scope; only 1:1
  private chats with the bot address the agent.

## Use cases

### UC-TG1: Connect a company's Telegram bot without exposing the computer

```gherkin
Given an operator has declared a company's Telegram connector with its bot token secret
When the runner is running
Then the connector connects to Telegram outward and reports connected in operator status without exposing a public inbound address on the computer
But when Telegram refuses the declared bot token or reports a conflicting consumer
Then that connector's failure is visible to the operator and the company's other work continues
```

### UC-TG3: Fail closed under workspace-only admission policies

```gherkin
Given a company's Telegram connector operates under members-only or administrators-only admission
When a Telegram user sends a private message with an attachment to the bot
Then the connector refuses the sender as not one of the company's own
And no attachment on that message is fetched from Telegram
```

### UC-TG5: Host multiple named Telegram bots in one company home with isolated identities and rate limits

```gherkin
Given an operator declares two named Telegram connectors with distinct bot tokens in one company home
When both connectors receive private messages and one encounters a Telegram rate limit
Then each connector keeps its own bot identity and rate-limit waits and posts through its own Telegram bot without colliding with the other
```

### UC-TG6: Converse privately with a company's public help desk on Telegram

```gherkin
Given a company declares a Telegram connector configured for public visitor assistance
When a person sends a private message to the company's Telegram bot, including an initial start message
Then the message addresses the company's public visitor assistance without requiring a bot mention and preserves the sender's stable numeric Telegram identity across returning messages
And formatted replies post back strictly into that private chat, splitting cleanly in order within Telegram's per-message length limit
When they edit an earlier message, another bot sends a message, or someone writes in a group chat
Then none of those starts a turn
```

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/company/visitor-assistance](visitor-assistance.md)
- [project/instrukt/spec/feature/company/message-attachments](message-attachments.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/spec/feature/company/teams-conversations](teams-conversations.md)
- [project/instrukt/design/architecture/outside-gate](../../../design/architecture/outside-gate.md)
- https://core.telegram.org/bots/api — Telegram Bot API (`getMe`, `getUpdates`, `sendMessage`, `sendChatAction`, `getFile`).
