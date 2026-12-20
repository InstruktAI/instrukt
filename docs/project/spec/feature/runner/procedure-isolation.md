---
description: Isolated procedure execution — running stranger-facing procedures in per-procedure Docker containers inside the company guest with two-tier agent-harness failover (Tier 1 subscriptions, Tier 2 OpenCode API-key fallback), a single guest-side command proxy enforcing the procedure's tool list, verified customer identity binding, call audit logging, guest-owned conversation and step history, live tool-activity streaming, and central credential lifecycle alerting.
visibility: internal
delivered_by:
  - jailed-runtime
---
# Procedure Isolation — Spec

## What it is

A company can mark stranger-facing procedures (such as a public help desk or
an incoming-email responder) to run inside isolated Docker containers hosted
within the company's Linux guest
(`project/instrukt/adr/0005-per-company-linux-guest-isolation`). Each jail
container holds only the selected agent harness and nothing of the company's
files, knowledge, or secrets. Every jailed agent has a single tool — the
command proxy — and no shell or file-reading tools of its own. Every command
the agent requests crosses a shell-free boundary to the guest-side command
proxy, which checks the command against the procedure's front-matter allowlist
(covering `instrukt` CLI commands such as public documentation lookup and
scoped MCP service calls, plus any other explicitly declared guest CLI), binds
the verified customer's identity so agent arguments cannot impersonate another
person, executes the command on the company guest without shell interpolation,
records the call in a durable audit log, and emits the real tool call and
result onto a live activity stream for downstream channels.

Jailed execution uses a two-tier ordered failover ladder of real agent
harnesses inside Docker so customer-facing procedures stay responsive when a
subscription quota runs dry:

1. **Tier 1 (Subscription quota):** Ordered configured subscription harnesses
   — **Claude Code** and **Antigravity** — tried in configured order until
   subscription quota is exhausted or unavailable.
2. **Tier 2 (Pay-as-you-go API-key fallback):** An independent ordered list of
   cheap API-key providers/models (such as OpenRouter) executed through
   **OpenCode** inside Docker, tried in configured order only after Tier-1
   subscription harnesses are exhausted or unavailable, failing over across
   configured Tier-2 entries on API-key quota, credit, rate-limit, or provider
   errors.

The guest runner owns each jailed conversation's durable turn and step history
on the guest side (containers never access the database), enabling seamless
failover across harnesses and container restarts, full activity display on
channel reloads, and post-conversation observation outside the jail.

Procedures that do not declare jailed execution continue running through the
computer's configured general runtime (such as T3) with all configured
providers unchanged.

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

- **Per-procedure confinement inside the company guest:** Isolation runs
  inside Docker containers hosted within the company's Linux guest (never on
  the host box across companies and never one container per visitor). Because
  jailed agents have no file-reading tools and no shell, conversations sharing
  a procedure's container cannot read each other's conversation state.
- **Real agent harnesses directly in Docker (no T3 in jail):** Each jailed
  turn runs one of the supported agent harnesses directly inside the container
  with no T3 server inside the jail:
  - Tier 1 subscription harnesses: **Claude Code** and **Antigravity**;
  - Tier 2 pay-as-you-go API-key fallback harness: **OpenCode** (open-source,
    no OpenCode subscription required, supporting OpenRouter and other
    API-key providers).
  Non-jailed procedures continue using whatever runtime and providers are
  configured outside the jail.
- **Empty company surface:** Jail containers mount no company repository, no
  company secrets, no host filesystem, and no guest home directory. The only
  way out to the company guest is the command proxy.
- **Single proxy tool, zero shell:** Every built-in file, search, web, and
  shell tool of the running harness is disabled or denied. The jailed agent
  sees solely the command-proxy tool. Invocations leave the container through
  a shell-free transport so shell expansions (such as `$(…)`) cannot evaluate
  inside the container to read environment variables or credentials.

### Two-tier ordered failover and guest-owned conversation continuity

- **Ordered Tier-1 → Tier-2 failover:** Each jailed procedure resolves an
  ordered list of Tier-1 subscription candidates (across Claude Code and
  Antigravity) followed by an independent ordered list of Tier-2 pay-as-you-go
  API-key candidates (through OpenCode). On quota exhaustion, rate limiting,
  authentication failure, or provider error, the guest runner fails over to
  the next eligible Tier-1 subscription candidate; only once all Tier-1
  subscription candidates are unavailable does it fail over through the
  configured Tier-2 API-key candidates in order.
- **Guest-owned conversation and step history:** Because the guest runner
  receives each incoming message, runs each turn via container invocation,
  mediates every tool call through the guest proxy, and receives each final
  reply, the guest runner persists each jailed conversation's ordered turns
  and proxy tool-call steps on the guest side without granting containers
  database access.
- **Seamless resumption and cross-harness handoff:** Consecutive turns on the
  same harness resume that harness's native session when available. Whenever a
  turn switches harnesses (between Claude Code, Antigravity, and OpenCode) or
  starts after a container recreation, the guest runner supplies the stored
  conversation history so the visitor experiences one continuous conversation.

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
  company services, or other explicitly allowlisted guest CLIs. The proxy
  enforces each procedure's declared list under the same shell-free,
  identity-bound, and audited rules.

### Verified customer identity binding

When a jailed turn executes on behalf of a verified customer (or an
unauthenticated visitor), the guest-side runner records the verified customer
identity for that active turn in guest-owned state before the turn begins.
The command proxy binds that recorded verified identity to every proxied
command invocation as trusted execution context. Arguments supplied by the
jailed agent cannot select, override, or impersonate another customer; an
invocation attempting to supply a conflicting customer selector is refused.

### Call audit log and live activity stream

- **Audit log:** Every proxied request — allowed or refused — is recorded on
  the guest with its timestamp, company, procedure, conversation/session
  reference, bound verified customer identity (when present), requested tool
  and arguments, decision (allowed or refused), and outcome status, keeping
  credentials and secrets out of the log (`sdlc/policy/security-awareness`).
- **Live activity stream:** During a running turn, the guest emits live
  conversation activity events covering turn working status, each real proxy
  tool call as it starts and completes with its result, and incremental
  streamed assistant output — identically across Claude Code, Antigravity, and
  OpenCode. Raw internal model reasoning/thought summaries never enter this
  stream.

### Central credential management and alerting

- **Per-guest isolated credentials:** Each company guest manages its own
  jailed-harness credentials locally in owner-only storage (never shared
  across sibling companies' guests under ADR 0005):
  - Claude Code: one central long-lived subscription token (`claude setup-token`)
    stored in owner-only secrets and supplied centrally without triggering
    rotating-token invalidation of host/guest sessions;
  - Antigravity: a non-rotating Google OAuth subscription session seeded once
    into a per-guest headless keyring volume (never hardcoding undocumented
    internal keyring formats);
  - OpenCode Tier-2 API keys: provider API keys (such as OpenRouter) stored in
    owner-only local secrets and supplied only to Tier-2 fallback invocations.
- **Pre-expiry and auth-failure alerting:** The runner tracks configured token
  expiry windows alongside live authentication failures across jailed
  harnesses. When a credential approaches expiry or fails authentication, the
  runner raises a deduplicated operator alert through the existing
  anomaly-notification contract
  (`project/instrukt/spec/feature/runner/anomaly-notification`), naming the
  affected harness/provider, condition, and renewal door without disclosing
  any credential value.
- **Single-place renewal:** Replacing a central token or API key in the
  guest's secret store (or re-seeding the headless keyring volume) restores
  that harness on subsequent turns without rebuilding container images or
  reconfiguring individual procedures.

## Use cases

### UC-IP1: A visitor's request runs inside a per-procedure jail with only the procedure's allowed tools

```gherkin
Given a company guest holds a valid jailed procedure declaring documentation listing and retrieval as its allowed tools
And the company guest has a valid Tier-1 subscription harness configured
When a visitor sends a message routed to that jailed procedure
Then the turn runs inside that procedure's isolated Docker container on the company guest using the configured agent harness directly with no company files mounted and only the command-proxy tool available
And when the jailed agent requests an allowed documentation command through the proxy, the guest proxy executes it without a shell, logs the call, and returns the output
And a second visitor routed to the same jailed procedure reuses that procedure's container without being able to read the first visitor's conversation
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

### UC-IP6: An operator manages central jailed-harness credentials and is alerted before expiry or on auth failure

```gherkin
Given a company guest holds centrally configured jailed-harness credentials (including a Claude Code long-lived token with a recorded expiry window) with operator notifications enabled
When a credential enters its pre-expiry warning window or a jailed harness run fails authentication
Then the operator receives one deduplicated anomaly alert identifying the affected harness, approaching expiry or authentication failure, and how to renew the credential, without disclosing any secret value
And when the operator replaces the central credential
Then subsequent jailed turns on that harness succeed immediately without rebuilding container images and without affecting non-jailed runtime sessions
```

### UC-IP7: Jailed turns fail over across Tier-1 subscription harnesses and then Tier-2 OpenCode API-key candidates without losing conversation context

```gherkin
Given a company guest configures ordered Tier-1 subscription candidates (Claude Code and Antigravity) followed by an independent ordered list of Tier-2 pay-as-you-go API-key candidates through OpenCode
And a visitor has already completed earlier turns of a jailed conversation on the first Tier-1 subscription harness
When the first Tier-1 subscription harness hits quota exhaustion or returns a provider error on the next turn
Then the guest runner automatically fails over to the next configured Tier-1 subscription harness and supplies the guest-stored conversation history so the conversation continues seamlessly
When all configured Tier-1 subscription harnesses are exhausted or unavailable
Then the guest runner fails over to the configured Tier-2 OpenCode API-key candidates in order, failing over to the next Tier-2 candidate on API-key quota, credit, rate-limit, or provider errors, while enforcing the exact same single command proxy, allowlist, visibility, identity binding, audit log, and live activity stream
```

## Known caveats

- Tier-1 subscription harnesses inside the jail are Claude Code and Antigravity;
  Codex is excluded from Tier-1 container subscriptions because its rotating
  OAuth refresh tokens risk invalidating the host/guest subscription.
  Non-jailed procedures outside the jail continue using whatever runtime and
  providers are configured.
- Claude Code's `setup-token` credential is a static long-lived OAuth token
  without an unattended programmatic refresh endpoint, and official Claude Code
  documentation documents revocation only as signing out everywhere or admin
  access removal on that account. Antigravity's subscription OAuth in Docker
  relies on a one-time `agy login --no-browser` headless keyring volume rather
  than a standalone environment-variable token.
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
