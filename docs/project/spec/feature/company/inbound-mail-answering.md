---
description: Jailed inbound company mail answering — screening incoming shared-mailbox messages, drafting replies from company knowledge and commercial rules with a bounded review loop, and holding drafts or sending via a deterministic host step.
delivered_by: [email-responder]
---

# Inbound Mail Answering — Spec

## What it is

Inbound mail answering lets a company handle incoming messages on its shared
company mailboxes (such as `info@`, `orders@`, or `support@`) through a
standing jailed agent that prepares replies from the company's own knowledge,
style examples, and commercial guidance. Personal employee mailboxes are out of
scope, and instrukt operates no inbound mail server of its own: it connects to
the mailbox the company already uses (Google Workspace Gmail first, behind a
provider-neutral inbound mailbox contract that admits additional providers such
as Microsoft 365 without changing the answering flow).

Every incoming message passes the platform's stateless untrusted-text screening
(`project/instrukt/spec/feature/screening/untrusted-text-screening`) before any
jailed turn runs. Screening receives the message subject and plain-text body
with HTML markup stripped and untrusted attachments excluded. Only messages
judged safe enter isolated execution under
`project/instrukt/spec/feature/runner/procedure-isolation`.

Inside the jail, the authoring agent holds only minimal tools: public company
knowledge lookup (`project/instrukt/spec/feature/docs/progressive-retrieval`)
and creating or updating a reply draft in the originating mailbox thread. The
jailed agent never holds email-sending capability in any mode. An optional
bounded review pass checks the draft against the company's rules and commercial
guidance (sender mood, upsell fit, and whether to ask the sender for something
else): at most one review, one rewrite by the author when findings exist, and
one second assessment to confirm whether the rewrite resolved them.

Whether a finalized reply stays a draft or is sent automatically is controlled
by an independent delivery switch on the company's mailbox configuration
(`project/instrukt/spec/feature/configuration/company-homes`). In automatic
send mode, a deterministic non-AI host step outside the jail sends a passing
draft, while a rewrite that still fails the second review assessment is held as
a draft and surfaced to company staff rather than sent automatically.

## Canonical fields

### Shared-mailbox intake and provider-neutral boundary

- **Companies only, shared addresses only:** Inbound mail answering operates
  exclusively on configured shared company mailboxes (such as `info@`,
  `orders@`, or `support@`) declared in a company home's committed settings
  (`project/instrukt/spec/feature/configuration/company-homes`). Personal and
  individual employee mailboxes are outside scope.
- **No self-hosted mail server:** Incoming mail is ingested from the company's
  existing mailbox provider through a provider-neutral inbound-mailbox
  connector contract (Google Workspace Gmail first; additional providers such
  as Microsoft 365 plug into the same internal contract without altering the
  screening, drafting, review, or sending flow). Folder-level connector
  filtering is not required.
- **Deduplication and thread placement:** Each incoming message is processed at
  most once for its mailbox and provider message identity, and any drafted
  reply is attached to the originating email thread in that same company
  mailbox so staff see it where they already work.
- **Outside-call metering:** Provider mailbox reads, draft writes, and host
  sends are counted as charged outside-service calls under the company's scope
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
  receives a concise manual-handling alert identifying the mailbox, thread
  subject/sender metadata, and that the message was withheld by screening
  without echoing raw untrusted body text.

### Jailed authoring, company knowledge baseline, and draft-only boundary

- **Jailed execution:** Authoring runs inside the company guest's procedure
  jail (`project/instrukt/spec/feature/runner/procedure-isolation`) with
  minimal declared tools: public knowledge retrieval
  (`project/instrukt/spec/feature/docs/progressive-retrieval`) and creating or
  updating a reply draft in the originating mailbox thread.
- **Draft-only invariant:** In both `draft` and `send` delivery modes, the
  jailed authoring agent and the jailed reviewing agent have zero email-sending
  capability. Only a deterministic non-AI host step outside the jail can send a
  draft.
- **Company knowledge baseline and commercial rules:** The shared company
  domain ships a default answering procedure available to every company without
  creating a separate email domain. The procedure directs the responder to load
  the company's email answering doctrine and standard reply examples from the
  company's knowledge base as its baseline, look up examples relevant to the
  incoming email, and apply the company's written rules — including commercial
  rules covering sender mood assessment, upsell fit, and whether this is the
  right moment to ask the sender for something else.
- **Per-company extension:** A company tailors behavior by authoring its email
  answering doctrine and reply examples in its company knowledge repository and
  optionally pointing its committed configuration at a company-owned procedure
  override that extends the shared company answering procedure
  (`project/instrukt/spec/feature/configuration/company-homes`).

### Bounded review loop

- **Independent reviewer toggle and defaults:** Whether a drafted reply runs
  through an independent reviewer is controlled by its own per-mailbox setting
  (defaulting to enabled in `send` mode and disabled in `draft` mode, and
  configurable in either mode).
- **Isolated reviewer role:** When enabled, a separate jailed reviewing turn
  evaluates the draft against the same company rules, policies, style baseline,
  and commercial criteria (sender mood, upsell fit, and follow-up asks) using
  read-only public knowledge lookup and returning a structured pass/fail
  verdict with concrete findings.
- **Strict two-pass bound:**
  1. **First assessment:** Reviewer evaluates the initial draft. If it passes,
     review finishes immediately.
  2. **Single rewrite:** If the first assessment fails with findings, the
     authoring agent rewrites the draft once against those findings.
  3. **Second assessment:** Reviewer evaluates the rewritten draft once more to
     check whether the findings were resolved. Processing stops after this
     second assessment regardless of outcome; no third round runs.

### Delivery switch and deterministic host sending

- **Independent delivery switch:** Each configured mailbox declares a hard
  delivery mode switch: `draft` (default) or `send`.
  - In **`draft`** mode, the reply remains a draft in the company mailbox
    (carrying any unresolved review findings to staff when the reviewer is
    enabled and the rewrite still fails).
  - In **`send`** mode, when no review is enabled or when review passes (on the
    first or second assessment), a deterministic non-AI host step outside the
    jail sends that exact finalized draft through the company's mailbox
    connector.
- **Twice-failed review safety hold:** When review is enabled in `send` mode
  and the rewritten draft still fails the second assessment, the host step
  withholds automatic sending, preserves the draft in the mailbox, and notifies
  company staff with the unresolved review findings so a person decides whether
  to edit and send it.

## Use cases

### UC-IMA1: Draft a reply to a safe incoming company email from company knowledge

```gherkin
Given a company home connects a shared company mailbox configured in draft mode with its email answering doctrine and standard reply examples published in company knowledge
When a safe incoming email arrives on that shared mailbox
Then the message passes untrusted-text screening with HTML stripped and attachments excluded before isolated execution starts
And the jailed responder prepares a reply drawing on the company's email answering baseline, relevant examples, and commercial guidance using only knowledge lookup and draft creation
And the reply is saved as a draft in the originating mailbox thread without being sent
```

### UC-IMA2: Bound draft review to one assessment, one rewrite, and one re-check

```gherkin
Given a company home connects a shared company mailbox with draft review enabled
When an incoming safe email produces an initial draft that violates a company rule or commercial guideline
Then a separate jailed reviewer records findings against that draft
And the authoring responder rewrites the draft once to address the findings
And the reviewer evaluates the rewritten draft once more and stops with no further rewrite or review round
But when draft review is disabled for that mailbox
Then the initial draft finishes without invoking a reviewer pass
```

### UC-IMA3: Send a passing draft outside the jail in auto-send mode and hold a twice-failed rewrite

```gherkin
Given a company home connects a shared company mailbox configured in automatic send mode with draft review enabled
When a safe incoming email's draft passes review on the first or second assessment
Then a deterministic non-AI host step outside the jail sends that finalized draft through the company's mailbox while the jailed agent retains draft-only capability
But when the rewritten draft still fails the second review assessment
Then the host withholds automatic sending, leaves the draft in the mailbox, and notifies company staff with the unresolved review findings
```

### UC-IMA4: Fail closed when incoming mail is flagged unsafe or screening cannot complete

```gherkin
Given a company home connects a shared company mailbox for inbound mail answering
When an incoming email is flagged as manipulative by untrusted-text screening or screening cannot complete
Then no jailed responder turn starts, no draft is created, and no reply is sent
And company staff receive a manual-handling alert naming the mailbox and message metadata without reproducing untrusted body content
```

### UC-IMA5: Tailor email answering per company without affecting other companies or personal mailboxes

```gherkin
Given a company home publishes its own email answering doctrine, reply examples, and optional company procedure override extending the shared company answering procedure
When safe incoming mail arrives on that company's shared mailbox
Then the responder applies that company's knowledge baseline and procedure override while leaving other companies unchanged
And personal mailboxes outside the company's configured shared mailboxes are not ingested or answered
```

## Known caveats

- Once the deterministic host step sends a reply in `send` mode, the external
  email cannot be recalled. Companies start in `draft` mode by default and opt
  into `send` mode explicitly.
- Untrusted-text screening lowers prompt-injection risk rather than proving
  perfect detection; keeping the jailed responder restricted to public company
  knowledge and draft creation provides independent containment.
- Initial connector delivery targets Google Workspace Gmail behind the
  provider-neutral mailbox contract; Microsoft 365 mailbox support and
  folder-level filtering are deferred to follow-up work.
- Inbound mail answering is separate from deterministic platform transactional
  email (`project/instrukt/spec/feature/company/mail-delivery`) and from the
  public chat help-desk flow.

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/feature/company/mail-delivery](mail-delivery.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- [project/instrukt/spec/feature/runner/procedure-isolation](../runner/procedure-isolation.md)
- [project/instrukt/spec/feature/screening/untrusted-text-screening](../screening/untrusted-text-screening.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](../docs/progressive-retrieval.md)
