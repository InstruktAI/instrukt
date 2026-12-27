---
description: Keep every durable repository surface free of environment-derived operational state, secrets and what a person said in conversation, and keep public or shared surfaces free of PII, customer identity, and live external identifiers from the first write.
visibility: local
---

# Public Surface Privacy — Policy

## Rules

- **Keep every durable repository surface free of secrets and operational state.**
  Every durable surface of a repository — committed files (code, documentation,
  comments, examples, tests, fixtures, snapshots, configuration samples,
  artifacts, and generated-looking files), CI logs, job summaries and uploaded
  artifacts, git commit subjects and bodies,
  effective git author and committer identities, pull requests, review reports
  and comments, bug reports, and todo records (slugs, titles, inputs,
  observations, and revisions) — carries no secrets, credentials, tokens,
  cookies, or environment-derived operational identity: concrete computer or
  host names, OS usernames, internal or private overlay addresses, absolute
  machine-local paths, session or transcript exports, debug dumps, or private
  topology. Use semantic placeholders such as `<computer>`, `<user>`, `<host>`,
  and `<project-path>`, and direct operational readers to runtime discovery
  rather than copying current values.
- **Match the destination's authorized audience.**
  On any public repository, public issue tracker, or cross-customer shared
  repository, exclude PII, customer or client identities (real company names,
  slugs, domains, tenant URLs, people's names, personal or customer email
  addresses, phone numbers), and live external service identifiers (workspace,
  channel, DM, user, or folder IDs). Use synthetic identities and neutral
  placeholders in examples, tests, fixtures, snapshots, and documentation.
  Legitimate public project identities, public upstream references, bot or
  platform attribution, and required provenance remain permitted.
- **Judge a reference by what it reveals and what it grants.**
  An opaque reference is safe to publish only when it resolves for readers
  who already have access and reveals nothing private to anyone else. For
  example, a conversation link can take an authorized reader to the discussion
  while showing everyone else only a generic invitation to open the app.
  Check both the address itself and what following it reveals. A reference
  that describes private infrastructure or lets a reader locate, reach or map
  it stays private, even behind a sign-in screen. Encoding an excluded value
  does not make it safe. All exclusions above still apply.
- **Keep company-restricted facts inside their own private boundary.**
  A company's restricted private home may retain that company's own authorized
  business facts and member contacts under its governing authority while still
  excluding secrets, private platform topology, and machine-local operational
  state. Never copy company-private facts into a public or cross-customer
  shared repository or tracker.
- **Leave what a person said in the conversation.**
  A durable repository surface states what was decided: the outcome and its
  constraints in the writer's own words, with a reference to the conversation
  that an authorized reader can open. It never reproduces what a person said
  in a conversation, as a quotation, an excerpt or words attributed to them,
  on a public or a private surface and whatever the statement says. Text the
  person wrote or approved as the work itself, such as the wording of a
  product or a document, is the work's content and stays. A record kept on
  the computer that is never reflected to a repository or tracker is not such
  a surface.
- **Protect the first write.**
  Git history, pushed branches, pull-request refs, and reflected issue or
  artifact revisions retain earlier versions even after a later cleanup.
  Before every commit (reviewed or exempt), verify staged files, the commit
  subject and body, and both effective git identities (author and committer);
  if a configured git identity exposes a private hostname or address, route
  configuration correction to its owner before committing. Before filing or
  amending any bug report, todo, issue, pull request, or review comment, verify
  the slug, title, description, observations, and body against the destination
  audience.
- **Keep raw private observations in authorized private sources.**
  When filing a defect or writing a review report on a public or shared
  surface, state the observed behavior, expected contract, relevant conditions,
  and uncertainty in publishable words, citing a non-disclosing address an
  authorized investigator can resolve when one exists — never raw private log
  excerpts, unredacted transcripts, or reproduced leaked values. When no safe
  publishable address exists for an occurrence, retain the raw observation in
  its private source and route it to the governing session rather than
  disclosing private material on a public tracker.
- **Protect the response itself.** Where details would materially enable
  abuse of a released or deployed system or direct readers to a live leak,
  keep those details private. Apply this to findings, leads and proposed
  fixes from their first write. Use a safe reference an authorized reader
  can resolve. If even a reference would expose the harm, return the matter
  privately to the governing session before publication. Ordinary review
  of an unshipped change continues within the same privacy rules.

## Rationale

- Git history, remote pull-request refs, and public issue or artifact revision
  histories make disclosure hard to reverse once written; keeping the first
  write clean prevents exposure that a follow-up edit cannot erase.
- Customer identities, PII, and live workspace or channel IDs on public
  product repositories breach customer trust and fail external security
  scrutiny even when no credential is exposed.
- Runtime identity belongs to the live discovery surface; copying hostnames,
  paths, or topology into durable repository content leaks private
  infrastructure and produces stale guidance.
- A person speaks in a conversation to the agent in front of them, often
  thinking aloud. On a repository or tracker their words reach readers they
  did not address and stay in its history. Later work needs the decision, and
  the conversation remains where an authorized reader checks it.
- A report can broaden exposure even when it quotes no private value.
- Semantic judgment over meaning and context catches real disclosures across
  prose, fixtures, commit messages, and issue text without the drift or blind
  spots of keyword scanners.

## Scope

All agents, all projects, all repositories, and every durable repository or
tracker write on computers that adopt the system instructions.

## Enforcement

- Authors apply this policy before every commit, push, filing, or review write.
- Independent build, commit, and pull-request reviews judge every changed text
  surface, every introduced commit message, and both effective git identities
  semantically over meaning and context — never with regex, keyword, denylist,
  or other prose scanners; credential secret scanners remain a separate
  mechanical control.
- Any violation in a diff, commit message, commit identity, review report, or
  public record is a Critical finding. Identify the location and disclosed
  category without reproducing the private value. Where the location itself
  is sensitive, give it through the protected evidence route above.

## Exceptions

None.
