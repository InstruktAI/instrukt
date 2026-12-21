---
description: Embeddable website chat widget — a company's visitors open a stylable Shadow DOM chat bubble from one script tag, converse over a browser-facing chat and server-sent events endpoint through the company's outbound tunnel, watch real tool-call activity without model thoughts, verify email in place, and receive late replies by email.
delivered_by:
  - website-chat-widget
---
# Embedded Chat — Spec

## What it is

Embedded chat joins a company's public website to that company's agent and
help desk through a single framework-free script tag with no central
multi-tenant proxy or third-party chat service. The widget runs inside its own
Shadow DOM so host site styles cannot collide with it, is served directly by
the company's own website chat connector inside the company guest, and reaches
the public internet through the company's outbound tunnel
(`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).

The connector follows the company conversation contract
(`project/instrukt/spec/feature/company/conversations`): it translates visitor
messages onto the company conversation spine, streams replies and live
tool-call activity back to the visitor's browser over Server-Sent Events (SSE),
supports an email-verification landing handoff that resumes the visitor's open
chat in place, and delivers late replies to a departed visitor's verified email
address through company transactional mail
(`project/instrukt/spec/feature/company/mail-delivery`).

## Canonical fields

### Connector declaration and origin allowlist

- A company home declares one or more website chat connectors under its
  connector declarations alongside other channel connectors
  (`project/instrukt/spec/domain/company`,
  `project/instrukt/spec/feature/configuration/layered-configuration`).
- Each website chat connector declares the explicit list of host site origins
  permitted to embed and converse with it. Cross-origin browser requests and
  session starts from any unlisted or malformed origin are refused fail-closed,
  and cross-origin response headers are emitted exclusively for listed origins.
- Each website chat connector binds only to a loopback address inside the
  company guest and is exposed publicly solely through an allowlisted outbound
  tunnel route (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).
  Because browsers cannot hold a shared signing secret, browser traffic uses
  the website chat connector's own public chat endpoints rather than the signed
  inbound webhook receiver
  (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).

### Single-script Shadow DOM widget and styling

- A single script element embeds the widget on any website (plain HTML, CMS, or
  static-site framework) with no host-page framework dependency. The connector
  serves the widget script itself so every company's widget matches its
  installed instrukt version with zero extra deployment.
- The widget renders inside a Shadow DOM isolated from host-page styles and
  exposes styling tokens as CSS custom properties that pierce the Shadow DOM.
- The widget offers separate named shape profiles (governing corner radius,
  border weight, and elevation) and named color profiles (governing surface and
  accent palettes). A site snippet may select a shape profile, select a color
  profile, and override any single token; host-page stylesheets may also
  override individual tokens directly without changing the snippet.
- When no styling profile or override is configured, the widget inherits the
  host site's font, follows the host site's light or dark mode automatically,
  and applies a neutral palette.
- Whenever an accent color is configured or overridden, the widget computes a
  readable foreground text color for that accent automatically so contrast
  holds.
- There is no web-based configurator page; the company's own agent writes the
  embed snippet for the site.

### Visitor session lifecycle, history, and live SSE streaming

- Starting a chat creates an isolated visitor conversation bound to a
  high-entropy opaque session credential issued to that browser without
  requiring third-party cookies. All message sends, history reads, and live
  stream subscriptions authenticate with that credential; one visitor can never
  read, stream, or post into another visitor's conversation, and arbitrary
  caller-chosen conversation identifiers are rejected.
- Conversation history for the visitor's own chat is retained by the connector
  so refreshing the page or navigating across pages on the same site restores
  the visitor's prior messages and replies.
- Replies and live turn activity travel to the browser over Server-Sent Events
  with unbuffered streaming headers and periodic keepalive heartbeats so
  long-lived quiet connections remain open through Cloudflare Tunnel's idle
  timeout window, and reconnecting browsers resume cleanly without losing
  already-delivered replies.
- Inbound visitor messages are bounded in size and rate-controlled alongside
  Cloudflare edge rate limiting at the tunnel hostname. Visitor messages enter
  the company conversation spine under the connector's stable conversation and
  sender identities without maintaining feature-local retry loops or pre-effect
  outboxes (`project/instrukt/principle/one-home-per-concern`).

### Rich GFM markdown rendering and live tool-call activity

- Message rendering stays lightweight (server-parsed GitHub-Flavored Markdown
  emitted as a closed safe JSON node tree and rendered strictly via DOM nodes
  in a plain Shadow DOM script; no heavy web framework, no `innerHTML` HTML
  injection, and no T3 session wrapping, client porting, names, logos, or
  trade dress).
- Replies render rich GitHub-Flavored Markdown — headings, emphasis, lists,
  blockquotes, tables, fenced code blocks with copy, clickable external links
  (`https://`, `mailto:`, and `tel:` opening external URLs safely in a new tab
  with no referrer so links to public PDFs, brochures, and documentation pages
  work naturally on explicit visitor click), and inline HTTPS images strictly
  from the company's own declared allowed site origins or the connector's own
  origin (loaded without sending a referrer).
- To prevent zero-click visitor tracking or URL-encoded data exfiltration to
  untrusted third parties (`sdlc/policy/security-awareness`), Markdown images
  targeting any HTTPS host outside the company's allowed origins and connector
  origin are never auto-fetched; they render instead as safe clickable links
  that load only if the visitor chooses to open them.
- Raw HTML embedded in untrusted markdown text is neutralized rather than
  injected into the widget DOM, and unsafe link or image URL schemes (such as
  `javascript:` or `data:`) are rejected so untrusted markup never executes
  script in the widget or host page (`sdlc/policy/security-awareness`).
- While a turn is in progress, the widget displays:
  - real tool calls and their results as they start and complete (such as
    public documentation lookups and what came back), projected from
    `INSTRUKT_JAILED_ACTIVITY` where jailed `conversation_id` equals the
    website chat conversation's 32-hex identifier;
  - a plain `"working…"` indicator during stretches with no tool calls (before
    the first lookup and while an answer is being composed).
- The widget never displays model thoughts or internal reasoning summaries, and
  omits friendly label rewrites, collapsible thought panels, or per-company
  activity toggles.

### Email-verification landing and same-chat resume

- The connector exposes an email-verification landing endpoint on the company's
  public tunnel hostname for verification links issued by the channel-neutral
  help-desk email wall.
- The email wall owns issuing verification links, checking token validity,
  expiry, and single-use consumption, and storing the verified email address
  for each conversation (`project/instrukt/principle/one-home-per-concern`).
  The website chat connector owns strictly the browser-facing handoff boundary:
  - It delegates incoming verification requests to the active email-wall
    verifier contract. When no email-wall verifier is active (such as before
    the channel-neutral help desk is enabled) or when the verifier rejects the
    link, the landing endpoint fails closed with a clear non-disclosing notice
    and emits no stream update.
  - When the verifier accepts the link and names the verified visitor
    conversation, the landing endpoint displays a clear confirmation page
    inviting the visitor back to their open chat, pushes a live
    verification-completed update over that conversation's active SSE stream,
    and triggers the verified-conversation resume handoff so the AI begins
    answering in that same open chat.
  - Because the open chat panel receives the live update over its existing SSE
    stream (and reconnecting browsers read updated state from the verifier
    contract), the chat resumes in place without a manual page reload even when
    the visitor opened the email link in another tab, email application, or
    device.

### Late-reply email delivery

- When an answer is posted to a website chat conversation while no visitor
  stream is actively connected, the connector checks the email-wall /
  conversation contract for a verified visitor email address for that
  conversation (keeping no duplicate connector-owned verified-email store) and,
  when one is supplied, delivers that reply to that address through company
  transactional mail (`project/instrukt/spec/feature/company/mail-delivery`).
- When a visitor is actively connected on the live stream, or when no verified
  email address is supplied for that conversation, no late-reply email is sent.

### Admission boundary

- Under the current company conversation contract
  (`project/instrukt/spec/feature/company/conversations`), unverified anonymous
  website visitors are not company members and fail closed so they never reach
  an unjailed company-agent session or consume AI tokens prior to delivery of
  stranger admission and the email wall.
- Security-sensitive failures, origin rejections, and verification errors never
  expose internal paths, credentials, or other visitors' conversation details
  in browser responses or logs (`sdlc/policy/security-awareness`).

## Use cases

### UC-EMC1: Embed and style a company chat widget on an authorized site

```gherkin
Given a company has an admitted website chat connector declaring an authorized site origin
When a visitor loads a page on that authorized origin containing the single widget script snippet with a chosen shape profile, a chosen color profile, and an accent color override
Then the widget mounts inside an isolated Shadow DOM with that shape profile, color profile, accent override, and automatically computed readable text contrast on the accent
And when the host page overrides a styling token through CSS custom properties without editing the snippet
Then the widget adopts the host page override while keeping host styles isolated from its internal layout
And when a page embeds the widget with no styling attributes
Then the widget inherits the host page font, follows the host light or dark mode, and renders in its default neutral palette
```

### UC-EMC2: Start a visitor chat, send messages, and resume history across reloads

```gherkin
Given a company has an admitted website chat connector serving a visitor on an authorized site origin
When the visitor opens the chat and sends a message
Then the connector establishes an isolated visitor conversation with an opaque browser-held credential and forwards the message onto the company conversation pipeline
And when the visitor reloads the page or navigates to another page on the same site
Then the widget restores that visitor's prior conversation messages using the browser-held credential
But when another browser without that credential attempts to read history, stream replies, or post to that conversation
Then the connector refuses the request without disclosing any conversation content
```

### UC-EMC3: Stream replies and live tool-call activity without showing model thoughts

```gherkin
Given a visitor has an active website chat conversation subscribed to the live event stream
When an agent turn begins, runs tool calls that return results, composes an answer, and posts its reply
Then the widget shows a plain working indicator during stretches with no tool calls, displays each real tool call and its result as it occurs, and streams the final reply without showing any model thoughts or internal reasoning summaries
And when the stream remains quiet across idle periods or disconnects temporarily through the tunnel
Then keepalive heartbeats keep the stream open and reconnection catches up cleanly without losing delivered replies
```

### UC-EMC4: Render rich GFM markdown and safe public links while neutralizing unsafe markup and third-party image auto-fetches

```gherkin
Given a visitor has an open website chat panel on an authorized company site
When a reply contains GitHub-Flavored Markdown including tables, fenced code blocks, clickable public links such as PDFs or documentation pages, an HTTPS image hosted on one of the company's allowed origins, an HTTPS image hosted on an unlisted third-party host, and raw inline HTML or unsafe URL schemes
Then the widget renders the formatted markdown, tables, copyable code blocks, safe external links, and the company-origin HTTPS image inline without sending a referrer
And the unlisted third-party image is not auto-fetched and renders instead as a safe clickable link
And raw inline HTML and unsafe link or image schemes are neutralized so no untrusted script executes in the widget or host page
```

### UC-EMC5: Hand off email-verification landing to resume the same open chat

```gherkin
Given a visitor has an open website chat subscribed to the live event stream and an email-wall verifier contract is active for the company
When the visitor opens a verification link on the connector's landing endpoint in another tab or on another device and the email-wall verifier accepts it for that conversation
Then the landing page confirms verification, the connector pushes a live verification-completed update over that conversation's active event stream without requiring a page reload, and the connector hands off verification completion so the AI begins answering in that same open chat
But when no email-wall verifier is active or the email-wall verifier rejects the link
Then the landing endpoint fails closed with a non-disclosing notice and emits no stream update or resume handoff
```

### UC-EMC6: Deliver late replies to a departed visitor's verified email address

```gherkin
Given a website chat conversation has no active connected visitor stream and the email-wall contract supplies a verified visitor email address for that conversation
When a reply is posted to that conversation
Then the connector delivers the reply to that verified email address through company transactional mail
And when the visitor is actively connected to the live stream or no verified email address is supplied for that conversation
Then no late-reply email is sent
```

### UC-EMC7: Reject unauthorized site origins and fail closed against unverified access

```gherkin
Given a company has an admitted website chat connector with an explicit list of allowed site origins
When a browser on an unlisted origin requests to start a chat or post a message
Then the connector refuses the request fail-closed and emits no cross-origin allowance for that origin
And when an unverified website visitor sends a message under standard company member admission without stranger help-desk admission enabled
Then the connector fails closed without starting or invoking an unjailed company-agent session
```

## Known caveats

- Cloudflare edge rate limiting, bot protection, and path-specific SSE cache
  bypass rules belong to the Cloudflare zone configuration fronting the
  company's outbound tunnel
  (`project/instrukt/spec/feature/runner/outbound-tunnel-ingress`).
- Visitor session credentials persist in browser storage on the embedding site
  origin so third-party cookies are not required; clearing site storage or
  switching browsers starts a fresh anonymous conversation.
- Stranger admission, email-wall prompts, ERPNext customer lookup, jailed
  help-desk procedure execution, and daily per-person message caps belong to
  the channel-neutral help-desk and jailed-runtime contracts rather than this
  channel connector.

## See Also

- project/instrukt/spec/domain/company
- project/instrukt/spec/feature/company/conversations
- project/instrukt/spec/feature/company/mail-delivery
- project/instrukt/spec/feature/runner/outbound-tunnel-ingress
- project/instrukt/spec/feature/runner/single-ingress-webhook-termination
- project/instrukt/spec/feature/configuration/layered-configuration
- project/instrukt/principle/one-home-per-concern
- sdlc/policy/security-awareness
