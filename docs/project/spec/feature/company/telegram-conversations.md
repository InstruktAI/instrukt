---
description: Telegram conversations — people converse privately with a company's agent through a Telegram bot over an outbound connection with no public address, preserving stable Telegram user identities, voice and file attachments, formatted replies, and fail-closed admission.
delivered_by:
  - telegram-connector
---

# Telegram Conversations — Spec

## What it is

The Telegram connector joins a company's Telegram bot to that company's agent
as one of the company's customer channels. instrukt polls Telegram outward,
so the computer or company guest needs no public inbound address and no
webhook. A person opens a private chat with the bot and every message they
write addresses the agent without needing a mention. The connector acts as a
thin protocol adapter translating Telegram traffic to and from the company
conversation event lane (`project/instrukt/spec/feature/company/conversations`)
and implements the company connector contract
(`project/instrukt/spec/domain/company`).

Telegram is a customer conversation channel, not a company-internal workspace
or owner notification channel. Admitting public strangers through an email wall
belongs to the downstream help-desk flow; under current company admission
policies, the connector fails closed and admits only explicitly designated
Telegram users while preserving every sender's stable Telegram identity so
returning conversations and future customer-identity binding work without
changing the Telegram adapter.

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
- **Designated users for current admission:** Optional sets of numeric
  Telegram user identifiers distinguishing designated members and designated
  administrators for current `members` and `admins_only` admission policies.
  Omitting both sets is valid and admits no sender until either users are
  designated or a downstream admission policy handles strangers.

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

Under current company admission policies (`members` and `admins_only`),
because Telegram has no company workspace directory:

- A sender whose numeric Telegram user identifier is listed among the
  connector's designated administrators is admitted as a full member with
  administrator standing (`is_admin = true`).
- A sender whose numeric Telegram user identifier is listed among the
  connector's designated members is admitted as a full member without
  administrator standing (`is_admin = false`).
- Any unlisted sender — including when no users are designated — is refused as
  not one of the company's own, receiving the conversation core's standard
  fixed refusal with no agent session started
  (`project/instrukt/spec/feature/company/conversations`).

### Context and attachments

Telegram's Bot API does not allow bots to read past chat history. Each
addressed private message therefore delivers without a remote history read;
an empty earlier-message range is valid under
`project/instrukt/spec/feature/company/conversations`. When a person replies
directly to a specific message inside their private chat, the connector may
supply that quoted message as accompanying context when present on the
inbound update.

Voice messages, audio files, documents, and photos carried by an addressed
private message are handed to the conversation core as provider-neutral
attachments with credential-free file locators
(`project/instrukt/spec/feature/company/message-attachments`). The connector
fetches file bytes from Telegram only after the sender is admitted, strictly
from Telegram's own file host over HTTPS and within the caller's byte cap and
Telegram's Bot API download ceiling, never exposing the bot token in stored
locators or logs. A refused sender's attachments are never fetched.

### Posting, formatting, and working indicator

Explicit replies post back strictly into the private chat they answer
(`project/instrukt/spec/feature/company/conversations`). Agent Markdown is
rendered cleanly for Telegram with safe escaping and automatic plain-text
fallback if Telegram rejects markup so formatting issues never drop an answer.
Replies longer than Telegram's 4,096-character message limit split cleanly and
post in order.

While an admitted message is unfinished, the connector periodically sends
Telegram's native typing indicator on a best-effort basis without posting
extra status messages into the chat. A typing failure never delays or fails
the conversation. Unavailability notices and standard error replies follow
`project/instrukt/spec/feature/company/conversations`.

### Unsupported workspace-channel operations

Because Telegram is a customer conversation channel rather than a company
workspace or owner notification channel, workspace member listing, reachable
channel listing, proactive direct outreach, private workspace sign-in DMs, and
native scheduled chat messages are unsupported and refuse cleanly without
issuing Telegram API calls.

### Telegram call cost

Every Telegram Bot API request is counted under its caller through the outside
gate (`sdlc/policy/outside-call-cost`).

- **Startup:** One bot-identity check per declared connector (plus webhook
  status check if needed).
- **Idle polling:** One long-poll request per poll window per declared
  connector while waiting for updates; zero background directory or history
  scans.
- **Per addressed turn:** Zero admission lookup calls (admission checks local
  declared user identifiers), zero history-read calls, optional file-metadata
  plus download calls only for attachments on admitted messages, best-effort
  periodic typing indicator calls while working, and one send call per posted
  reply part.

## Known caveats

- Telegram's Bot API retains unacknowledged updates on Telegram's servers for
  at most 24 hours and exposes no chat-history read API; messages sent while
  the connector is offline longer than Telegram's retention window cannot be
  read back after reconnect.
- Telegram's standard Bot API caps bot file downloads at 20 MB; larger files
  are marked not delivered under
  `project/instrukt/spec/feature/company/message-attachments`.
- Telegram's typing indicator does not display custom text lines; curated
  progress text set via `instrukt company status` keeps the typing indicator
  active without posting separate status messages into the chat.
- Formatting spanning a 4,096-character split boundary can lose markup across
  the split; plain-text fallback guarantees delivery if markup is rejected.
- Group, supergroup, and channel chats are ignored in this scope; only 1:1
  private chats with the bot address the agent.

## Use cases

### UC-TG1: Connect a company's Telegram bot without exposing the computer

```gherkin
Given an operator has declared a company's Telegram connector with its bot token secret
When the runner is running
Then private messages addressed to that bot reach the company's agent without exposing a public inbound address on the computer
But when Telegram refuses the declared bot token or reports a conflicting consumer
Then that connector's failure is visible to the operator and the company's other work continues
```

### UC-TG2: Converse privately with the company's agent on Telegram

```gherkin
Given a person is admitted on the company's Telegram connector
When they send a private message to the company's Telegram bot, including an initial start message
Then the message addresses the agent without requiring a bot mention and preserves the sender's stable Telegram identity
And the agent's answer appears only in that private chat with formatting rendered cleanly and long answers split in order within Telegram's message limit
When they edit an earlier message, another bot sends a message, or someone writes in a group chat
Then none of those starts a turn
```

### UC-TG3: Apply fail-closed admission for Telegram senders under current company policies

```gherkin
Given a company's Telegram connector uses members-only or administrators-only admission with explicitly designated Telegram users or none
When an unlisted Telegram user sends a private message to the bot
Then the connector treats the sender as not one of the company's own and no agent session starts
When a designated administrator sends a private message under administrators-only admission
Then the connector identifies that speaker as a company administrator and admits the message
```

### UC-TG4: Share a voice message or file with the agent on Telegram

```gherkin
Given a person is admitted on the company's Telegram connector
When they send a voice message or attach a file in their private chat with the bot
Then the connector makes the attachment available to the conversation core and fetches its content only after admission without exposing the bot token
But when an unlisted sender attaches a file
Then the connector never fetches that file
```

### UC-TG5: Host multiple named Telegram bots in one company home with isolated identities and rate limits

```gherkin
Given a company home declares two named Telegram connectors with distinct bot tokens
When both connectors receive private messages and one encounters a Telegram rate limit
Then each connector keeps its own bot identity and rate-limit waits and replies through its own Telegram bot without colliding with the other
```

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/company/message-attachments](message-attachments.md)
- [project/instrukt/spec/feature/company/slack-connector](slack-connector.md)
- [project/instrukt/spec/feature/company/teams-conversations](teams-conversations.md)
- [project/instrukt/design/architecture/outside-gate](../../../design/architecture/outside-gate.md)
- https://core.telegram.org/bots/api — Telegram Bot API (`getMe`, `getUpdates`, `sendMessage`, `sendChatAction`, `getFile`).
