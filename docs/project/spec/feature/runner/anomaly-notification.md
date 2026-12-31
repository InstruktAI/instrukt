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
| A caller explicitly requests operator attention, or the runner observes a bound standing procedure waiting for input | The runner records a local occurrence. Delivery to the configured route requires admitted event transport and a retained operator notification reader processing that occurrence. |
| An outside pull request passes mechanical checks, screening, and tool-less assessment and awaits an owner decision (`project/instrukt/spec/feature/runner/contributor-pull-requests`) | The runner records a local `OperatorAttentionRequested` occurrence (`outside-pr:<project>/<pr>:<40-hex-head>:<digest8>`) delivered by the retained `operator-alert` consumer with retry, and lists open, undecided assessed heads in `instrukt events status` under `outside_pull_requests` whether or not `runner.notify` is configured. |
| An outside service says an allowance instrukt spends from is nearly spent (`project/instrukt/design/architecture/outside-gate`, Counting calls) | An anomaly eligible for runner notification (notified on runner wakes once per allowance and window, naming the service, the caller that spent it and the top spenders, and surfaced on `instrukt status`, `project/instrukt/spec/domain/runner`). |
| A guest's jailed-runtime provider API key fails authentication or every configured jailed API-key candidate is exhausted/unavailable (`project/instrukt/spec/feature/runner/procedure-isolation`) | An anomaly eligible for runner notification (deduplicated per provider/exhaustion episode, naming the affected provider or exhausted list and repair door without disclosing any API key value, and surfaced on `instrukt events status`). |

### Disk pressure

<!-- planned-change:cluster-operator-alert-routing -->
The emitting computer's retained operator alert consumer checks that the
stall is still the open occurrence before sending it through `runner.notify`.
It skips closed and superseded occurrences. A failed standing read or failed
delivery follows `project/instrukt/spec/feature/runner/event-consumers`.
Recovery is silent. Neither transition requires an agent turn.

Both command and connector receive the same bounded reference without a
session link. It gives the occurrence, affected device and root reference,
available space, floor and ranked estimates in GiB, and flags incomplete
estimates. It directs the operator to match the occurrence in local
`instrukt events status` (`project/instrukt/spec/feature/runner/module-installation`).
Project names, paths, raw errors and file contents stay out of the alert
(`system/policy/information-boundaries`).
<!-- change:cluster-operator-alert-routing -->
For a local stall, the emitting computer's retained operator alert consumer
checks that the stall is still the open occurrence before sending it through
`runner.notify`, skipping closed and superseded occurrences. For a stall routed
from a build computer over the cluster stream, the home computer's retained
operator alert consumer validates the emitting computer's install subject and
bounded payload before sending it through `runner.notify` once per episode. A
failed standing read or failed delivery follows
`project/instrukt/spec/feature/runner/event-consumers`. Recovery is silent.
Neither transition requires an agent turn.

Both command and connector receive the same bounded reference without a
session link. It gives the occurrence, originating computer when routed from a
build computer, affected device and root reference, available space, floor and
ranked estimates in GiB, and flags incomplete estimates. It directs the
operator to match the occurrence in local `instrukt events status`
(`project/instrukt/spec/feature/runner/module-installation`). Project names,
paths, raw errors and file contents stay out of the alert
(`system/policy/information-boundaries`).
<!-- /planned-change:cluster-operator-alert-routing -->

### Explicit operator attention

`instrukt events alert --episode <key> --summary <text>` records a request
for operator attention. A caller can signal from a todo, a company
conversation, a standing procedure, an unassigned session or directly
from the command line. Focused grants follow
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.

Command success confirms a local record. While event transport is inactive
or withheld, an unpublished request stays pending. Delivery depends on
publication and a runner processing the retained occurrence through a
working notification route
(`project/instrukt/spec/feature/runner/event-transport`).

On one computer a repeated episode from the same session produces one
record. Calls without a session share a separate episode space on that
computer. For caller-supplied `events alert` requests, the notification
identifies the real session when present and otherwise references the computer,
and only a real session can supply a link. The caller supplies a printable,
whitespace-free episode key and a concise single-line summary within the
command's limits.

### Outside pull-request attention

When contributor pull-request intake finishes Stages 1–3 for an open, undecided
outside pull request (`project/instrukt/spec/feature/runner/contributor-pull-requests`),
the runner itself records a session-less `OperatorAttentionRequested`
occurrence on the local stream with `home` set to the project, `episode` set to
`outside-pr:<project>/<pr>:<40-hex-head>:<digest8>`, a bounded reference-only
summary (never raw model prose), and `deep_link` set to the pull request's URL.

Unlike caller-supplied session-less `events alert` requests, the retained
`operator-alert` consumer recognizes `outside-pr:` episodes and:

1. checks `outside_pull_requests` and the cached open-pull listing before
   sending, skipping occurrences that are already decided, already notified,
   superseded by a newer head, or closed (`{"delivered": false, "stale": true}`);
2. uses the episode as the bounded reference and forwards the validated pull
   request URL as the link;
3. writes `notified_at` back to `outside_pull_requests` only when
   `runner.notify` returns `Delivered`, and returns a consumer reaction error
   for automatic retry when delivery fails.

While `runner.notify` is unset (`RuntimeDefault`) or `'off'`, the runner leaves
`notified_at` unset without consuming the episode and surfaces currently open,
undecided, assessed outside pull-request heads in `instrukt events status`
under `outside_pull_requests` with their inspection door (`instrukt review
outside show <N>`). Once a notification route is configured, the next local
wake records the occurrence for delivery.

Automatic observation covers bound standing procedures waiting for input.
An explicit alert in the same session and run suppresses the automatic
repeat. An alert grants no approval. The underlying decision stays in
the conversation (`project/instrukt/spec/domain/runner`).


### Company login attention

When a company's own signed-in MCP login needs consent, as
`project/instrukt/spec/feature/runner/mcp-access` decides, the runner records a
session-less `OperatorAttentionRequested` occurrence on the local stream with
`home` set to the company. Its episode names the company, the server and the
last sign-in that completed for that login, or that none has. Every session
that meets the same need therefore shares one occurrence, and a link made or
given up in between starts no new one. The summary holds the company, the
server and the command to run. Delivery follows explicit operator attention.


### Feedback digest attention

For its own digest the focused curator uses the reference-only form
`instrukt events alert --feedback-digest`. Runner derives the episode, fixed summary
and session from the recorded curation assignment. This form accepts no
caller text for onward delivery. The curator's grant covers only that
form (`project/instrukt/spec/feature/configuration/roles-and-capabilities`,
`system/policy/information-boundaries`).

The request needs a valid runtime link for the calling session and an
explicit notification route. If either is unavailable, the command reports
the unmet prerequisite and leaves the episode open for the same thread to
request again. A recorded request uses ordinary explicit operator attention
and its retained delivery. Handoff of the feedback batch is independent
of notification delivery (`project/instrukt/spec/domain/runner`).

### Configuration ownership

For an unattended anomaly the notification carries a reference and an
available session link. The anomaly content stays in its session. An
explicit alert carries the caller's summary to a connector under the
delivery rules below.

`runner.notify` is a global-only setting accepting `'off'` (disabled), a shell
command string, or a company-connector destination mapping
(`{company, connector, target}`) that reuses an existing company home's
declared connector credentials and target resolution (`project/instrukt/spec/feature/configuration/layered-configuration`,
`project/instrukt/spec/domain/company`). When unset, the runner defaults to the
notification the runtime adapter declares supported, including mobile
notification where that capability is available. Both command and connector
forms report `notification_configured: true` in `instrukt events status`.

For a connector route, the runner passes the configured target and a
bounded message to `CompanyPorts::send_operator_alert`. Company owns target
resolution and delivery (`project/instrukt/spec/domain/company`).
The message includes the reference and any available session link.
Operator attention includes the sanitized summary and the recorded role
and home when known. The runner obtains a session link from the runtime
on a best-effort basis. Shell commands receive only the reference and
optional validated link. Secrets and raw untrusted payloads stay out of notifications
(`sdlc/policy/security-awareness`).

The runner setting chooses anomaly-reporting policy: without an explicit
`runner.notify` command or company-connector destination, runtime notification
is unavailable (the runtime adapter declares no `notify` capability). An
explicit `runner.notify` command or connector route provides it. The project
layer does not supply this machine-level notification setting.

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

For a stopped execution, `instrukt events status` lists its work item,
session, workflow state and whether a notification command is configured.
A recovery input that ends unconfirmed raises the stopped-execution anomaly,
except while its todo is held or waits on a person
(`project/instrukt/spec/feature/runner/session-continuity`).
The finding persists until the workflow advances or the execution is released.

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

<!-- planned:cluster-operator-alert-routing -->
### Build-computer alert routing

On a designated build computer (`runner.build_computer: true`, operator
non-guest home) with a cluster messaging endpoint configured and no local
`runner.notify` override (`runner.notify` unset, neither `'off'` nor a local
command or connector route), operator alerts route over the cluster event
stream (`INSTRUKT_EVENTS`) instead of staying local
(`project/instrukt/spec/feature/runner/build-computers`,
`project/instrukt/spec/feature/runner/event-transport`). This covers explicit
operator attention requests (`instrukt.operator.attention_requested`), standing
session waits (`runner.operator_attention_needed`), disk-pressure stalls
(`instrukt.upkeep.disk_headroom.stalled`), and unattended direct runner
anomalies (`runner.operator_anomaly_reported`, keeping shell-safe references
structurally separate from free-text summaries under
`sdlc/policy/security-awareness`).

Local episode deduplication and same-run suppression remain on the emitting
build computer's event log, cluster stream deduplication drops repeated
publications of an occurrence ID within retention, and retained consumer
delivery retries transient failures and may repeat an alert after a crash
before acknowledgement as owned by
`project/instrukt/spec/feature/runner/event-transport` and
`project/instrukt/spec/feature/runner/event-consumers`. When a build computer
configures its own `runner.notify` command or connector, or explicitly sets
`runner.notify: 'off'`, its alerts stay on its local stream and are not
forwarded to the cluster.

The retained `operator-alert` consumer reads both `INSTRUKT_LOCAL` and
`INSTRUKT_EVENTS`. Own-computer occurrences keep their existing local handling
(including local `outside-pr:` tracking and local disk-headroom standing
checks). Foreign occurrences received from the cluster stream are delivered
only by an operator non-guest, non-build, non-receive-only home computer that
has a cluster endpoint and an explicit `runner.notify` route configured; build
computers, receive-only ingress hosts, company environments, and hosts without
an explicit `runner.notify` route ignore or decline foreign occurrences.
Foreign `outside-pr:` episodes are ignored so remote events cannot mutate a
home computer's pull-request tracking state.

Every supported `runner.notify` route identifies the originating build computer
for remote alerts: connector deliveries include a `Computer:` line carrying the
originating computer identity (and optional sanitized runtime display name when
supplied), while shell-command deliveries keep their strict
`[reference, optional_link]` operand contract with no free text and carry the
originating `computer:<id>` identity in the reference operand when the
reference does not already name that computer (`sdlc/policy/security-awareness`).
Local alert formatting and operands stay unchanged.
<!-- /planned:cluster-operator-alert-routing -->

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

### UC-AN3: Receive one alert for an explicit request for operator attention

```gherkin
  Given an operator has a working notification connector on a runner-enabled computer with admitted local event transport
  And the runner has prepared its notification reader and processes alerts within retention
  When someone requests the operator's attention for an episode with a concise summary
  Then the operator receives one alert with that summary and the session reference and available link, or a computer reference when there is no session
  And repeating the request from the same source for that episode sends no duplicate alert
```

### UC-AN4: Receive one alert when a standing session pauses waiting for input

```gherkin
  Given an operator has configured operator notifications on a runner-enabled machine
  When a standing session enters a waiting-for-input state during a run that has not already alerted the operator
  Then the operator receives one concise alert carrying the session reference and any available session link
  And subsequent checks while that wait persists send no duplicate alert
  But when that run has already alerted the operator for the wait
  Then no duplicate alert is sent
```

<!-- planned:cluster-operator-alert-routing -->
### UC-AN5: Receive operator alerts raised on a build computer through the home computer's notification route

```gherkin
  Given an operator has a build computer without its own notification route sharing a cluster messaging endpoint with a home computer whose notification route is configured
  And both computers have prepared their retained notification readers
  When an explicit operator attention request, standing-session wait, disk-pressure stall, or unattended runner anomaly occurs on the build computer
  Then the operator receives one alert through the home computer's notification route identifying the originating build computer
  And repeating the same episode on the build computer sends no duplicate alert
  But when the build computer configures its own notification route or disables notifications
  Then the alert stays local to the build computer and is not delivered through the home computer
```
<!-- /planned:cluster-operator-alert-routing -->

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
