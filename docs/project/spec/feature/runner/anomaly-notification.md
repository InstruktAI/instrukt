---
description: Runner reporting for anomalies outside waiting threads, with human decisions kept in agent conversations.
visibility: internal
---
# Anomaly Notification — Spec

## What it is

Anomaly notification makes otherwise unattended failures visible. Questions
requiring a person's intent or approval are asked by an agent in its session
thread, where the runtime shows that input is needed.

## Canonical fields

### Routing contract

<!-- planned-change:runner-cli-decisions -->
| Situation | Surface |
| --- | --- |
| An agent needs approval or new intent | The agent asks in its thread; the runtime exposes `needs-input`. |
| A failed task waits in no thread | An anomaly eligible for runner notification. |
| The dispatch agent order is exhausted | An anomaly eligible for runner notification. |
| Main is red and the integrator cannot repair it, with no waiting thread | An anomaly eligible for runner notification. |
| A home backup fails or becomes stale | An anomaly eligible for runner notification (failure notified directly by backup run; staleness notified on runner wakes and surfaced on local inspection). |
| A company conversation turn exhausts bounded failed-turn retries or finishes idle without an explicit reply | An anomaly eligible for runner notification (deduplicated per unresolved message and surfaced on `instrukt events status`, `project/instrukt/spec/feature/company/conversations`). |
| An automatic self-update download, verification, binary install, convergence, or post-install health assessment fails | An anomaly eligible for runner notification (deduplicated per failure episode and surfaced on `instrukt status` and `instrukt events status`, `project/instrukt/spec/feature/runner/self-update`). |
| A breaking `stable` release is held when no local standing procedure activates (`runner.runtime` unconfigured, receive-only ingress, or no active published platform subscriber for `instrukt.installation.release_held`) | An anomaly eligible for runner notification (deduplicated per `(active_release, held_release)` pair and surfaced on `instrukt status` and `instrukt events status`, `project/instrukt/spec/feature/runner/self-update`). |
| A standing procedure agent (`sdlc-coordinator`, `integrator`, `installation-inspector`, or another bound standing procedure session) parks waiting on a human-only operator decision or action — explicitly via `instrukt events alert --episode <key> --summary <text>` or observed in runtime `needs-input` | `runner.operator_attention_needed` on the local event spine, delivered once per distinct waiting episode through the retained `operator-alert` NATS consumer to the configured `runner.notify` route with session reference, concise summary, and deep link when available. |
| An outside service says an allowance instrukt spends from is nearly spent (`project/instrukt/design/architecture/outside-gate`, Counting calls) | An anomaly eligible for runner notification (notified on runner wakes once per allowance and window, naming the service, the caller that spent it and the top spenders, and surfaced on `instrukt status`, `project/instrukt/spec/domain/runner`). |
<!-- change:runner-cli-decisions -->
| Situation | Surface |
| --- | --- |
| An agent needs approval or new intent | The agent asks in its thread; the runtime exposes `needs-input`. |
| A failed task waits in no thread | An anomaly eligible for runner notification. |
| The dispatch agent order is exhausted | An anomaly eligible for runner notification. |
| Main is red and the integrator cannot repair it, with no waiting thread | An anomaly eligible for runner notification. |
| A home backup fails or becomes stale | An anomaly eligible for runner notification (failure notified directly by backup run; staleness notified on runner wakes and surfaced on local inspection). |
| A company conversation turn exhausts bounded failed-turn retries or finishes idle without an explicit reply | An anomaly eligible for runner notification (deduplicated per unresolved message and surfaced on `instrukt events status`, `project/instrukt/spec/feature/company/conversations`). |
| An automatic self-update download, verification, binary install, convergence, or post-install health assessment fails | An anomaly eligible for runner notification (deduplicated per failure episode and surfaced on `instrukt status` and `instrukt events status`, `project/instrukt/spec/feature/runner/self-update`). |
| A breaking `stable` release is held when no local standing procedure activates (`runner.runtime` unconfigured, receive-only ingress, or no active published platform subscriber for `instrukt.installation.release_held`) | An anomaly eligible for runner notification (deduplicated per `(active_release, held_release)` pair and surfaced on `instrukt status` and `instrukt events status`, `project/instrukt/spec/feature/runner/self-update`). |
| A caller explicitly requests operator attention, or the runner observes a bound standing procedure waiting for input | The configured route receives an alert through the retained local operator notification consumer. |
| An outside service says an allowance instrukt spends from is nearly spent (`project/instrukt/design/architecture/outside-gate`, Counting calls) | An anomaly eligible for runner notification (notified on runner wakes once per allowance and window, naming the service, the caller that spent it and the top spenders, and surfaced on `instrukt status`, `project/instrukt/spec/domain/runner`). |
<!-- /planned-change:runner-cli-decisions -->

<!-- planned-change:runner-cli-decisions -->
Notification is for unattended anomalies and explicit or runtime-blocked
standing-agent human waits (`runner.operator_attention_needed`). It does not
duplicate ordinary interactive conversation turns or supply a separate approval
channel — the operator acts in the referenced session thread.
<!-- change:runner-cli-decisions -->
### Explicit operator attention

`instrukt events alert --episode <key> --summary <text>` records a request
for operator attention. A caller can signal from a todo, a company
conversation, a standing procedure, an unassigned session or directly
from the command line. Focused grants follow
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.

On one computer a repeated episode from the same session produces one
alert. Calls without a session share a separate episode space on that
computer. The notification identifies the real session when present and
otherwise references the computer. Only a real session can supply a link.
The caller supplies a printable, whitespace-free episode key and a concise
single-line summary within the command's limits.

Automatic observation covers bound standing procedures waiting for input.
An explicit alert in the same session and run suppresses the automatic
repeat. An alert grants no approval. The underlying decision stays in
the conversation (`project/instrukt/spec/domain/runner`).
<!-- /planned-change:runner-cli-decisions -->

### Configuration ownership

<!-- planned-change:runner-cli-decisions -->
A notification carries only a reference to the session holding the anomaly,
preferably a deep link that opens it. The anomaly content stays in that session;
nothing is copied into logs, status output or the notification. The command
receives the session reference and a deep link when the runtime adapter supplies
one.
<!-- change:runner-cli-decisions -->
For an unattended anomaly the notification carries a reference and an
available session link. The anomaly content stays in its session. An
explicit alert carries the caller's summary to a connector under the
delivery rules below.
<!-- /planned-change:runner-cli-decisions -->

`runner.notify` is a global-only setting accepting `'off'` (disabled), a shell
command string, or a company-connector destination mapping
(`{company, connector, target}`) that reuses an existing company home's
declared connector credentials and target resolution (`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/spec/domain/company`). When unset, the runner defaults to the
notification the runtime adapter declares supported, including mobile
notification where that capability is available. Both command and connector
forms report `notification_configured: true` in `instrukt events status`.

<!-- planned-change:runner-cli-decisions -->
When `runner.notify` targets a company connector, delivery executes directly
through the company context's connector boundary (`CompanyPorts::send_operator_alert`),
resolving `target` (`<email>`, `#<channel>`, or raw conversation id) under that
company's existing connector credentials (`secrets.env`). Direct-message targets
(`TargetKind::Direct { recipient }`) post through `Connector::direct_message`
using the resolved provider recipient identity (direct-message privacy and
company-conversation context exclusion are governed by
`project/instrukt/spec/feature/company/slack-connector`); channel targets
(`TargetKind::Channel`) split to the connector's declared `message_chars` limit
and post through `Connector::answer`. For session-referenced alerts, the runner
resolves an optional deep link via `RuntimeAdapter::thread_link` on a best-effort
basis. Shell-command delivery keeps its reference-and-deep-link operand contract
and never passes free-text summaries into a shell. Connector delivery sends a
concise bounded message carrying only the reference, standing role and home and
sanitized one-line summary (for standing-agent alerts), and optional deep link —
never secrets or raw untrusted payloads (`sdlc/policy/security-awareness`).
<!-- change:runner-cli-decisions -->
When `runner.notify` targets a company connector, delivery executes directly
through the company context's connector boundary (`CompanyPorts::send_operator_alert`),
resolving `target` (`<email>`, `#<channel>`, or raw conversation id) under that
company's existing connector credentials (`secrets.env`). Direct-message targets
(`TargetKind::Direct { recipient }`) post through `Connector::direct_message`
using the resolved provider recipient identity (direct-message privacy and
company-conversation context exclusion are governed by
`project/instrukt/spec/feature/company/slack-connector`); channel targets
(`TargetKind::Channel`) split to the connector's declared `message_chars` limit
and post through `Connector::answer`. For session-referenced alerts, the runner
resolves an optional deep link via `RuntimeAdapter::thread_link` on a best-effort
basis. Shell-command delivery keeps its reference-and-deep-link operand contract
and never passes free-text summaries into a shell. Connector delivery sends a
concise bounded message with the reference and any available link. Operator
attention includes the sanitized summary and only the recorded role and home
when known. Secrets and raw untrusted payloads stay out of notifications
(`sdlc/policy/security-awareness`).
<!-- /planned-change:runner-cli-decisions -->

The adapter's optional `notify` capability
(`project/instrukt/spec/feature/runtime/adapter`) declares support; the runner
setting chooses anomaly-reporting policy. When the selected adapter does not
declare `notify`, the default is unavailable; an explicit `runner.notify`
command can provide it. The project layer does not supply this machine-level
notification command.

The runner also raises an anomaly for what automation cannot resolve in a
conversation or a start: an unresolved start, a live key conflict or an
archived bound thread that persists past the runner's operator bound, a message
no turn has taken past that bound, a message whose turn exhausts bounded
failed-turn retries without an explicit reply, and a message whose turn
completes idle without an explicit reply
(`project/instrukt/spec/feature/runner/session-continuity`,
`project/instrukt/spec/feature/company/conversations`). Conversation-message
anomalies are deduplicated per unresolved message identity
`(company, connector, conversation, message)` within the running process rather
than per conversation binding key, so later unrecovered messages in the same
conversation or shared company session still alert the operator. Each is also
listed in `instrukt events status` with its real cause and door, whether or not
a notification command is configured, so the operator sees what automation
cannot resolve even when the runtime offers no notification.

<!-- planned-change:hold-records-who-it-waits-on -->
For a stopped execution, `instrukt events status` lists its work item,
session, workflow state and whether a notification command is configured.
A recovery input that ends unconfirmed raises the stopped-execution anomaly,
except while its todo waits on a person
(`project/instrukt/spec/feature/runner/session-continuity`).
The finding persists until the workflow advances or the execution is released.
<!-- change:hold-records-who-it-waits-on -->
For a stopped execution, `instrukt events status` lists its work item,
session, workflow state and whether a notification command is configured.
A recovery input that ends unconfirmed raises the stopped-execution anomaly,
except while its todo is held or waits on a person
(`project/instrukt/spec/feature/runner/session-continuity`).
The finding persists until the workflow advances or the execution is released.
<!-- /planned-change:hold-records-who-it-waits-on -->

When a home backup run fails (`project/instrukt/spec/feature/runner/home-backup`),
`instrukt backup run` invokes `runner.notify` directly on every host (including
backup-only hosts with neither `instrukt tick` nor `instrukt run`). When home
backup is stale past runner's staleness threshold, active runner invocations
(`instrukt tick` or `instrukt run`) invoke `runner.notify` once per staleness
episode until a subsequent backup succeeds; on a backup-only host with neither
`tick` nor `run`, staleness surfaces on local inspection (`instrukt status` and
`instrukt events status`) rather than via push notification. For a failed or
stale home backup, `runner.notify` receives a non-session home-backup anomaly
reference identifying this computer's condition and never secrets or sensitive
payload (`sdlc/policy/security-awareness`). Every active backup failure or
staleness condition is listed in `instrukt events status` with its repair door,
whether or not a notification command is configured, until a subsequent backup
succeeds.

When an automatic self-update download, verification, binary install,
convergence, or post-install health assessment fails — or when a breaking
`stable` release is held on a computer where no local standing procedure
activates (`runner.runtime` unconfigured, receive-only ingress, or no active
published platform subscriber matching `instrukt.installation.release_held`) —
the runner invokes `runner.notify` with a deduplicated non-session self-update
anomaly reference naming the redacted failure or held tag, `instrukt status`,
and the repair or manual upgrade door, and lists the active condition in
`instrukt events status` whether or not a notification command is configured
(`project/instrukt/spec/feature/runner/self-update`,
`sdlc/policy/security-awareness`).

## Use cases

### UC-AN1: Notice a failed task that is not waiting in a conversation

```gherkin
  Given a developer has adopted instrukt with an available runtime notification facility
  And has left anomaly reporting at its default
  When a task fails with no conversation waiting for the developer
  Then the developer receives a reference to the session holding the failure
  But when a stopped execution has no notification command
  Then events status lists it as stopped with notification unconfigured until the work advances
```

### UC-AN2: Receive runner anomaly alerts through an existing company connector

```gherkin
  Given an operator configures anomaly notification to target a company home's existing connector
  And that company home already holds its connector configuration and credentials
  When an unattended runner anomaly occurs
  Then the operator receives a concise alert through that company connector naming the reference and any available session link
  And no secrets or raw untrusted payloads appear in the alert
  And status reports that operator notifications are configured
```

<!-- planned-change:runner-cli-decisions -->
### UC-AN3: Receive one alert when a standing agent signals a human-only wait

```gherkin
  Given an operator has configured operator notifications on a runner-enabled machine
  When a standing agent acting for the operator signals a human-only wait for a waiting episode with a concise summary
  Then the operator receives one concise alert carrying the session reference, summary, and any available session link
  And repeating the signal for the same waiting episode sends no duplicate alert
  But when an agent outside a standing session or an unassigned caller attempts to signal a standing wait
  Then the attempt is refused and no alert is sent
```
<!-- change:runner-cli-decisions -->
### UC-AN3: Receive one alert for an explicit request for operator attention

```gherkin
  Given an operator has configured a connector for operator notifications
  When someone requests the operator's attention for an episode with a concise summary
  Then the operator receives one alert with that summary and the session reference and available link, or a computer reference when there is no session
  And repeating the request from the same source for that episode sends no duplicate alert
```
<!-- /planned-change:runner-cli-decisions -->

### UC-AN4: Receive one alert when a standing session pauses waiting for input

```gherkin
  Given an operator has configured operator notifications on a runner-enabled machine
  When a standing session enters a waiting-for-input state during a run that has not already alerted the operator
  Then the operator receives one concise alert carrying the session reference and any available session link
  And subsequent checks while that wait persists send no duplicate alert
  But when that run has already alerted the operator for the wait
  Then no duplicate alert is sent
```

## Known caveats

- When a notification command is unavailable or delivery fails, the anomaly
  remains visible in status. Its content stays where it was recorded.
- When no session could start (the dispatch order is exhausted), the runner
  releases its own claim and sets no hold; the notification references the
  work item instead of a session.

- For a failed or stale home backup or failed self-update stage, `runner.notify`
  passes a non-session anomaly reference and stays unchanged alongside any
  standing `installation-inspector` activation under
  `project/instrukt/spec/feature/runner/maintenance-attention`.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
