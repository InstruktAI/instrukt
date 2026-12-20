---
description: Internal transactional company email over a single provider-neutral SMTP path with per-company credentials and company-overridable templates.
delivered_by: [outbound-email]
---
# Mail Delivery — Spec

## What it is

Instrukt provides one internal, provider-neutral SMTP sending path for
deterministic platform transactional emails on behalf of a company — such as
public help-desk email-wall verification links, late website-widget replies,
and owner notifications for companies without a messaging platform —
with no host email service, no email MCP service, and no agent-facing email
sending CLI. Agents sending business email use the company's own mailbox
service (such as Google Workspace or Microsoft 365) through MCP. A trial
company starts on our Brevo SMTP relay using its own dedicated SMTP key and
sending from `instrukt.ai`. When a company graduates, it swaps in its own SMTP
relay (such as its own Brevo, Google Workspace, or Microsoft 365 account) and
its own committed email templates without changing calling platform flows.

## Canonical fields

### Single transactional SMTP path

- Every platform transactional email for a company leaves through one internal
  SMTP sending path owned by the company context, invoked by deterministic
  platform flows rather than exposed as a general agent email-sending service
  or CLI.
- Delivery goes directly to the company's configured SMTP relay with no local
  pre-effect outbox, retry queue, or host email daemon
  (`project/instrukt/principle/one-home-per-concern`, `sdlc/policy/state-storage`).
- Outbound SMTP settings and secret references belong to the company's
  settings document under
  `project/instrukt/spec/feature/configuration/company-homes`; this capability
  consumes only the admitted configuration and resolved company-home secret for
  the target company.
- Each company holds its own SMTP credential in its own home's secrets file, so
  no credential is shared across companies and revoking or rotating one
  company's key affects no other company (`sdlc/policy/security-awareness`).
- When a target company has no outbound email configured, or its email
  configuration is withheld due to validation findings, delivery is refused
  fail-closed naming the configuration prerequisite without disclosing secret
  values.

### Direct and templated sending

- Platform callers may send either a direct transactional email (recipient,
  subject, and body) or a templated email (recipient, template name, and
  template variables, with optional subject override).
- Templates are provider-neutral and rendered locally before SMTP transmission,
  so switching SMTP providers (Brevo, Google Workspace, Microsoft 365, or any
  standard SMTP server) requires zero changes to templates or callers.
- **Template resolution order:**
  1. The target company's committed template override in its company home
     repository, when present (resolved from the company home without following
     symlinks or escaping the company repository root).
  2. Instrukt's shipped default template for that name, when the company home
     provides no override (allowing trial companies to hold zero template files
     while sending from `instrukt.ai`).
- Requesting an unknown template name absent from both the company home and
  shipped defaults, or supplying malformed template content or missing required
  variables, is refused before opening an SMTP connection.

### Transport security, input validation, and failure behavior

- SMTP connections require TLS (STARTTLS or implicit TLS) with certificate
  verification by default (`sdlc/policy/security-awareness`). Plaintext
  credential submission over an unencrypted network connection is refused.
- Recipient addresses, sender addresses, reply-to addresses, and subject lines
  are validated before opening an SMTP connection; malformed addresses or
  header-injection characters (such as CR/LF control characters) are refused
  locally.
- Untrusted variable values rendered into HTML templates are context-encoded
  for HTML to prevent markup injection (`sdlc/policy/security-awareness`).
- On SMTP refusal, authentication error, timeout, or connection failure, the
  operation fails closed with a diagnostic error that never exposes SMTP
  passwords, keys, or raw secret material.

### SMTP call cost

Count every outbound SMTP delivery attempt as a charged outside-service call
under its caller and company scope through the outside-call meter
(`project/instrukt/design/architecture/outside-gate`,
`sdlc/policy/outside-call-cost`). Validation, template resolution failures, and
missing configuration occur locally with zero SMTP requests.

## Use cases

### UC-MD1: Deliver a transactional email for a company

```gherkin
Given a company home has valid outbound SMTP settings and its SMTP credential recorded in its secrets file
When a platform flow sends a transactional email with recipient, subject, and body for that company
Then the email is delivered directly through that company's configured SMTP relay using its configured sender identity and credential
And the outbound SMTP call is counted for that caller without creating a local retry outbox
But when the company has no valid outbound email configuration, the recipient or subject is invalid, or the SMTP relay refuses delivery
Then delivery fails closed without disclosing credentials and reports the cause
```

### UC-MD2: Deliver a templated transactional email using trial defaults and company overrides

```gherkin
Given a trial company home declares our Brevo SMTP relay with its own SMTP key sending from instrukt.ai and holds no custom template files
When a platform flow sends a named template email with variables for that company
Then the email renders the shipped default template and delivers through the configured Brevo SMTP relay
When the company graduates by updating its company settings to its own SMTP relay and sender identity and committing its own template override in its company home
And the platform flow repeats the identical templated send
Then the email renders the company's own template and delivers through the company's own SMTP relay with no change to the caller
But when a caller requests a template name absent from both the company home and shipped defaults
Then delivery is refused locally before opening an SMTP connection
```

## Known caveats

- Outbound email performs direct SMTP submission with no local persistence or
  retry outbox; calling platform flows handle delivery failures according to
  their own flow.
- Once accepted by an SMTP relay, a sent email cannot be recalled. Post-relay
  delivery outcomes (bounces, spam filtering, recipient inbox placement) belong
  to the SMTP provider.
- Agent-initiated business email belongs to the company's own mailbox MCP
  integration (such as Google Workspace or Microsoft 365 under a dedicated
  company agent seat), and inbound email reception and reply drafting belong to
  separate mailbox capabilities; both are outside this spec.

## See Also

- project/instrukt/spec/domain/company
- project/instrukt/spec/feature/configuration/company-homes
- project/instrukt/design/architecture/outside-gate
