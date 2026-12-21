---
description: WhatsApp conversations — customers converse with a company's public help desk through a company's WhatsApp Business number over Meta Cloud API webhooks routed behind outbound tunnel ingress, preserving stable WhatsApp sender identities, voice and file attachments, formatted replies, explicit 24-hour window expiry reporting for email fallback, and fail-closed internal admission.
delivered_by:
  - whatsapp-connector
---

# WhatsApp Conversations — Spec

## What it is

The WhatsApp connector joins a company's WhatsApp Business phone number (via
Meta's WhatsApp Cloud API) to that company's agent as one of the company's
equal customer channels. Meta delivers inbound customer messages over HTTPS
webhooks routed through the company guest's outbound-only Cloudflare Tunnel
(`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`) into the
guest's loopback push-conversation intake (`project/instrukt/spec/domain/runner`),
so neither the host box nor the company guest opens any inbound network port.
The connector acts as a thin protocol adapter translating WhatsApp traffic to
and from the company conversation lane
(`project/instrukt/spec/feature/company/conversations`) and implements the
company connector contract (`project/instrukt/spec/domain/company`).

WhatsApp is a customer conversation channel, not a company-internal workspace
or owner notification channel. Under `admit: public_visitors`, WhatsApp plugs
directly into the channel-neutral public visitor assistance flow
(`project/instrukt/spec/feature/company/visitor-assistance`: deterministic
zero-AI email verification wall, jailed help-desk procedure, daily per-person
cap, human hand-over, and late-reply email fallback). Under internal workspace
admission policies (`members` and `admins_only`), because WhatsApp has no
company workspace directory and nobody is listed locally, the connector fails
closed without starting an unjailed session or fetching media.

## Canonical fields

### Declaration and setup

A WhatsApp connector is declared under `connectors.<name>` in a company home
(`project/instrukt/spec/feature/configuration/layered-configuration`), paired
with its inbound push conversation route under `ingress.conversations.<route>`
carrying the connector's public registration identity (`phone_number_id`).
`instrukt config schema --company <name> connectors.whatsapp` prints the
published declaration, required Meta App Dashboard webhook and Cloud API setup,
and secret custody guidance
(`project/instrukt/spec/feature/configuration/configuration-editing`). Multiple
named WhatsApp connectors may be declared in one company home with
`kind: whatsapp` (omitted when `<name>` is `whatsapp`), each bound to its own
business phone number, credentials, route, and rate-limit state.

- **Public registration identifier:** `phone_number_id` (required), identifying
  the Meta WhatsApp Business phone number served by this connector. Optional
  `api_version` defaults to the connector's pinned Graph API version.
- **Protected secret references:** `access_token` (Meta Cloud API permanent or
  system-user access token for posting replies, marking messages read, and
  fetching admitted media), `app_secret` (Meta App Secret used to verify
  `X-Hub-Signature-256` on inbound webhook deliveries, with optional
  `previous_app_secret` for zero-downtime secret rotation), and `verify_token`
  (webhook subscription verification token matched during Meta's webhook
  verification handshake). Every secret field must be a `${NAME}` reference
  into the declaring company home's protected secrets file; literal secrets are
  rejected by configuration validation and secret values are never printed in
  setup output, logs, operator status, error diagnostics, attachment locators,
  or event payloads (`sdlc/policy/security-awareness`).

### Provider webhook verification and translation

The runner's push-conversation intake boundary (`project/instrukt/spec/domain/runner`,
reached behind `project/instrukt/spec/feature/runner/outbound-tunnel-ingress`)
dispatches inbound requests for declared `whatsapp` conversation routes to the
company context's WhatsApp verification and translation logic:

- **Subscription verification handshake:** When Meta verifies callback
  ownership with `hub.mode=subscribe`, `hub.verify_token`, and `hub.challenge`,
  the WhatsApp verifier confirms `hub.mode` equals `subscribe` and compares
  `hub.verify_token` in constant time against the route's resolved
  `verify_token` secret. Only on exact match does it return the raw
  `hub.challenge` string; missing, extra, or invalid parameters fail closed
  without echoing the challenge or disclosing expected values
  (`sdlc/policy/security-awareness`).
- **Signed webhook delivery verification:** Every Meta webhook payload delivery
  must carry `X-Hub-Signature-256` (`sha256=<lowercase-hex>`). The WhatsApp
  verifier checks the HMAC-SHA256 digest over the exact raw request body bytes
  in constant time against the route's resolved `app_secret` (or optional
  `previous_app_secret`) before parsing or translating any message. Missing,
  duplicated, malformed, or invalid signatures fail closed without publishing
  or starting turns.
- **Phone-number scoping and batch translation:** Only
  `whatsapp_business_account` changes whose `metadata.phone_number_id` matches
  the route's declared `phone_number_id` are accepted; payloads for another
  phone number fail closed without cross-connector leakage. Status callbacks
  (`statuses` such as sent, delivered, read, and failed), system updates, and
  unsupported non-message notifications translate to an ignored outcome without
  starting turns. A single verified delivery may carry zero, one, or multiple
  inbound customer messages (`messages[]`), each translated into its own
  addressed conversation submission for durable retention before the intake
  boundary acknowledges acceptance to Meta
  (`project/instrukt/spec/feature/company/conversations`).

| Where | A message is addressed when | The conversation is |
| --- | --- | --- |
| A 1:1 customer chat with the declared WhatsApp Business phone number | always for supported customer message types (`text`, `audio`/voice, `image`, `document`, `video`, `sticker`) | that customer's 1:1 chat keyed by their WhatsApp identifier (`wa_id`) |
| Status updates, reactions, system notices, or payloads for another phone number | never | ignored or rejected with no reply and no turn |

### Sender identity and admission

For every addressed inbound message, the connector preserves the sender's
stable WhatsApp identifier (`wa_id` / normalized phone digits from Meta's
`from` and `contacts[].wa_id`), profile display name (`contacts[].profile.name`
when supplied, falling back to `wa_id`), stable 1:1 conversation identifier
(`wa_id`), and Meta message identifier (`wamid.*`). Because WhatsApp supplies
no email address, canonical email is absent on WhatsApp sender records.

- **Public visitor admission (`admit: public_visitors`):** Routes inbound
  WhatsApp messages directly into
  `project/instrukt/spec/feature/company/visitor-assistance` (zero-AI email
  wall, jailed help-desk procedure, daily cap, human hand-over, and late-reply
  email fallback) with zero connector-specific wall logic, using the stable
  WhatsApp sender and conversation identifiers across returning visits.
- **Internal workspace admission (`admit: members` and `admit: admins_only`):**
  The company conversation contract decides workspace admission strictly from
  what the provider says about company workspace membership and administrator
  standing, with nobody listed locally
  (`project/instrukt/spec/feature/company/conversations`, Who is answered).
  Because WhatsApp Business has no company workspace directory or administrator
  membership, the connector treats every sender as not one of the company's own
  under `members` and `admins_only`: the sender receives the conversation
  core's standard fixed refusal, no unjailed agent session starts, and no media
  is fetched from Meta (`sdlc/policy/security-awareness`).

### Context and attachments

Meta's WhatsApp Cloud API provides no chat-history read API for business phone
numbers. Each addressed message therefore delivers with an empty
earlier-message range, which is valid under
`project/instrukt/spec/feature/company/conversations`.

Voice notes (`audio` with `voice: true`), audio files, images, documents,
videos, and stickers carried by an addressed customer message are handed to the
conversation core as provider-neutral attachments carrying only credential-free
metadata and Meta media identifiers (`media_id`), never embedding the access
token or ephemeral CDN download URLs
(`project/instrukt/spec/feature/company/message-attachments`). Captions on
media messages are preserved as message text. The connector's
`fetch_attachment` implementation performs Meta's two-step Cloud API flow
(resolve the temporary download URL via Graph API, validate that the resolved
URL uses HTTPS on an approved Meta media CDN host before following it with
redirects disabled to prevent SSRF, and stream bytes with the bearer token
strictly within the caller's byte cap and Meta's media size limits). Under
current admission paths, only `audio/*` attachments on verified, daily-cap
admitted `admit: public_visitors` messages are fetched from Meta and sent to
the host's admitted `llm.transcription` provider; non-audio attachments
(images, documents, videos, stickers) are composed as named non-delivered
notices alongside any caption without downloading their binary bytes because
jailed public-visitor turns accept text only
(`project/instrukt/spec/feature/company/visitor-assistance`), and unverified
email-wall visitors or refused internal-admission senders trigger zero media
fetches (`sdlc/policy/security-awareness`).

### Posting, 24-hour customer-service window, formatting, and working indicator

Explicit replies post strictly into the customer's 1:1 WhatsApp conversation
through that connector's declared `phone_number_id`
(`project/instrukt/spec/feature/company/conversations`). Agent Markdown is
adapted cleanly to WhatsApp's text formatting conventions (bold, italic,
strikethrough, and monospace where supported; plain readable text otherwise,
with no raw HTML). Replies exceeding WhatsApp's 4,096-character per-message
limit split cleanly and post in order.

- **24-hour customer-service window and email fallback:** Meta permits
  free-form business replies only within 24 hours of the customer's last
  inbound message. The connector sends free-form messages only (no Meta
  message templates). When Meta rejects an outbound post because the 24-hour
  customer-service window has closed (Graph API error code `131047`), the
  connector reports a distinct non-retryable window-expired delivery failure
  rather than retrying as a transient outage, enabling
  `project/instrukt/spec/feature/company/visitor-assistance` to deliver late
  human replies to the customer's verified email address via
  `project/instrukt/spec/feature/company/mail-delivery`.
- **Read receipt and typing indicator:** On admitted messages while working,
  the connector issues a best-effort Meta Cloud API mark-as-read request with a
  native text typing indicator against the addressed `wamid` (lasting up to
  Meta's ~25-second indicator window or until the reply posts), without posting
  extra status messages into the customer's chat. Indicator failures never
  delay or fail the conversation. Unavailability notices and standard error
  replies follow `project/instrukt/spec/feature/company/conversations`.

### Unsupported workspace-channel operations

Because WhatsApp is a customer conversation channel rather than a company
workspace or owner notification channel, workspace member listing, reachable
channel listing, proactive direct outreach, private workspace sign-in DMs, and
native scheduled chat messages are unsupported and refuse cleanly with zero
Meta API calls.

### Meta Cloud API call cost

Every outbound Meta Graph API request passes through the outside gate
(`project/instrukt/design/architecture/outside-gate`), respecting Meta
rate-limit retry windows per `(company, connector)` and counting every request
as charged under its caller (`sdlc/policy/outside-call-cost`).

- **Idle and schema:** A healthy idle connector makes zero outbound Meta API
  calls per hour. Configuration validation and schema inspection are purely
  local.
- **Startup:** At most one lightweight phone-number metadata verification call
  per declared connector at startup admission.
- **Webhook intake:** Verification handshakes, rejected unsigned requests,
  phone-number mismatches, and ignored status-only webhook payloads make zero
  outbound Meta API calls.
- **Per addressed turn:** Zero admission lookup calls, zero history-read calls,
  optional two-step media metadata plus CDN download calls only for `audio/*`
  attachments on verified, daily-cap admitted `public_visitors` messages, one
  best-effort mark-as-read/typing indicator call on live verified turns while
  working, and one send call per posted reply part.

## Known caveats

- Meta's WhatsApp Cloud API exposes no chat-history read API and retains no
  pull queue for missed deliveries beyond Meta's own webhook retry window; if
  the company guest or tunnel is unreachable longer than Meta retries, missed
  messages cannot be read back after reconnect.
- Free-form replies outside Meta's 24-hour customer-service window are rejected
  by Meta (`131047`) and surfaced as non-retryable window-expired failures so
  public visitor flows fall back to the visitor's verified email address via
  `project/instrukt/spec/feature/company/visitor-assistance`; pre-approved
  WhatsApp message templates are not used.
- Meta's native typing indicator clears automatically after ~25 seconds or when
  a reply posts and does not display custom progress lines; curated progress
  text set via `instrukt company status` does not post extra messages into the
  chat.
- Media URLs returned by Meta expire quickly and are capped by Meta's per-type
  Cloud API media limits; attachments exceeding caller or Meta limits or whose
  media handle has expired are marked not delivered under
  `project/instrukt/spec/feature/company/message-attachments`.
- Meta's WhatsApp Cloud API serves 1:1 customer chats with the business phone
  number; WhatsApp group chats are not delivered to Cloud API webhooks.
- Under internal workspace admission policies (`members` and `admins_only`),
  every WhatsApp sender is refused because WhatsApp provides no company
  workspace directory; customer help-desk use configures
  `admit: public_visitors`.

## Use cases

### UC-WA1: Verify a company's WhatsApp webhook subscription during Meta setup

```gherkin
Given an operator has declared a company's WhatsApp connector and inbound conversation route with its verify token secret
When Meta submits a subscription verification handshake with the matching verify token and a challenge
Then the WhatsApp verifier returns only the challenge value without disclosing any secret
But when the handshake omits required parameters or supplies a non-matching verify token
Then the verifier rejects the handshake without echoing the challenge or disclosing any secret
```

### UC-WA2: Accept only authenticated WhatsApp webhook deliveries for the declared business number

```gherkin
Given a company's WhatsApp connector and inbound conversation route are active with its app secret and business phone number
When Meta delivers a validly signed webhook containing one or more customer messages for that business phone number
Then every customer message in the delivery is accepted for that company's connector while status-only notifications acknowledge without starting a turn
But when a webhook has a missing or invalid signature or targets a different business phone number
Then the delivery is rejected without accepting any message or disclosing secrets
```

### UC-WA3: Fail closed under internal workspace admission policies

```gherkin
Given a company's WhatsApp connector operates under internal members-only or administrators-only admission
When a WhatsApp user sends a message with an attachment to the company's WhatsApp number
Then the connector refuses the sender as not one of the company's own
And no attachment on that message is fetched from Meta
```

### UC-WA5: Host multiple named WhatsApp connectors in one company home with isolated identities and rate limits

```gherkin
Given an operator declares two named WhatsApp connectors with distinct business phone numbers and credentials in one company home
When both connectors handle customer conversations and one encounters a Meta rate limit
Then each connector authenticates only its own business phone number, isolates its rate-limit waits, and posts through its own WhatsApp number without colliding with the other
```

### UC-WA6: Surface expired 24-hour customer-service windows cleanly on late replies

```gherkin
Given a company's WhatsApp connector attempts to post a reply to a customer conversation whose 24-hour customer-service window has closed
When Meta rejects the free-form message because the customer-service window expired
Then the connector reports a distinct non-retryable window-expired delivery failure instead of retrying as a transient outage
```

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/company/conversations](conversations.md)
- [project/instrukt/spec/feature/company/visitor-assistance](visitor-assistance.md)
- [project/instrukt/spec/feature/company/message-attachments](message-attachments.md)
- [project/instrukt/spec/feature/company/mail-delivery](mail-delivery.md)
- [project/instrukt/spec/feature/company/teams-conversations](teams-conversations.md)
- [project/instrukt/spec/feature/runner/outbound-tunnel-ingress](../runner/outbound-tunnel-ingress.md)
- [project/instrukt/design/architecture/outside-gate](../../../design/architecture/outside-gate.md)
- https://developers.facebook.com/docs/whatsapp/cloud-api — Meta WhatsApp Business Cloud API documentation.
