---
description: Isolated procedure execution — running stranger-facing procedures in a per-procedure Docker container inside the company guest with a guest-side command proxy enforcing the procedure's tool list, binding verified customer identity, logging calls, streaming tool activity, and managing the central Claude Code token.
visibility: internal
delivered_by:
  - jailed-runtime
---
# Procedure Isolation — Spec

## What it is

A company can mark stranger-facing procedures (such as a public help desk or
an incoming-email responder) to run inside an isolated container hosted within
the company's Linux guest
(`project/instrukt/adr/0005-per-company-linux-guest-isolation`). The container
holds Claude Code and nothing of the company's files, knowledge, or secrets.
The jailed agent has a single tool — the command proxy — and no shell or
file-reading tools of its own. Every command the agent requests crosses a
shell-free boundary to the guest-side command proxy, which checks the command
against the procedure's front-matter allowlist, binds the verified customer's
identity so agent arguments cannot impersonate another person, executes the
command on the company guest without shell interpolation, records the call in
a durable audit log, and emits the real tool call and result onto an activity
stream for downstream channels.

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

### Container isolation and single-tool execution

- **Per-procedure container inside the company guest:** Isolation runs one
  Docker container per jailed procedure inside the company's Linux guest
  (never on the host box across companies and never one container per
  visitor). Because the jailed agent has no file-reading tools and no shell,
  conversations sharing a procedure's container cannot read each other's
  conversation state.
- **Direct Claude Code execution:** Claude Code runs directly inside the jail
  container per turn (resuming each conversation's session) with no T3 server
  inside the container. Only Claude Code is supported inside the jail;
  non-jailed procedures continue using whatever runtime and providers are
  configured outside the jail.
- **Empty company surface:** The container mounts no company repository, no
  company secrets, no host filesystem, and no guest home directory. Its only
  way to reach the guest is the command proxy.
- **Single proxy tool, zero shell:** Every built-in file, search, web, and
  shell tool inside Claude Code is disabled. The jailed agent sees solely the
  command-proxy tool. Invocations leave the container through a shell-free
  transport so shell expansions (such as `$(…)`) cannot evaluate inside the
  container to read environment variables or credentials.

### Guest-side command proxy

- **Strict allowlist enforcement:** Before executing any request, the
  guest-side command proxy checks the requested command against the active
  jailed procedure's declared tool list. Any unlisted command, disallowed
  subcommand, or malformed invocation is refused without execution.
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
- **Elevated company-authored tools:** A company may author its own jailed
  procedure declaring additional guest tools for authenticated customers
  (beyond base public documentation reads). The proxy enforces that
  procedure's declared list under the same shell-free, identity-bound, and
  audited rules.

### Verified customer identity binding

When a jailed turn executes on behalf of a verified customer (or an
unauthenticated visitor), the guest-side runner records the verified customer
identity for that active turn in guest-owned state before the turn begins.
The command proxy binds that recorded verified identity to every proxied
command invocation as trusted execution context. Arguments supplied by the
jailed agent cannot select, override, or impersonate another customer; an
invocation attempting to supply a conflicting customer selector is refused.

### Call audit log and live tool-activity stream

- **Audit log:** Every proxied request — allowed or refused — is recorded on
  the guest with its timestamp, company, procedure, conversation/session
  reference, bound verified customer identity (when present), requested tool
  and arguments, decision (allowed or refused), and outcome status, keeping
  credentials and secrets out of the log (`sdlc/policy/security-awareness`).
- **Live tool-activity stream:** Each executed proxy tool call and its result
  is emitted onto a real-time activity stream scoped to the active
  conversation so downstream channels (such as a website chat widget) can
  display the real tool calls and results that occurred. Internal model
  reasoning or thought summaries never enter this stream.

### Central Claude Code token management and expiry alerting

- **Central credential storage and injection:** A guest stores one central
  Claude Code long-lived subscription token (issued via `claude setup-token`)
  in owner-only local secrets and injects it centrally into jailed runs, so
  jailed turns never trigger interactive refresh-token rotation that would
  invalidate the host's or guest's subscription.
- **Pre-expiry and auth-failure alerting:** The runner tracks the configured
  token's expiry window alongside live authentication failures from jailed
  Claude Code runs. When the token approaches expiry or fails authentication,
  the runner raises a deduplicated operator alert through the existing
  anomaly-notification contract
  (`project/instrukt/spec/feature/runner/anomaly-notification`), naming the
  condition and renewal door without disclosing the token value.
- **Single-place renewal:** Replacing the central token in the guest's secret
  store restores jailed execution on subsequent turns without rebuilding
  container images or reconfiguring individual procedures.

## Use cases

### UC-IP1: A visitor's request runs inside a per-procedure jail with only the procedure's allowed tools

```gherkin
Given a company guest holds a valid jailed procedure declaring documentation listing and retrieval as its allowed tools
And the company guest has a valid central Claude Code long-lived token configured
When a visitor sends a message routed to that jailed procedure
Then the turn runs inside that procedure's isolated container on the company guest using Claude Code directly with no company files mounted and only the command-proxy tool available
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
Given a company administrator authors a jailed procedure in the company's own documentation declaring an additional guest tool for authenticated customers alongside base documentation lookup
When an authenticated customer's turn runs under that company-authored procedure
Then the guest command proxy allows the additional tool declared by that procedure under the customer's bound identity while continuing to refuse tools not declared by that procedure
And a separate jailed procedure that does not declare the elevated tool remains unable to invoke it
```

### UC-IP5: A visitor's channel observes real proxy tool calls and results without internal model thoughts

```gherkin
Given a visitor's conversation is active against a jailed procedure on a company guest
And a channel consumer subscribes to that conversation's tool-activity stream
When the jailed agent invokes allowed tools through the command proxy during its turn
Then the activity stream emits each real proxy tool call and its result as it completes
And emits no internal model thought summaries or guest credentials
```

### UC-IP6: An operator manages one central Claude Code token for jailed procedures and is alerted before expiry or on auth failure

```gherkin
Given a company guest holds a centrally configured Claude Code long-lived token with a recorded expiry window and operator notifications enabled
When the token enters its pre-expiry warning window or a jailed run fails authentication
Then the operator receives one deduplicated anomaly alert identifying the approaching expiry or authentication failure and how to renew the central token, without disclosing the token value
And when the operator replaces the central token with a fresh long-lived token
Then subsequent jailed turns succeed immediately without rebuilding the jail container image and without affecting non-jailed runtime sessions
```

## Known caveats

- Inside the jail, only Claude Code is supported because its long-lived
  subscription token avoids per-session refresh-token rotation conflicts.
  Outside the jail, non-jailed procedures continue using whatever runtime and
  providers are configured.
- Claude Code's `setup-token` credential is a static long-lived OAuth token
  without an unattended programmatic refresh endpoint; central lifecycle
  management therefore provides single-place storage, central injection,
  pre-expiry/auth-failure alerting, and single-place operator renewal rather
  than background OAuth token rotation.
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
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](../configuration/roles-and-capabilities.md)
