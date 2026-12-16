---
description: A company member asks the agent privately in Microsoft Teams or mentions it in a shared conversation and gets the answer where they asked.
delivered_by: [teams-connector]
binding_reservations: {UC-TM1: teams-connector, UC-TM2: teams-connector}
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
the Entra registration, Azure Bot and Teams channel, public messaging address,
Teams app package and installation steps. It names each credential and its
company secret. Setup and diagnostics never display credential values.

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
words and supplies current provider evidence of membership and administrator
standing. A display name or a role claimed in a message establishes neither.
It supplies available earlier messages from the same discussion, which can
be empty, without requiring permission to read unrelated discussions.
Admission, context selection and explicit replies follow
`project/instrukt/spec/feature/company/conversations`. Files carried by the
message follow `project/instrukt/spec/feature/company/message-attachments`.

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
And a message in that thread names the bot in plain text
When the member mentions the bot in a follow-up question
Then only the follow-up addresses the agent
And the agent’s answer appears as a reply in that thread
```
