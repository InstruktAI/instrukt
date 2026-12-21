---
description: Isolated procedure execution — running stranger-facing procedures in per-procedure Docker containers inside the company guest using Pi over ordered per-company API-key providers, with a single guest-side command proxy enforcing the procedure's tool list, verified customer identity binding, call audit logging, guest-owned conversation and step history, live activity streaming, and API-key failure alerting.
visibility: internal
---
# Procedure Isolation — Spec

## What it is

A company can mark stranger-facing procedures (such as a public help desk or
an incoming-email responder) to run inside ephemeral per-turn isolated Docker
containers hosted within the company's Linux guest
(`project/instrukt/adr/0005-per-company-linux-guest-isolation`). Each jail
container holds **Pi** (`@earendil-works/pi-coding-agent`, MIT open-source
agent harness) and nothing of the company's files, knowledge, or secrets, and
is removed immediately when its turn completes.

The jailed agent has a single tool — the command proxy — with every built-in
shell, file, and search tool stripped. Every command the agent requests
crosses a shell-free boundary to the guest-side command proxy, which checks
the command against the procedure's front-matter allowlist (covering
`instrukt` CLI commands such as public documentation lookup and scoped MCP
service calls, plus any other explicitly declared guest CLI), binds the
verified customer's identity so agent arguments cannot impersonate another
person, executes the command on the company guest without shell interpolation,
records the call in a durable audit log, and emits the real tool call and
result onto a live activity stream for downstream channels.

Jailed execution uses **strictly API-key authentication** (no consumer or
team subscription OAuth inside the jail) over an ordered per-company list of
API-key providers and models (such as Google Gemini API, Anthropic API, OpenAI
API, and OpenRouter). When one configured API-key candidate encounters credit
exhaustion, rate limiting, authentication failure, or a provider outage, the
guest runner automatically fails over to the next configured API-key candidate
in order while keeping the visitor's conversation continuous.

The guest runner owns each jailed conversation's durable turn and step history
on the guest side inside the dedicated registered store `state/helpdesk.db`
(`project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db`;
containers never access any database), enabling seamless bounded continuity
across turns and provider failovers, tiered automatic retention pruning with
freelist erasure, atomic GDPR right-to-erasure and right-of-access commands by
company and email, full activity display on channel reloads, and
post-conversation observation outside the jail.

Procedures that do not declare jailed execution continue running through the
computer's configured general runtime (such as T3) with all configured
providers and subscriptions unchanged.

## Canonical fields

### Procedure declaration and validation

A procedure declares in its front matter that it runs in an isolated container
and enumerates the guest commands or tools the command proxy is permitted to
execute on its behalf (reusing the focused-role vocabulary where it fits).
Front-matter shape and structural validation belong to `docs`
(`project/instrukt/spec/feature/docs/snippet-validation`). Only a valid
jailed declaration admits a procedure to isolated execution; a malformed or
missing tool list refuses launch before any container starts.

### Container isolation and single-tool harness execution

- **Ephemeral per-turn container inside the company guest:** Isolation runs a
  fresh ephemeral Docker container per turn attempt
  (`docker run --rm -i --network none --read-only --tmpfs /tmp:rw,noexec,nosuid,size=64m --cap-drop ALL --security-opt no-new-privileges --pids-limit 128 --memory 512m --memory-swap 512m --init --log-driver none --label instrukt.jail=true`
  with zero host mounts) inside the company's Linux guest (never on the host
  box across companies and never shared across visitors or turns). Visitors
  share zero `/tmp`, PID namespace, memory ceiling, or container lifetime, and
  `--log-driver none` prevents framed stdio traffic from persisting in host
  Docker container logs.
- **Crash-orphan container reaper:** On runner startup and periodic
  maintenance, a lightweight reaper inspects containers matching
  `label=instrukt.jail=true` scoped to this home's label and removes any
  orphaned container left behind by an unexpected host or process crash (not
  matching an active in-flight turn within its deadline), plus any legacy
  pre-upgrade shared jail containers, without disturbing other homes or active
  turns.
- **Direct Pi harness in Docker (no T3 in jail):** Each jailed turn runs Pi
  directly inside the container with no background T3 server and no
  subscription login inside the jail. Non-jailed procedures continue using
  whatever runtime and providers are configured outside the jail.
- **Empty company surface:** The jail container mounts no company repository,
  no company secrets, no host filesystem, and no guest home directory. The
  only way out to the company guest is the command proxy.
- **Single proxy tool, zero built-in tools:** Every built-in file, search,
  shell, and code-execution tool in Pi is disabled at launch, exposing solely
  the single command-proxy tool. Invocations leave the container through a
  shell-free transport so shell expansions (such as `$(…)`) cannot evaluate
  inside the container to read environment variables or credentials.

### Ordered API-key failover and guest-owned conversation continuity

- **Ordered per-company API-key candidates:** Each company guest configures an
  ordered list of API-key provider/model candidates for jailed execution
  (covering any provider supported by Pi's built-in provider catalog, such as
  OpenRouter, Google Gemini, Anthropic, and OpenAI). On credit exhaustion,
  rate limiting, authentication failure, or provider error, the guest runner
  automatically fails over to the next configured candidate in order.
- **Guest-owned conversation and step history in `state/helpdesk.db`:**
  Because the guest runner receives each incoming message, runs each turn via
  ephemeral container invocation, mediates every tool call through the guest
  proxy, and receives each final reply, the guest runner persists each
  conversation's ordered turns (`helpdesk_turns`) and proxy tool-call steps
  (`helpdesk_steps`) inside the dedicated store `state/helpdesk.db` under
  `state/helpdesk.lock` (`PRAGMA secure_delete = ON`), without touching
  `state/instrukt.db` or granting containers database access. Deduplicated
  provider failure episodes (`jailed_failure_episodes`) stay in
  `state/instrukt.db` so episode opening remains atomic with
  `OperatorAttentionRequested` in `events`.
- **Bounded `(user, assistant)` history replay:** On each turn, the guest
  replays completed `(user, assistant)` pairs from `state/helpdesk.db` under a
  hard safety cap (at most the 50 most recent completed turns and 32 KiB UTF-8
  of replayed text, no LLM compaction) so long-running threads never blow model
  context limits or run up runaway token costs across turns and provider
  failovers.
- **Tiered automatic retention and freelist reclamation:** Periodic runner
  maintenance prunes `state/helpdesk.db` automatically using per-company
  `helpdesk.retention` windows from `company.yaml` (or shipped defaults when
  unset): raw tool-call audit payloads (`helpdesk_steps`, default `30d`, must
  not exceed conversation retention), inactive conversations and their turns
  (`helpdesk_conversations` / `helpdesk_turns`, default `90d` after last
  activity), and an independent configurable window for verified-channel links
  (`verified_links`, default `180d`). Whenever rows are deleted, a crash-safe
  reclaim marker ensures `VACUUM` and `PRAGMA wal_checkpoint(TRUNCATE)` run so
  erased personal data does not linger in SQLite freelist or WAL pages.
- **GDPR right-to-erasure, right-of-access, and operator hand-over CLI:**
  `instrukt helpdesk list --company <slug>` lists visitor channels from
  `state/helpdesk.db`. `instrukt helpdesk reply --company <slug> --channel
  <ref> --text <text|->` delivers a human reply back to the visitor's channel
  (falling back to the visitor's active verified email via `mail-delivery` only
  when zero pieces were delivered and the connector explicitly reported
  `ReplyWindowExpired` or `ChannelClosed`). `instrukt helpdesk resume --company
  <slug> --channel <ref>` explicitly resumes automated jailed handling for a
  handed-over verified channel.
  `instrukt helpdesk export --company <slug> --email <addr>` exports all
  matching conversations, turns, tool steps, verified channels, and daily usage
  from one consistent read-only snapshot transaction of `state/helpdesk.db`
  (trimmed case-insensitive email match).
  `instrukt helpdesk erase --company <slug> (--email <addr> | --channel <ref>)`
  atomically deletes all matching conversations (cascading to every turn and
  step in those conversations, including pre-verification turns) and associated
  help-desk records (channels, verification tokens, email throttles, daily
  usage, processed-message markers) in `state/helpdesk.db` without touching
  `state/instrukt.db`, immediately runs `VACUUM` + `PRAGMA wal_checkpoint(TRUNCATE)`
  so erased personal data is wiped from disk pages, and best-effort purges
  matching conversation subjects from local `INSTRUKT_JAILED_ACTIVITY`. All
  `instrukt helpdesk` commands are excluded from `state/activity.db`
  governed-action logging so visitor emails are not written into evaluation
  logs.

### Guest-side command proxy

- **Strict allowlist enforcement:** Before executing any request, the
  guest-side command proxy checks the requested command (including subcommand
  and target service/tool where applicable) against the active jailed
  procedure's declared tool list. Any unlisted command, disallowed subcommand,
  or malformed invocation is refused without execution.
- **Shell-free guest execution:** Allowed commands execute directly on the
  company guest with structured argument vectors, never through a command
  shell.
- **Public-only documentation retrieval:** When a jailed agent invokes
  documentation listing or retrieval through the proxy (such as
  `instrukt docs index` and `instrukt docs get`), the proxy executes the
  command under the jailed public-only access scope owned by `docs`
  (`project/instrukt/spec/feature/docs/progressive-retrieval`), returning
  strictly `public` snippets and suppressing local checkout paths regardless
  of what flags or snippet ids the jailed agent supplies.
- **Elevated company-authored tools (including `instrukt mcp`):** A company
  may author its own jailed procedure declaring additional guest commands for
  authenticated customers beyond base public documentation reads — primarily
  scoped `instrukt` CLI commands such as `instrukt mcp` calls against declared
  company services, or other explicitly allowlisted guest CLIs. For MCP calls,
  the guest command proxy enforces **two independent gates**: the exact
  `<server>/<tool>` pair must appear in the active procedure's `jail.tools`
  allowlist, AND the target `mcp.<server>` declaration in `company.yaml` must
  explicitly opt in with `allow_in_jail: true` (default `false`; contract in
  `project/instrukt/spec/feature/runner/mcp-access`). Any MCP server omitting
  `allow_in_jail` or setting `allow_in_jail: false` is refused before secret
  resolution or upstream contact and recorded as `refused` in the call audit
  log, preventing a jailed procedure from accidentally exposing internal staff
  or member MCP servers. Companies separate internal staff MCP entries
  (`mcp.<service>`, `allow_in_jail: false`) from dedicated read-only
  customer-facing help-desk entries (`mcp.<service>-helpdesk`,
  `allow_in_jail: true`). The proxy enforces every admitted call under the same
  shell-free, identity-bound, credential-scrubbed, and audited rules.

- **Deterministic help-desk hand-over tool (`cli: helpdesk-hand-over`):** A
  jailed procedure (including the shipped `company/procedure/public-help-desk`)
  may declare `- cli: helpdesk-hand-over` in `jail.tools`. The slug
  `helpdesk-hand-over` is reserved by the guest command proxy (cannot be
  overridden in `jailed_runtime.cli_tools`), executes in-process with zero
  subprocess, accepts only an optional short `reason`, is audited pre-execution
  in `helpdesk_steps`, and terminates automated execution for that turn so
  provider disconnects after hand-over cannot trigger failover or duplicate
  notifications.

<!-- planned:email-responder -->
- **Guest-bound email drafting and review verdict tools (`cli: email-draft`,
  `cli: email-review-verdict`):** Reserved built-in guest proxy tools for
  inbound email answering (`project/instrukt/spec/feature/company/inbound-mail-answering`).
  `cli: email-draft` accepts strictly `{"body": string}` (refusing and auditing
  any attempt to supply recipient, thread, mailbox, or send fields) and records
  the submitted body in `TurnOutcome` so the guest materializes one finalized
  draft through company MCP outside the jail; `cli: email-review-verdict`
  accepts strictly `{"verdict": "clear" | "findings", "findings": string[]}`
  with zero external writes. Inbound email receipts and sweep cursors live in
  registered `state/helpdesk.db` (`email_responder_messages`,
  `email_responder_cursors`, schema v4), participating in tiered retention
  pruning and GDPR `export`/`erase`.
<!-- /planned:email-responder -->

### Verified visitor and customer identity binding

When a jailed turn executes on behalf of a verified visitor (with or without a
matched company customer record) or an unauthenticated visitor, the guest-side
runner records the verified email and any matched customer identity for that
active turn in guest-owned state before the turn begins, checks it against the
conversation's bound email on every turn, and persists it across conversation,
turn, and step audit rows. The command proxy binds that recorded verified
identity to every proxied command invocation as trusted execution context.
Arguments supplied by the jailed agent cannot select, override, or impersonate
another person; an invocation attempting to supply a conflicting customer
selector is refused.

### Call audit log and live activity stream

- **Audit log:** Every proxied request — allowed or refused — is recorded on
  the guest with its timestamp, company, procedure, conversation/session
  reference, bound verified customer identity (when present), requested tool
  and arguments, decision (allowed or refused), and outcome status, keeping
  credentials and secrets out of the log (`sdlc/policy/security-awareness`).
- **Live activity stream:** During a running turn, the guest emits live
  conversation activity events covering turn working status, each real proxy
  tool call as it starts and completes with its result, and incremental
  streamed assistant output. Raw internal model reasoning/thought summaries
  never enter this stream.

### Per-guest API-key management and failure alerting

- **Per-guest isolated API keys and no-training defaults:** Each company guest stores its jailed
  provider API keys in owner-only local secrets (never committed to git, never
  baked into container images, never placed inside the jail container — raw
  keys remain strictly in the guest-side Provider Gateway — and never shared
  across sibling companies' guests under ADR 0005). Subscription OAuth logins
  are never used inside the jail, so jailed traffic cannot trigger
  refresh-token invalidation or subscription enforcement against a company's
  internal agents. For OpenRouter candidates, the guest Provider Gateway
  unconditionally enforces `provider.data_collection: "deny"` on every request;
  for Google Gemini API keys, `company/procedure/hosting` requires a Paid
  billing-enabled Google Cloud project.
- **Auth-failure and exhaustion alerting:** When a configured API key fails
  authentication or every configured candidate in a company's jailed list is
  exhausted/unavailable, the runner raises a deduplicated operator alert
  through the existing anomaly-notification contract
  (`project/instrukt/spec/feature/runner/anomaly-notification`), naming the
  affected provider/candidate and repair door without disclosing any API key
  value.
- **Single-place key replacement:** Replacing an API key in the guest's secret
  store restores that provider on subsequent turns without rebuilding
  container images or reconfiguring individual procedures.

## Use cases

### UC-IP1: A visitor's request runs inside an ephemeral per-turn jail with only the procedure's allowed tools

```gherkin
Given a company guest holds a valid jailed procedure declaring documentation listing and retrieval as its allowed tools
And the company guest has a valid API-key provider candidate configured for jailed execution
When a visitor sends a message routed to that jailed procedure
Then the turn runs inside a fresh ephemeral Docker container (`--rm`, `--network none`, `--read-only`, `--cap-drop ALL`, `--log-driver none`, `label=instrukt.jail=true`, zero mounts) on the company guest using Pi directly with all built-in tools disabled and only the command-proxy tool available
And when the jailed agent requests an allowed documentation command through the proxy, the guest proxy executes it without a shell, logs the call in `state/helpdesk.db`, and returns the output
And a second visitor routed to the same jailed procedure runs in a distinct ephemeral container sharing zero `/tmp`, PID namespace, memory ceiling, or container lifetime
```

### UC-IP2: An unlisted command or shell-expansion attempt from a jailed agent is refused and logged

```gherkin
Given a company guest is running a jailed procedure whose allowed tools cover only public documentation lookup
When the jailed agent requests a command outside the procedure's declared allowlist or passes shell-expansion syntax attempting to read container environment variables or credentials
Then the command executes neither inside the container nor on the company guest
And the guest proxy refuses the unlisted command without running a shell and records the refusal in the call audit log
And no container environment secrets or credentials are disclosed in the response
```

### UC-IP3: A verified customer's identity is bound by the proxy and cannot be overridden by jailed arguments

```gherkin
Given a company guest is running a jailed procedure for an authenticated customer whose verified identity is bound to the active turn
When the jailed agent invokes an allowed customer-scoped tool through the command proxy, including with arguments naming a different customer
Then the guest proxy supplies the turn's bound verified customer identity to the tool from guest-owned state
And refuses any argument attempting to override or select another customer's identity
And records the bound customer identity and decision in the call audit log
```

### UC-IP4: A company grants elevated tools to authenticated customers through its own jailed procedure

```gherkin
Given a company administrator authors a jailed procedure in the company's own documentation declaring an additional guest tool (such as a scoped MCP service call) for authenticated customers alongside base documentation lookup
When an authenticated customer's turn runs under that company-authored procedure
Then the guest command proxy allows the additional tool declared by that procedure under the customer's bound identity while continuing to refuse tools not declared by that procedure
And a separate jailed procedure that does not declare the elevated tool remains unable to invoke it
```

### UC-IP5: A visitor's channel observes live proxy tool calls, results, and streamed output without internal model thoughts

```gherkin
Given a visitor's conversation is active against a jailed procedure on a company guest
And a channel consumer subscribes to that conversation's live activity stream
When the jailed agent runs a turn and invokes allowed tools through the command proxy
Then the activity stream emits turn working status, each real proxy tool call as it starts and completes with its result, and streamed assistant output
And emits no raw internal model reasoning summaries or guest credentials
And the guest persists the conversation's user messages, proxy tool-call steps, and assistant replies so later reloads and post-conversation observers see the complete trail
```

### UC-IP6: An operator manages per-guest API keys for jailed execution and is alerted on authentication failure or exhaustion

```gherkin
Given a company guest holds per-guest API keys for its configured jailed provider candidates with operator notifications enabled
When a configured API key fails authentication or all configured jailed candidates become unavailable
Then the operator receives one deduplicated anomaly alert identifying the affected provider or exhausted candidate list and how to update the secret, without disclosing any key value
And when the operator replaces the API key in the guest's local secrets
Then subsequent jailed turns using that provider succeed immediately without rebuilding the jail container image and without affecting non-jailed runtime sessions
```

### UC-IP7: Jailed turns fail over across ordered API-key providers without losing conversation continuity

```gherkin
Given a company guest configures an ordered list of API-key provider and model candidates for jailed execution
And a visitor has already completed earlier turns of a jailed conversation
When the active API-key candidate encounters credit exhaustion, rate limiting, authentication failure, or a provider error on the next turn
Then the guest runner automatically fails over to the next configured API-key candidate in order
And the visitor experiences one continuous conversation backed by the guest-stored history while enforcing the identical command proxy, allowlist, visibility, identity binding, audit log, and live activity stream
```

### UC-IP8: Help-desk history replay stays bounded, automatic retention prunes and reclaims pages, GDPR erase/export work on `state/helpdesk.db`, and orphaned jail containers are reaped

```gherkin
Given a company guest stores stranger-facing help-desk conversations, turns, and audited tool steps in `state/helpdesk.db`
And a conversation has accumulated more than the replayed history cap of completed turns
When a new turn executes for that conversation
Then only the bounded recent `(user, assistant)` pairs within the turn and byte caps are replayed into the ephemeral jail container without LLM compaction
When periodic runner maintenance runs after tool-step and conversation retention windows expire
Then expired `helpdesk_steps` and inactive `helpdesk_conversations` (with their turns) are deleted and reclaimed via `VACUUM` and WAL truncation without touching `state/instrukt.db`
When an operator runs `instrukt helpdesk export` and `instrukt helpdesk erase` for a company and email address
Then export returns all matching conversations, turns, and steps from `state/helpdesk.db`
And erase atomically removes every matching conversation, turn, and step from `state/helpdesk.db` with zero erased personal bytes lingering in database or WAL pages while leaving `state/instrukt.db` untouched
And when an orphaned `label=instrukt.jail=true` container remains after a crash past its deadline without an active in-flight turn
Then the startup and periodic safety reaper removes the orphaned container while leaving active in-flight turns untouched
```

### UC-IP9: Jailed MCP calls require explicit `allow_in_jail: true` opt-in in `company.yaml`

```gherkin
Given a company home declares an internal MCP server with `allow_in_jail` omitted, another internal MCP server with `allow_in_jail: false`, and a dedicated read-only help-desk MCP server with `allow_in_jail: true`
And a company-authored jailed procedure lists tools on all three servers in its `jail.tools` front matter
When a jailed turn invokes tools on each server through the guest command proxy
Then invocations targeting the server with `allow_in_jail` omitted and the server with `allow_in_jail: false` are refused before secret resolution or upstream MCP contact and recorded as refused in the call audit log
And invocations targeting the server with `allow_in_jail: true` execute through the proxy with guest-bound `_verified_customer_*` identity and scrubbed credentials
```

## Known caveats

- Jailed execution uses Pi with API keys only (never consumer or team
  subscription OAuth), avoiding subscription ToS conflicts, refresh-token
  invalidation, and headless OAuth keyring complexity. Non-jailed procedures
  outside the jail continue using whatever runtime and subscriptions are
  configured.
- Spending bounds on API-key usage are enforced at the provider key level
  (such as OpenRouter or provider console spend caps) alongside downstream
  per-person caps in `help-desk-flow`; this layer enforces no separate
  billing ledger.
- Stranger admission, the email verification wall, per-person message caps,
  and human hand-over belong to the help-desk flow rather than this isolation
  layer.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/adr/0005-per-company-linux-guest-isolation](../../../adr/0005-per-company-linux-guest-isolation.md)
- [project/instrukt/design/architecture/company-hosting](../../../design/architecture/company-hosting.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](../docs/progressive-retrieval.md)
- [project/instrukt/spec/feature/docs/snippet-validation](../docs/snippet-validation.md)
- [project/instrukt/spec/feature/runner/anomaly-notification](anomaly-notification.md)
- [project/instrukt/spec/feature/runner/mcp-access](mcp-access.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
- [project/instrukt/spec/feature/configuration/agent-selection](../configuration/agent-selection.md)
- [project/instrukt/adr/0013-registered-sqlite-stores-and-helpdesk-db](../../../adr/0013-registered-sqlite-stores-and-helpdesk-db.md)
