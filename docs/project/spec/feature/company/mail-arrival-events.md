---
visibility: internal
delivered_by: [company-mail-arrival-events]
description: Event-driven company shared-mailbox intake — push-triggered company-scoped mail arrival events without periodic mailbox scans, per-message event confinement, safe original PDF retrieval, and fail-closed screened evidence.
---
# Company Mail Arrival Events — Spec

## What it is

Company mail arrival events let a company home wake a subscribed company
procedure when mail arrives in a designated shared company inbox without
periodic mailbox or folder scans. External push notifications land on the
company's verified inbound webhook endpoint
(`project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework`),
trigger an immediate provider delta read on the reacting computer, and emit a
sanitized, provider-neutral `company.mail.received` event carrying only
authenticated inbox and message references.

This capability is separate from the jailed public email responder
(`project/instrukt/spec/feature/company/inbound-mail-answering`), which sweeps
on a cadence and strips attachments. Subscribed procedures inspect structure,
download original PDF bytes for restricted storage, and read screened plain
text strictly through event-confined `instrukt company mail` commands backed by
the company inbox's own read-only OAuth grant — never through a personal sign-in
and never through raw agent MCP access to the mailbox.

## Canonical fields

### Provider-neutral inbox declaration (`inboxes.<key>` in `company.yaml`)

Each company home declares shared inboxes under `inboxes.<key>`
(`project/instrukt/spec/feature/configuration/company-homes`):

| Field | Contract |
| --- | --- |
| `inboxes.<key>` | Inbox key following project-slug grammar (`[a-z][a-z0-9-]*`). |
| `provider` | Closed provider enum; currently `google_workspace`. |
| `address` | Single shared company email address; must be unique across `inboxes` (case-insensitive) and must not match any member email in `members`. |
| `enabled` | Optional boolean, default `false`. Enabling an inbox requires at least one enabled `procedures.<p>` entry whose `subscriptions` match `company.mail.received`. |
| `webhook` | Name of a declared `webhooks.<domain>` source in the same `company.yaml` using `verify: google-pubsub` (for `google_workspace`). |
| `topic` | Required for `google_workspace`: GCP Pub/Sub topic resource (`projects/<project>/topics/<topic>`). |
| `client.id`, `client.secret` | Required `${NAME}` references into the company home's `secrets.env` for the company's OAuth client (never literals). |
| `label_ids` | Optional nonempty list of Gmail label IDs to watch and filter; defaults to `["INBOX"]`. |

### Push-driven intake, watch renewal, and event contract

- **Zero periodic mailbox scans:** Mailbox deltas are read only when a verified
  push notice arrives on the company's webhook, once on runner service startup
  for crash-recovery catch-up, when a paused inbox transitions back to
  `enabled: true`, automatically after re-sign-in completes for a
  previously held inbox, on bounded `instrukt-outside::Gate` retries of a
  transiently failed owed delta, when daily watch renewal observes a higher
  provider cursor than stored, or on an explicit operator `sync` command.
- **Google Workspace push authentication (`verify: google-pubsub`):** Ingress
  verifies the Cloud Pub/Sub OIDC bearer JWT off the serial HTTP accept loop
  against Google's JWKS (asymmetric algorithms only), pinning `iss`, exact
  `aud` (defaulting to `${ingress.url}/hooks/inbound/company/<name>/<domain>`),
  `exp`/`nbf`, `email_verified: true`, and exact `email` matching the declared
  `service_account`. Delivery claims key on `message.messageId` so retries with
  changing `deliveryAttempt` remain idempotent. Ingress maps the decoded
  `emailAddress` against `company.yaml`'s `inboxes` and publishes only
  `{"inbox": "<key>"}` (never the raw address, body, or pushed `historyId`).
  Unknown or disabled addresses return HTTP `202` with a redacted warning.
- **Atomic delta commit and replay protection:** The reacting computer reads
  `users.history.list` from the stored cursor in `company_inbox_cursors`
  (`state/instrukt.db`), filtering `messageAdded` and `labelAdded` for the
  configured label IDs. It never trusts a pushed `historyId` as the cursor.
  Appending `company.mail.received` events and advancing the cursor execute in
  one SQLite transaction. Each event carries:
  - `type`: `company.mail.received`
  - `home`: `company:<name>`
  - `subject`: `mail_message:<company>/<inbox>/<message_id>` (`ReferenceKind::MailMessage`, reserved against webhook spoofing)
  - `id`: deterministic `occurrence_id(&["company-mail", company, inbox, message_id])`
  - `data`: `{"inbox": "<key>", "message": "<message_id>"}` only — zero raw
    mail text, sender, subject, filename, document bytes, or credentials.
- **Daily watch renewal and failure recovery:** The runner renews Gmail
  `users.watch` approximately once every 24 hours (~2 idle calls/inbox/day
  including the one `users.history.list` delta triggered by Google's immediate
  post-watch notification, metered under `service = "gmail"`). Every
  runner-driven Gmail call runs through `instrukt-outside::Gate`, so transient
  failures (HTTP 429, HTTP 403 quota/rate-limit reasons, 5xx, timeouts, or
  unreachability) retain the owed inbox delta in-process and retry with
  exponential backoff (`Retry-After` honored) without needing another push,
  restart, or daily renewal. Non-quota HTTP 403 permission failures surface
  their own operator alert without misclassifying the login as revoked. When a
  stored cursor already exists, a non-revocation watch renewal failure (such as
  HTTP 400/403/404/429/5xx) raises a redacted operator alert and retries
  independently through `outside_gate` without blocking pushed, owed, or `sync`
  delta reads while the existing watch remains valid. If the
  watch response `historyId` exceeds the stored cursor, one catch-up delta runs
  immediately. If no push arrives within 15 minutes after renewal, one redacted
  operator alert is raised per episode. On expired `historyId` (HTTP 404), one
  paginated per-label (OR union, deduplicated) `messages.list` recovery query
  from `cursor_at` minus 1 hour overlap runs with a redacted operator alert; if
  either history or fallback pagination hits its safety page bound with
  `nextPageToken` still present, the cursor holds without advancing and a
  redacted operator alert is raised. On revoked or missing company login, the
  cursor holds without advancing, no recurring external calls are made while
  held, one redacted operator alert names the recovery command, and catch-up
  resumes automatically once re-sign-in completes. Transport holds only
  `gmail.readonly` and never sends mail or writes business records.

### Dedicated company inbox OAuth grant

Runner's MCP sign-in home (`instrukt-runner::mcp::inbox`) owns inbox client
registrations, pending sign-ins, encrypted tokens, renewal leases, and
generation fencing in `state/instrukt.db` (`mcp_registrations`, `mcp_logins`,
`mcp_sign_ins`, `mcp_generations`) under the reserved internal server namespace
`inbox:<key>`, outside `instrukt mcp list|list-tools|call`. Sign-in uses PKCE
`S256` through `rmcp`/`oauth2` and `/hooks/inbound/sign-in/<return_id>`,
completes for declared inboxes even while `enabled: false` (without starting a
watch or emitting arrival events), and verifies the signed-in account email
equals `inboxes.<key>.address` (company mailbox account only; personal accounts
refused). Scopes are fixed to `gmail.readonly`, `openid`, and `email` with
offline access.

### Event-confined inspection, original PDF fetch, screened evidence, and retry

Every data command accepts only `<event-id>` (never a raw mailbox or message
selector) and verifies in `state/instrukt.db` that the event exists, belongs to
the caller's company, has `ReferenceKind::MailMessage`, and has type
`company.mail.received` before contacting any external service:

| Command | Contract |
| --- | --- |
| `instrukt company mail show <event-id>` | Lists safe structural metadata only (`event_id`, `inbox`, `message_id`, `has_body`, and MIME parts with `part_id`, allowlisted `media_type`, `size_bytes`, and `pdf_eligible`); omits sender, subject, filename, and body. |
| `instrukt company mail fetch <event-id> --part <part-id> --output <path>` | Resolves `part_id` within the verified message, enforces size ceiling (25 MiB) and `%PDF-` header magic, writes exact original bytes atomically to a new `0600` file (refusing symlinks and existing files), and outputs only `{sha256, size_bytes, part_id, path}`. |
| `instrukt company mail evidence <event-id> (--body \| --part <part-id>)` | Extracts plain text (HTML stripped via `html5gum`; PDF extracted in an isolated `pdftotext` subprocess with clean environment, wall-clock timeout, bounded stdout, and pre-checked `/Encrypt` detection — zero silent truncation), runs fail-closed `instrukt-screening`, and releases text only on `Safe`. |
| `instrukt company mail retry <event-id>` | Emits a new `company.mail.received` occurrence on the same `mail_message` subject referencing the original `event_id` via `causationid`. |
| `instrukt company mail clients\|sign-in\|sign-out\|status\|sync` | Operator onboarding, login lifecycle, non-secret status, and explicit catch-up. |

Closed outcomes for `show`, `fetch`, and `evidence`: `safe`, `unavailable`,
`revoked`, `gone`, `too_large`, `not_pdf`, `encrypted`, `no_text`, `unsafe`,
`unscreenable`. None of these outcomes or operator logs/alerts reproduce raw
mail bodies, subjects, senders, filenames, PDF contents, or credentials.

## Use cases

### UC-MAE1: Wake a subscribed company procedure on push delivery without periodic scans

```gherkin
Given a company home configures an enabled shared inbox backed by a Google Pub/Sub webhook and an enabled company procedure subscribing to company.mail.received with subject identity
When a verified push notification arrives for that inbox without any timer or sweep advancing
Then the reacting computer reads only the incremental mailbox delta and appends one company.mail.received event carrying only inbox and message references
And only that company's subscribed procedure wakes with a per-message subject identity while other companies and disabled inboxes receive no activation
```

### UC-MAE2: Reject unauthenticated or cross-tenant push deliveries and suppress replays safely

```gherkin
Given a company home declares a Google Pub/Sub webhook pinned to its push service account and endpoint audience
When requests arrive with an invalid signature, wrong issuer, wrong audience, expired token, or another service account email
Then ingress rejects each request before decoding or publishing
When the same Pub/Sub messageId is redelivered with a higher deliveryAttempt or a forged higher historyId is pushed
Then duplicate deliveries emit no second event and subsequent real mail is never skipped
```

### UC-MAE3: Confine message inspection and original PDF retrieval to the verified company and event

```gherkin
Given a company session holds a recorded company.mail.received event for its company with a synthetic PDF attachment
When the session runs show and fetch for that event and part
Then show returns only structural part metadata without sender, subject, or filename and fetch writes the exact original PDF bytes to a new owner-only file reporting only digest and size
But when a session passes another company's event ID or an event ID from a spoofed webhook domain
Then the command refuses before making any external mailbox call
```

### UC-MAE4: Gate body and PDF evidence behind isolated extraction and fail-closed screening

```gherkin
Given a recorded company.mail.received event with synthetic mail text and PDF attachments
When evidence is requested for a benign PDF or body
Then isolated extraction and untrusted-text screening approve the text and return it marked as untrusted evidence
But when the attachment contains prompt-injection text, is encrypted, has no extractable text, is not a PDF, exceeds size limits, or screening is unavailable
Then evidence returns the corresponding closed outcome and releases zero text
```

### UC-MAE5: Recover missed notifications, expired cursors, and revoked access without losing mail or leaking data

```gherkin
Given an enabled company inbox with a stored cursor
When a push notification is dropped and daily watch renewal runs, or when a history cursor expires, or when the inbox OAuth grant is revoked and later re-authorized
Then missed mail is recovered without duplicates, missing push delivery or revoked access raises a redacted operator alert, and canary sender, subject, filename, and PDF strings never appear in durable events, logs, alerts, or SQLite state
```

### UC-MAE6: Transfer a fetched PDF through an MCP tool call without placing bytes in argv or transcripts

```gherkin
Given an agent holds an owner-only fetched PDF file on disk and a company storage MCP server
When the agent invokes instrukt mcp call with --file-base64 binding that file to a JSON payload field
Then the host CLI injects the base64-encoded bytes into the outbound MCP tool request without echoing file bytes in stdout or logs
```

## Known caveats

- `pdftotext` (`poppler-utils`) must be installed on hosts running PDF evidence
  extraction (`hosting/bootstrap-guest.sh` installs it in company guests); if
  absent, PDF evidence fails closed with `unavailable`.
- Scanned image-only PDFs contain no text layer and return `no_text` for manual
  handling; OCR is out of scope.
- Real Google Cloud Pub/Sub organization-policy exceptions, OAuth consent, and
  Google Drive folder permissions remain verified during live onboarding
  (`company/procedure/onboarding/services/google-workspace`) rather than local
  loopback tests.
- Existing `email_responders` (`project/instrukt/spec/feature/company/inbound-mail-answering`)
  remains unchanged and independent.

## See Also

- project/instrukt/design/architecture/homes
- project/instrukt/adr/0014-direct-gmail-rest-client-for-company-inboxes
- project/instrukt/spec/feature/runner/inbound-webhook-endpoint-framework
- project/instrukt/spec/feature/configuration/company-homes
- project/instrukt/spec/feature/runner/procedure-subscription-routing
- project/instrukt/spec/feature/runner/mcp-access
- project/instrukt/spec/feature/company/inbound-mail-answering
- company/procedure/onboarding/services/google-workspace
