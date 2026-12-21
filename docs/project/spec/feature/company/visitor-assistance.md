---
description: Channel-neutral public visitor assistance — deterministic zero-AI email verification wall, stranger admission into jailed company procedures, optional customer lookup, cross-channel daily message cap, and human hand-over.
---

# Visitor Assistance — Spec

## What it is

A company can open any of its customer-facing connectors (such as WhatsApp,
Telegram, or an embeddable website chat widget) to external visitors through a
single channel-neutral public assistance flow. Every channel is an equal option
into the same flow, with no primary channel and no visitor account portal.

Before a visitor verifies an email address, deterministic platform code handles
every message through an **email wall** without spending any AI turns or tokens:
it introduces the company's office assistant, offers to connect the visitor with
a human first, notifies the company owner when requested (suppressed during a
quiet cooldown window), and issues a single-use expiring verification link via
the company's transactional email path
(`project/instrukt/spec/feature/company/mail-delivery`) whenever a valid email
address is provided. Clicking the verification link confirms verification on a
simple landing page without switching devices, links that channel conversation
to the canonical verified email address, runs an optional customer
lookup when configured, and starts automated assistance directly on the channel
where the visitor began.

Once verified, visitor messages run strictly through a jailed procedure
(`project/instrukt/spec/feature/runner/procedure-isolation`) — defaulting to
the shipped public help-desk procedure restricted to public company knowledge
(`project/instrukt/spec/feature/docs/progressive-retrieval`) or another
company-configured jailed procedure — never through an unjailed
`company-agent` session. A per-person daily AI
message cap bounds automated spend across all of a company's public channels,
and human hand-over notifies the company owner through the company's own
internal messaging platform (or transactional email when no messaging platform
is configured) while pausing automated turns until resumed.

## Canonical fields

### Public visitor admission and fail-closed boundary

- **Channel-neutral admission mode:** Company connectors extend the admission
  vocabulary of `project/instrukt/spec/feature/company/conversations` beyond
  `members` and `admins_only` with a public visitor admission mode usable on
  any customer-facing connector without connector-specific wall logic.
- **Strict jailed-only execution boundary:** A connector configured for public
  visitor admission never routes unverified or verified external visitors to an
  unjailed `company-agent` runtime session (`sdlc/policy/security-awareness`).
  Before email verification, only deterministic email-wall code responds. After
  verification, only a delivered jailed procedure executed through
  `project/instrukt/spec/feature/runner/procedure-isolation` answers.
- **Fail-closed prerequisite enforcement:** Enabling public visitor admission
  on a connector requires valid company jailed-runtime configuration
  (`project/instrukt/spec/feature/runner/procedure-isolation`), valid company
  outbound email configuration
  (`project/instrukt/spec/feature/company/mail-delivery`), and a valid
  delivered jailed procedure (defaulting to the shipped company help-desk
  procedure or a configured company override). If any prerequisite is missing,
  withheld, or unreadable at configuration validation or runtime, public
  visitor traffic fails closed: no unjailed session starts, an operator finding
  names the missing prerequisite without disclosing secrets, and a visitor
  receives only a calm non-disclosing unavailability notice.

### Deterministic email wall (zero AI before verification)

Per `(company, connector, conversation)`, deterministic guest-side state tracks
whether the conversation is unverified, awaiting email verification, awaiting
human follow-up, or verified:

1. **Initial contact from an unknown conversation:** The first message from a
   conversation not linked to a verified email receives a standardized greeting
   introducing the company's office assistant, inviting the visitor to share
   their email address for fast assistance, or asking whether they prefer to
   talk to a human first. Zero AI turns run.
2. **Human request or continued messages without an email address:** Any
   subsequent message from an unverified conversation that contains no
   syntactically valid email address notifies the company owner through the
   configured hand-over route and replies with a standardized notice stating
   that the owner has been notified and will answer soon. Re-sending that
   notice and re-notifying the owner are suppressed until the conversation's
   quiet cooldown window has elapsed.
3. **Email address submission at any point:** Whenever an unverified
   conversation receives a syntactically valid email address — including on the
   first message or after an earlier owner-notified reply — deterministic code
   validates the address syntax, mints a cryptographically random, single-use,
   expiring verification token (persisting only a cryptographic hash of the
   token), sends the verification link to that address via
   `project/instrukt/spec/feature/company/mail-delivery`, and replies in the
   chat asking the visitor to check their email and click the link to get
   started. Submitting a new email address before verification invalidates any
   unused prior token for that conversation and issues a fresh link. Outbound
   verification-email sends are throttled per conversation and per target email
   address to prevent SMTP quota exhaustion and inbox flooding
   (`sdlc/policy/security-awareness`). Still zero AI turns run.
4. **Verification link landing and consumption:** Verification links target a
   public verification-landing endpoint on the company guest's outbound public
   ingress (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`),
   and the email-wall verifier contract is also consumable directly by channel
   connectors hosting their own landing surface (such as an embedded website
   chat connector resuming an active stream in place). Clicking a valid,
   unexpired, unused link atomically consumes the token, links that exact
   `(company, connector, conversation, sender)` to the canonical lowercased
   verified email address, renders a simple confirmation page inviting the
   visitor back to their chat without redirecting to another device, notifies
   any live channel stream listener for that conversation, and triggers the
   opening jailed assistant response directly on the originating channel.
   Invalid, expired, or already-used links fail closed with a clear
   non-disclosing page, link nothing, and start no AI turn.
5. **Per-channel verification independence:** Verifying an email address on one
   channel links only that channel conversation. Using the same email address
   from another channel (or a separate unlinked conversation) requires its own
   verification click before that conversation is linked.
6. **Verified conversation continuity:** Every subsequent message from a
   verified conversation bypasses the email wall and routes straight into the
   jailed help-desk flow, subject to human hand-over state and the daily
   per-person message cap. No visitor account section or login portal exists.

### Optional customer lookup and verified identity binding

- **Optional company-configured customer lookup:** A company may optionally
  declare a customer lookup target on a declared company MCP server (such as
  ERPNext using the company's service `login` under
  `project/instrukt/spec/feature/runner/mcp-access`, never a member's
  interactive sign-in). When configured, deterministic guest code looks up the
  newly verified canonical email address before starting the visitor's jailed
  conversation.
- **Verified identity carries scope:** This flow establishes and binds the
  verified email identity (alongside any matched customer identifier and
  display/organization summary) into trusted jailed turn admission
  (`project/instrukt/spec/feature/runner/procedure-isolation`). Tool access and
  authorization gating inside any downstream MCP service belong to that MCP
  service (and `procedure-isolation` / company procedure configuration), never
  to this flow.
- **Graceful absence and outage resilience:** When a company configures no
  customer lookup, when no customer record matches the verified email, or when
  the lookup service is temporarily unavailable, the visitor proceeds cleanly
  as a verified visitor. Internal lookup errors are never disclosed to the
  visitor and surface only in operator status.

### Shipped jailed help-desk procedure and company overrides

- **Shipped public help-desk procedure:** Instrukt ships a delivered jailed
  public help-desk procedure available to every company home declaring public
  documentation listing and retrieval (`docs: index` and `docs: get`) alongside
  the explicit deterministic human hand-over action as its sole default allowed
  proxy tools under `project/instrukt/spec/feature/runner/procedure-isolation`
  — exposing no non-public documentation (`project/instrukt/spec/feature/docs/progressive-retrieval`)
  and no other tools by default — answering only from `public` knowledge and
  any guest-supplied verified customer context.
- **Company-configured jailed procedure selection:** A company may point a
  public connector at another company-authored jailed procedure (or local
  override) in place of the shipped default; tool allowlisting remains owned by
  `project/instrukt/spec/feature/runner/procedure-isolation`, and authorization
  gating inside connected MCP services remains owned by each MCP service.
- **Live activity and durable trail:** Jailed turns reuse the durable
  conversation/step history and live activity stream owned by
  `project/instrukt/spec/feature/runner/procedure-isolation` so connected
  channels (such as the website chat widget) display real tool calls without
  model thoughts and downstream post-conversation observers (such as lead
  pickup) can inspect completed conversations outside the jail.

<!-- planned:whatsapp-connector -->
- **Post-verification attachment handling, working indicator, and closed-window
  settlement:** Across every connector configured with `admit: public_visitors`,
  strictly after email verification and atomic daily-cap admission (never on
  unverified email-wall messages, refusals, or over-cap notices):
  - *Audio transcription and non-audio notices:* Audio attachments (`audio/*`)
    are fetched through the connector under the shared attachment size cap and
    submitted to the host's admitted `llm.transcription` endpoint
    (`project/instrukt/spec/feature/company/message-attachments`), splicing the
    transcribed speech into the jailed turn input and dropping raw audio bytes
    immediately (degrading non-transcribable audio to a named notice). Because
    the jailed runtime accepts text-only turn inputs, non-audio attachments
    (such as images, documents, or videos) are never downloaded from the
    provider; instead, a named non-delivered notice is composed alongside any
    caption text so captions are preserved and media-only messages never become
    empty turns.
  - *Best-effort working indicator:* On admitted live verified visitor turns
    (omitted on synthetic verification-completed triggers, unverified wall
    exchanges, and cap/refusal notices), the flow invokes the connector's
    working indicator (`Connector::status(..., Some("working"), ...)`) on a
    best-effort basis without delaying or failing the turn.
  - *Closed-window and closed-channel automated replies:* When an automated
    visitor reply receives `AnswerDisposition::ReplyWindowExpired` or
    `AnswerDisposition::ChannelClosed` from the connector, the handler records
    a structured warning and settles the delivery without JetStream retry loops
    (while late human replies via `instrukt helpdesk reply` continue to fall
    back to the visitor's verified email address under the late-reply fallback
    contract below).
<!-- /planned:whatsapp-connector -->

### Daily per-person AI message cap

- **Cross-channel verified-person accounting:** Automated AI turns are counted
  per canonical verified email address per UTC calendar day across all public
  visitor connectors of the same company, preventing a person from multiplying
  their daily allowance by switching channels.
- **Configurable cap with shipped default:** Each company configures its daily
  per-person cap in company settings, falling back to the shipped default when
  unset.
- **Zero-token enforcement:** The cap is checked deterministically before
  invoking the jailed runtime. Once a verified person reaches the daily cap,
  additional messages burn zero AI tokens and receive a calm fixed reply
  stating that today's automated limit has been reached and offering human
  assistance or continuation on the next day.
- **UTC day reset:** Counts reset automatically at the start of the next UTC
  day with no background timer required.

### Human hand-over and owner replies

- **Owner notification routing:** Human hand-over alerts reach the company
  owner/contact on the company's own configured internal messaging platform
  (Slack or Microsoft Teams via the company connector direct-outreach contract
  of `project/instrukt/spec/feature/company/conversations`), or via
  transactional email (`project/instrukt/spec/feature/company/mail-delivery`)
  when the company has no internal messaging platform configured. Customer
  channels such as WhatsApp and Telegram are never used for owner
  notifications. Notifications identify the originating channel, conversation
  reference, visitor display/verified identity (plus resolved customer details
  when known), and latest message summary without exposing secrets or raw
  verification tokens.
- **Pre-verification and post-verification triggers:** Hand-over is triggered
  deterministically either when an unverified visitor asks for a human or
  continues without supplying an email (subject to the quiet cooldown window),
  or when a verified conversation escalates to a human through an explicit
  deterministic hand-over action declared for the help-desk flow (never via
  free-text heuristic scanning under `sdlc/policy/no-semantic-validators`).
- **Paused AI during active hand-over:** While a verified conversation is
  handed over to a human, subsequent visitor messages notify the owner (within
  the quiet cooldown window) and do not start jailed AI turns, preventing the
  assistant from interrupting the human. An administrator/operator can reply to
  the visitor's conversation through instrukt and explicitly resume automated
  AI handling. For an unverified conversation waiting on a human, submitting
  and verifying an email address transitions the conversation into automated
  jailed assistance.
- **Late-reply email fallback:** When a human reply is sent to a visitor
  conversation whose originating channel refuses delivery because its reply
  window closed or the visitor is no longer connected (such as past WhatsApp's
  24-hour customer-service window or a closed website chat tab), and the
  conversation is linked to a verified email address, the reply delivers to that
  verified email address via
  `project/instrukt/spec/feature/company/mail-delivery`. When no verified email
  address exists for that conversation, the refusal surfaces clearly to the
  replying operator/administrator without emailing an unverified address.

### Durable state and privacy hygiene

- All restart-surviving visitor-assistance state (verified channel-to-email
  links, optional resolved customer summaries, hashed single-use expiring
  verification tokens, per-conversation wall/hand-over state and cooldown
  timestamps, verification-send throttle timestamps, and per-verified-email UTC
  daily turn counts) lives in `state/helpdesk.db` — the dedicated registered
  SQLite store for stranger-facing help-desk state
  (`project/instrukt/design/architecture/homes`,
  `project/instrukt/spec/feature/runner/procedure-isolation`) — keeping
  stranger data out of `state/instrukt.db` and participating in
  `state/helpdesk.db`'s automatic retention pruning, vacuum, and GDPR
  right-to-erasure and export by email. No ad-hoc per-feature SQLite database,
  local retry outbox, or disk-file IPC is introduced.
- Raw verification tokens, SMTP credentials, MCP service credentials, and
  visitor email addresses are excluded from access logs, error responses, and
  operator diagnostics (`sdlc/policy/security-awareness`).

## Use cases

### UC-VA1: Guide an unverified visitor through the email wall without spending AI turns

```gherkin
Given a company has configured a customer-facing connector for public visitor assistance
When an unverified visitor sends a first message on that channel
Then the visitor receives the standardized office-assistant greeting inviting them to share their email address or ask for a human first
And zero automated AI turns are started
When the visitor asks for a human or sends another message without a valid email address
Then the company owner is notified through the company's configured hand-over route
And the visitor receives the standardized notice that the owner has been notified and will answer soon
And another non-email message sent before the quiet cooldown window elapses triggers neither a duplicate notice nor a duplicate owner alert
And still zero automated AI turns are started
```

### UC-VA2: Verify a visitor's email address and start automated assistance on their original channel

```gherkin
Given an unverified visitor has contacted a company's public visitor connector, including after receiving an owner-notified notice
When the visitor submits a valid email address in the chat
Then a single-use expiring verification link is emailed to that address and the visitor receives the standardized notice asking them to check their email and click the link
And zero automated AI turns run before the link is opened
When the visitor opens the valid verification link
Then the landing page confirms verification and invites the visitor back to their chat without redirecting across devices
And that channel conversation is durably linked to the verified email address with any configured customer record resolved
And automated jailed assistance begins directly on the channel where the visitor started
But when a link is invalid, expired, or already used
Then verification is refused with a non-disclosing notice, no channel is linked, and no AI turn starts
And submitting that same email address on a different channel requires its own verification click before that second channel is linked
```

### UC-VA3: Answer a verified visitor's follow-up messages under their verified identity

```gherkin
Given a visitor's conversation on a public visitor connector is already linked to a verified email address and not handed over to a human
When the visitor sends a follow-up question in that conversation
Then the message bypasses the email wall without requiring re-verification or an account login
And the message is answered through the company's configured jailed help-desk procedure under the visitor's verified identity and any resolved customer context
And the answer posts back to that same channel conversation
```

### UC-VA4: Enforce a daily per-person AI message cap across channels

```gherkin
Given a company has public visitor assistance enabled across one or more channels with a daily per-person AI message cap
And a verified person has reached the company's daily cap for the current UTC day across their linked conversations
When that person sends another message on any of their verified channels for that company on the same UTC day
Then zero automated AI turns are started
And the visitor receives a calm fixed notice that today's automated assistance limit has been reached with the option to reach a human
When the next UTC day begins and that person sends a new message
Then automated jailed assistance resumes normally
```

### UC-VA5: Hand over a visitor conversation to a human owner and deliver the owner's reply

```gherkin
Given a company has public visitor assistance enabled and has configured an internal messaging platform or transactional email fallback for owner hand-over
When a verified visitor conversation is handed over to a human
Then the company owner is notified through the company's internal messaging platform, or by transactional email when no internal messaging platform is configured, and never via customer channels such as WhatsApp or Telegram
And subsequent visitor messages during the hand-over notify the owner within the quiet cooldown window without starting jailed AI turns
When an administrator or operator sends a reply back to that visitor conversation
Then the reply delivers directly to the visitor's originating channel
Or falls back to the visitor's verified email address when the channel is closed or past its reply window
And once automated handling is resumed, subsequent verified visitor messages return to the jailed assistant
```

### UC-VA6: Fail closed when public visitor assistance prerequisites are missing or invalid

```gherkin
Given a company declares public visitor admission on a connector while jailed-runtime settings, outbound email settings, or the target jailed procedure are missing or invalid
When an external visitor sends a message to that connector
Then no unjailed company-agent session starts and no AI turn executes
And the visitor receives only a calm non-disclosing unavailability notice
And operator status reports the missing or invalid prerequisite without disclosing secrets
```

## Known caveats

- Concrete channel protocol adapters (such as Telegram, WhatsApp, and the
  embeddable website chat widget) own their provider wire protocols and live
  stream transport; this capability stays strictly channel-neutral across every
  registered company connector.
- Post-conversation lead analysis and commercial follow-up alerts belong to a
  separate post-conversation observer outside the jail rather than this flow.
- Verification links cannot verify mailbox ownership if a visitor's own email
  account is compromised; single-use short expiry and per-channel binding limit
  exposure to the verified conversation.

## See Also

- project/instrukt/spec/domain/company
- project/instrukt/spec/feature/company/conversations
- project/instrukt/spec/feature/company/mail-delivery
- project/instrukt/spec/feature/runner/procedure-isolation
- project/instrukt/spec/feature/runner/outbound-tunnel-ingress
- project/instrukt/spec/feature/runner/mcp-access
- project/instrukt/spec/feature/docs/progressive-retrieval
- project/instrukt/spec/feature/work/state-database
- project/instrukt/design/architecture/homes
