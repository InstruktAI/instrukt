---
description: Jailed inbound company mail answering — screening incoming shared company mail reached through the company's declared MCP mailbox server, drafting replies from company knowledge and commercial rules with a bounded review loop, and switching independently between draft-only and automatic sending outside the jail.
delivered_by: [email-responder]
---

# Inbound Mail Answering — Spec

## What it is

Inbound mail answering lets a company handle incoming messages on its
configured shared company mailboxes (such as `info@`, `orders@`, or `support@`)
through a standing jailed agent that prepares replies from the company's own
knowledge, style examples, and commercial guidance. Personal and individual
employee mailboxes are out of scope, and instrukt builds neither a mail server
nor mailbox connectors of its own: mailbox access is decoupled through the
company's existing MCP mailbox server declared under `instrukt mcp`
(`project/instrukt/spec/feature/runner/mcp-access`).

Every incoming message has HTML markup stripped to plain text and attachments
excluded before passing the platform's stateless untrusted-text screening
(`project/instrukt/spec/feature/screening/untrusted-text-screening`). Only
messages judged safe enter isolated execution under
`project/instrukt/spec/feature/runner/procedure-isolation`; unsafe or
unscreenable messages fail closed without creating a draft or sending anything
and alert company staff with metadata only.

Inside the jail, the authoring agent holds only minimal tools: public company
knowledge lookup (`project/instrukt/spec/feature/docs/progressive-retrieval`)
and creating or updating a reply draft through the company's declared mailbox
MCP server. The jailed agent never holds email-sending capability in any mode.
An independently toggleable bounded review pass (on by default in
automatic-sending mode, off by default in drafting mode, configurable in either
mode) checks each drafted reply against the company's requirements, rules,
policies, and commercial guidance (sender mood, upsell fit, and whether this is
the right moment to ask the sender for something else): at most one review
assessment, one rewrite by the author when findings exist, and one second
assessment to confirm whether the rewrite resolved them.

Whether a reply is sent automatically or kept as a draft is controlled by an
independent hard delivery switch in the company's configuration
(`project/instrukt/spec/feature/configuration/company-homes`). Sending does not
depend on the review, and in automatic-sending mode a deterministic non-AI host
step outside the jail sends the finalized draft through the company's declared
mailbox MCP server so the jailed agent remains strictly limited to creating
drafts.

## Canonical fields

### Decoupled MCP mailbox boundary

- **Companies only, shared addresses only:** Inbound mail answering operates
  exclusively inside company homes against configured shared company mailboxes
  (such as `info@`, `orders@`, or `support@`) reached through a company-declared
  MCP mailbox server (`project/instrukt/spec/feature/configuration/company-homes`,
  `project/instrukt/spec/feature/runner/mcp-access`). Personal and individual
  employee mailboxes are out of scope.
- **No mailbox connectors and no mail server:** Instrukt implements no
  provider-specific mail connectors (such as Gmail or Microsoft Graph clients)
  and operates no inbound mail server. Mailbox connectivity, provider choice,
  and MCP server onboarding stay decoupled behind `instrukt mcp`. Folder-level
  filtering is not required.
- **Deduplication and thread placement:** Each incoming message is processed at
  most once for its configured mailbox and message identity, and any drafted
  reply is placed in the originating thread through the declared mailbox MCP
  server so staff find it where they already work.
- **Outside-call metering:** MCP mailbox calls made through `instrukt mcp` and
  the guest Command Proxy follow the existing outside-call metering contract
  (`project/instrukt/design/architecture/outside-gate`).

### Pre-jail screening and fail-closed containment

- **Plain-text boundary:** Before screening or jailed execution, HTML markup is
  stripped to plain text and incoming attachments are excluded so untrusted
  markup and attachment payloads never enter the jailed agent.
- **Mandatory screening gate:** Every admitted incoming email's subject and
  plain-text body pass through
  `project/instrukt/spec/feature/screening/untrusted-text-screening` before any
  jailed turn starts.
- **Fail-closed on unsafe or unscreenable mail:** When screening judges an
  incoming email unsafe, refuses it at entry, times out, or fails due to a
  screening defect, processing stops before jailed execution: no draft is
  created, nothing is sent, and the company's configured staff notification
  path (the company's messaging channel, falling back to configured
  transactional email under `project/instrukt/spec/feature/company/mail-delivery`)
  receives a manual-handling alert naming the mailbox and message metadata
  without reproducing raw untrusted body text.

### Jailed authoring, company knowledge baseline, and draft-only boundary

- **Jailed execution:** Authoring runs inside the company guest's procedure
  jail (`project/instrukt/spec/feature/runner/procedure-isolation`) with
  minimal declared tools: public knowledge retrieval
  (`project/instrukt/spec/feature/docs/progressive-retrieval`) and creating or
  updating a reply draft via the declared mailbox MCP server (with destination
  and thread bound by the guest host so the jailed agent cannot redirect a
  reply to another address or thread).
- **Draft-only invariant:** In both drafting and automatic-sending modes, the
  jailed authoring agent and any jailed reviewing agent hold zero email-sending
  capability. All the agent itself may do with email is create drafts.
- **Company knowledge baseline and commercial rules:** The shared company
  domain ships a default answering procedure (`company/procedure/email-answering`)
  and reviewing procedure (`company/procedure/email-reviewing`) available to
  every company without creating a separate email domain. Each company keeps its
  dedicated `public` email answering doctrine and example replies section at
  `docs/project/design/email-answering.md` (and/or `public` sub-snippets under
  `docs/project/design/email-answering/*.md`), published under snippet ID
  `project/company-<slug>/design/email-answering` (and
  `project/company-<slug>/design/email-answering/...`). Every authoring and
  reviewing turn receives that entire `public` section as its baseline — with no
  silent size truncation — looks up additional `public` examples relevant to the
  incoming email, and applies the company's written rules (including commercial
  rules covering sender mood assessment, upsell fit, and whether this is the
  right moment to ask the sender for something else). When the canonical
  `public` baseline section is missing, empty, or unreadable, processing fails
  observably without creating a baseline-less draft or sending a reply.
- **Per-company extension:** A company tailors behavior by authoring its email
  answering doctrine and reply examples in its company knowledge repository and
  optionally pointing its committed configuration at a company-owned procedure
  override that extends the shared company answering procedure
  (`project/instrukt/spec/feature/configuration/company-homes`).

### Bounded review loop

- **Independent reviewer toggle and defaults:** Whether a drafted reply runs
  through an independent reviewer is controlled by its own per-responder toggle,
  defaulting to enabled in automatic-sending mode and disabled in drafting mode
  (configurable in either mode).
- **Isolated reviewer role:** When enabled, a separate jailed reviewer evaluates
  the draft against the same company requirements, rules, policies, style
  baseline, and commercial criteria (sender mood, upsell fit, and follow-up
  asks) using read-only public knowledge lookup and zero write or send tools.
- **Strict two-pass bound:**
  1. **First assessment:** Reviewer evaluates the initial draft. If no findings
     arise, review finishes immediately.
  2. **Single rewrite:** If the first assessment produces findings, the
     authoring agent rewrites the draft once against those findings.
  3. **Second assessment:** Reviewer evaluates the rewritten draft once more to
     assess whether the fix worked. No further rewrite or review round runs
     after this second assessment.

### Independent delivery switch

- **Hard switch independent of review:** Each configured responder entry
  declares a hard delivery switch between `draft` (default) and `send`.
  Whether a reply is sent is a hard switch of its own and does not depend on
  the review outcome (unresolved findings from a second review assessment may
  be surfaced to staff without overriding the hard delivery switch).
- **Out-of-jail sending:** In `send` mode, a deterministic non-AI host step
  outside the jail sends the finalized draft through the company's declared
  mailbox MCP server so the jailed agent remains restricted strictly to
  creating drafts in both modes.
- **Automated-mail and reply-loop protection:** Self-originated messages (from
  the responder's own mailbox or the company's outbound email address), RFC 3834
  auto-generated/auto-replied/bulk/mailing-list/DSN messages (`Auto-Submitted`,
  `Precedence`, `X-Auto-Response-Suppress`, `X-Autoreply`, `X-Autorespond`,
  `List-Id`, `List-Unsubscribe`, empty `Return-Path: <>`), and standard
  non-human/bounce/no-reply sender addresses (`mailer-daemon`, `postmaster`,
  `noreply`, `no-reply`, `bounce`, etc.) are suppressed deterministically before
  jailed drafting or sending. In addition, `send` mode bounds automatic sends to
  the same external sender within a rolling 24-hour window (3 sends max); if an
  unflagged auto-acknowledger exceeds that cap, the reply is kept as a draft and
  staff receive a metadata-only loop-protection alert while ordinary human
  correspondence retains unconditional hard-switch sending.

## Use cases

### UC-IMA1: Draft a reply to a safe incoming company email from company knowledge

```gherkin
Given a company home configures inbound mail answering in drafting-only mode against its declared shared-mailbox MCP server with its email answering doctrine and standard reply examples in company knowledge
When a safe incoming email arrives in that shared company mailbox
Then HTML markup is stripped to plain text, attachments are excluded, and the message passes untrusted-text screening before isolated execution starts
And the jailed responder prepares a reply drawing on the company's email answering baseline, relevant examples, and commercial guidance using only knowledge lookup and draft creation through the declared mailbox MCP server
And the reply is saved as a draft in the originating thread without being sent
```

### UC-IMA2: Bound draft review to one assessment, one rewrite, and one re-check

```gherkin
Given a company home configures inbound mail answering with draft review enabled
When an incoming safe email produces an initial draft that violates a company rule or commercial guideline
Then a separate jailed reviewer records findings against that draft
And the authoring responder rewrites the draft once to address the findings
And the reviewer evaluates the rewritten draft once more and stops with no further rewrite or review round
But when draft review is disabled for that responder
Then the initial draft completes without invoking a reviewer pass
```

### UC-IMA3: Switch between drafting only and automatic sending independently of review without granting the jailed agent send capability

```gherkin
Given a company home configures inbound mail answering for automatic sending against its declared mailbox MCP server
When a safe incoming email produces a finalized draft reply
Then the jailed agent creates the draft using draft-only capability and never sends email itself
And a deterministic non-AI host step outside the jail sends the finalized reply through the declared mailbox MCP server according to the hard delivery switch independently of review
```

### UC-IMA4: Fail closed when incoming mail is flagged unsafe or screening cannot complete

```gherkin
Given a company home configures inbound mail answering against its declared mailbox MCP server
When an incoming email is flagged as manipulative by untrusted-text screening or screening cannot complete
Then no jailed responder turn starts, no draft is created, and no reply is sent
And company staff receive a manual-handling alert naming the mailbox and message metadata without reproducing raw untrusted body text
```

### UC-IMA5: Tailor email answering per company without affecting other companies or personal mailboxes

```gherkin
Given a company home publishes its own email answering doctrine, reply examples, and optional company procedure override extending the shared company answering procedure
When safe incoming mail arrives in that company's configured shared mailbox
Then the responder applies that company's knowledge baseline and procedure override while leaving other companies unchanged
And personal and individual employee mailboxes remain outside the capability
```

## Known caveats

- Mailbox server connectivity and onboarding belong to `instrukt mcp`
  (`project/instrukt/spec/feature/runner/mcp-access`) and service onboarding,
  not to this capability.
- Once the deterministic host step sends a reply in automatic-sending mode,
  the external email cannot be recalled.
- Untrusted-text screening lowers prompt-injection risk rather than proving
  perfect detection; keeping the jailed responder restricted to public company
  knowledge, guest-bound reply destinations, and draft creation provides
  independent containment.
- Inbound mail answering is separate from deterministic platform transactional
  email (`project/instrukt/spec/feature/company/mail-delivery`) and from the
  public chat help-desk flow.

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/company/mail-delivery](mail-delivery.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/mcp-access](../runner/mcp-access.md)
- [project/instrukt/spec/feature/runner/procedure-isolation](../runner/procedure-isolation.md)
- [project/instrukt/spec/feature/screening/untrusted-text-screening](../screening/untrusted-text-screening.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](../docs/progressive-retrieval.md)
