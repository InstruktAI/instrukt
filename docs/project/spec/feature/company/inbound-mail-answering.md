---
description: Jailed inbound company mail answering — screening incoming company mailbox messages, drafting replies from company knowledge and commercial rules with a bounded review loop, and switching independently between draft-only and automatic sending outside the jail.
delivered_by: [email-responder]
---

# Inbound Mail Answering — Spec

## What it is

Inbound mail answering lets a company handle incoming messages on its
configured company mailboxes through a standing jailed agent that prepares
replies from the company's own knowledge, style examples, and commercial
guidance. Personal mailboxes are out of scope, and instrukt operates no inbound
mail server of its own: it connects to mailboxes the company already uses
(such as Google Workspace or Microsoft 365) behind a provider-neutral inbound
mailbox contract.

Every incoming message passes the platform's stateless untrusted-text screening
(`project/instrukt/spec/feature/screening/untrusted-text-screening`) before the
jailed agent reads it. Screened messages enter isolated execution under
`project/instrukt/spec/feature/runner/procedure-isolation`.

Inside the jail, the authoring agent holds only minimal tools: public company
knowledge lookup (`project/instrukt/spec/feature/docs/progressive-retrieval`)
and creating or updating a reply draft in the originating mailbox thread. The
jailed agent never holds email-sending capability in any mode. A bounded review
pass checks each drafted reply against the company's requirements, rules,
policies, and commercial guidance (sender mood, upsell fit, and whether this is
the right moment to ask the sender for something else): at most one review
assessment, one rewrite by the author when findings exist, and one second
assessment to confirm whether the rewrite resolved them.

Whether a reply is sent automatically or kept as a draft is controlled by an
independent hard delivery switch on the company's mailbox configuration
(`project/instrukt/spec/feature/configuration/company-homes`). Sending does not
depend on the review, and in automatic send mode sending is performed outside
the jailed agent so the jailed agent remains strictly limited to creating
drafts.

## Canonical fields

### Company-mailbox intake and provider-neutral boundary

- **Companies only:** Inbound mail answering operates exclusively on configured
  company mailboxes declared in a company home's committed settings
  (`project/instrukt/spec/feature/configuration/company-homes`). Personal
  mailboxes are out of scope.
- **No self-hosted mail server:** Incoming mail is ingested from the company's
  existing mailbox provider through a provider-neutral inbound-mailbox
  connector contract (supporting existing enterprise mailbox providers such as
  Google Workspace and Microsoft 365 without operating an inbound mail server).
  Folder-level connector filtering is not required.
- **Deduplication and thread placement:** Each incoming message is processed at
  most once for its mailbox and provider message identity, and any drafted
  reply is attached to the originating email thread in that same company
  mailbox so staff find it where they already work.
- **Outside-call metering:** Provider mailbox reads, draft writes, and external
  sends are counted as charged outside-service calls under the company's scope
  (`project/instrukt/design/architecture/outside-gate`).

### Pre-jail screening

- **Mandatory screening gate:** Every admitted incoming email passes through
  `project/instrukt/spec/feature/screening/untrusted-text-screening` before the
  jailed responder reads it.
- **Unsafe mail containment:** An incoming email flagged as unsafe by screening
  does not enter jailed execution, produces no draft, and is not sent.

### Jailed authoring, company knowledge baseline, and draft-only boundary

- **Jailed execution:** Authoring runs inside the company guest's procedure
  jail (`project/instrukt/spec/feature/runner/procedure-isolation`) with
  minimal declared tools: public knowledge retrieval
  (`project/instrukt/spec/feature/docs/progressive-retrieval`) and creating or
  updating a reply draft in the originating mailbox thread.
- **Draft-only invariant:** In both drafting and automatic-sending modes, the
  jailed authoring agent and any jailed reviewing agent hold zero email-sending
  capability. All the agent itself may do with email is create drafts.
- **Company knowledge baseline and commercial rules:** The shared company
  domain ships a default answering procedure available to every company without
  creating a separate email domain. The procedure always takes the company's
  dedicated email answering doctrine and example replies section from company
  knowledge as its baseline, looks up examples relevant to the incoming email,
  and applies the company's written rules — including commercial rules covering
  sender mood assessment, upsell fit, and whether this is the right moment to
  ask the sender for something else.
- **Per-company extension:** A company tailors behavior by authoring its email
  answering doctrine and reply examples in its company knowledge repository and
  optionally pointing its committed configuration at a company-owned procedure
  override that extends the shared company answering procedure
  (`project/instrukt/spec/feature/configuration/company-homes`).

### Bounded review loop

- **Isolated reviewer role:** When review runs on a drafted reply, a separate
  reviewer evaluates the draft against the same company requirements, rules,
  policies, style baseline, and commercial criteria (sender mood, upsell fit,
  and follow-up asks) without holding email-sending capability.
- **Strict two-pass bound:**
  1. **First assessment:** Reviewer evaluates the initial draft. If no findings
     arise, review finishes immediately.
  2. **Single rewrite:** If the first assessment produces findings, the
     authoring agent rewrites the draft once against those findings.
  3. **Second assessment:** Reviewer evaluates the rewritten draft once more to
     assess whether the fix worked. No further rewrite or review round runs
     after this second assessment.

### Independent delivery switch

- **Hard switch independent of review:** Each configured company mailbox
  declares a hard delivery switch between drafting only and automatic sending.
  Whether a reply is sent does not depend on the review.
- **Out-of-jail sending:** In automatic-sending mode, a deterministic non-AI
  host step outside the jail performs the actual send so the jailed agent
  remains restricted strictly to creating drafts in both modes.

## Use cases

### UC-IMA1: Draft a reply to a safe incoming company email from company knowledge

```gherkin
Given a company home connects a company mailbox configured for drafting only with its email answering doctrine and standard reply examples in company knowledge
When a safe incoming email arrives on that company mailbox
Then the message passes untrusted-text screening before isolated execution starts
And the jailed responder prepares a reply drawing on the company's email answering baseline, relevant examples, and commercial guidance using only knowledge lookup and draft creation
And the reply is saved as a draft in the originating mailbox thread without being sent
```

### UC-IMA2: Bound draft review to one assessment, one rewrite, and one re-check

```gherkin
Given a company home connects a company mailbox with draft review active
When an incoming safe email produces an initial draft that violates a company rule or commercial guideline
Then a separate reviewer records findings against that draft
And the authoring responder rewrites the draft once to address the findings
And the reviewer evaluates the rewritten draft once more and stops with no further rewrite or review round
```

### UC-IMA3: Switch between drafting only and automatic sending independently of review without granting the jailed agent send capability

```gherkin
Given a company home connects a company mailbox configured for automatic sending
When a safe incoming email produces a finalized draft reply
Then the jailed agent creates the draft using draft-only capability and never sends email itself
And a deterministic non-AI step outside the jail sends the reply according to the mailbox's hard delivery switch independently of review
```

### UC-IMA4: Keep unsafe incoming mail out of the jailed responder

```gherkin
Given a company home connects a company mailbox for inbound mail answering
When an incoming email is flagged as manipulative by untrusted-text screening
Then no jailed responder turn starts, no draft is created, and no reply is sent
```

### UC-IMA5: Tailor email answering per company without affecting other companies or personal mailboxes

```gherkin
Given a company home publishes its own email answering doctrine, reply examples, and optional company procedure override extending the shared company answering procedure
When safe incoming mail arrives on that company's configured mailbox
Then the responder applies that company's knowledge baseline and procedure override while leaving other companies unchanged
And personal mailboxes remain outside the capability
```

## Known caveats

- Once the deterministic host step sends a reply in automatic-sending mode,
  the external email cannot be recalled.
- Untrusted-text screening lowers prompt-injection risk rather than proving
  perfect detection; keeping the jailed responder restricted to public company
  knowledge and draft creation provides independent containment.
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
