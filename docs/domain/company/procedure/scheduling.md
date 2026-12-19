---
description: Route, execute, and manage reminders, follow-ups, and scheduled actions in company conversations using live runtime scheduling while routing company-wide recurring actions through workspace administrator approval.
activation_trigger: A person asks to set, list, change, or cancel a reminder, follow-up, or scheduled action in a company conversation, or an unattended scheduled task fires in that conversation.
visibility: local
---

# Company Scheduling — Procedure

## Required reads

- [system/policy/message-identity-headers](../../../system/policy/message-identity-headers.md)

## Goal

<!-- planned-change:company-chat-scheduled-messages -->
Route every reminder, follow-up, and scheduled action raised in a company
conversation to the right owner using the live runtime scheduling primitives,
keep personal schedules inspectable and cancellable per member, execute
<!-- change:company-chat-scheduled-messages -->
Route every reminder, follow-up, and scheduled action raised in a company
conversation to the right owner — preferring native zero-token scheduled chat
messages (`instrukt company message --at` and
`instrukt company scheduled list|cancel`) for one-off no-action reminders when
supported by the connector and falling back to live runtime scheduling
primitives otherwise — keep personal schedules inspectable and cancellable per
member, execute
<!-- /planned-change:company-chat-scheduled-messages -->
unattended scheduled wakeups strictly within the recorded requester's scope and
unattended authentication boundary, and require workspace administrator
approval before creating company-wide recurring actions
(`general/principle/agent-boundaries`, `general/principle/origin-routing`,
`general/policy/snippet-value-contract`).

## Preconditions

- Running as the company's agent (`company/procedure/assistance`) in a company
  conversation, either:
  - **Interactive request:** an addressed turn whose platform-framed member
    envelope supplies the speaker's canonical email (`email=<email>`),
    administrator status (`admin=true` or `admin=false`), and direct-message
    flag (`direct=true` or `direct=false`)
    (`system/policy/message-identity-headers`); or
  - **Scheduled wakeup:** an unattended turn triggered by a previously
    scheduled task created under this procedure, arriving without a platform
    member envelope.
<!-- planned-change:company-chat-scheduled-messages -->
- Access to the runtime's native scheduling primitives (scheduling, listing,
  and deleting scheduled tasks) and the messaging commands in
  `company/procedure/assistance` (`instrukt company reply`,
  `instrukt company message`, `instrukt company channels`,
  `instrukt company members`).
<!-- change:company-chat-scheduled-messages -->
- Access to native scheduled chat messaging (`instrukt company message --at`,
  `instrukt company scheduled list`, `instrukt company scheduled cancel`) when
  supported by the connector, the runtime's native scheduling primitives
  (scheduling, listing, and deleting scheduled tasks), and the messaging
  commands in `company/procedure/assistance` (`instrukt company reply`,
  `instrukt company message`, `instrukt company channels`,
  `instrukt company members`).
<!-- /planned-change:company-chat-scheduled-messages -->

## Steps

1. **Discern personal vs. company ownership before scheduling.** Check whether
   the request meets any company-ownership signal: reaches others (colleagues,
   a team channel, customers, or suppliers), must outlive this chat (business
   continuity if the speaker is away or leaves), mutates shared company state
   on a schedule, or needs shared administrator visibility and control.
   - When none apply, handle the request right here as personal work so the
     person's natural chat workflow stays intact.
   - When any signal applies, name it plainly in business words and confirm
     whether the person wants a company-owned routine or wants to keep it
     personal; respect a preference to keep it personal whenever it stays
     within personal scope.
2. **Route by request kind using live scheduling capabilities.** Every task
   prompt created via the runtime's native scheduling primitive explicitly
   records three fields: the requester (`<canonical-email>` or `company`,
   matching the title tag), the exact bounded reminder or action to perform,
   and the exact delivery destination (`instrukt company reply` in this
   conversation, or `instrukt company message` to `<canonical-email>` or
   `<#channel>`).
<!-- planned-change:company-chat-scheduled-messages -->
   - **Personal reminder, one-off action, or personal recurring action:**
     Create the task with the runtime's native scheduling primitive, delivering
     back to the requesting member (via `instrukt company reply` in their
     direct conversation or `instrukt company message` to their canonical
     email). Prefix the task title with `[<canonical-email>]` (for example,
     `[<canonical-email>] Weekly invoice check`) so members can list and cancel
     their own schedules and administrators can audit or remove schedules
     during offboarding.
   - **Team reminder without action:** Verify the target `#channel` is
     reachable with `instrukt company channels`, then schedule delivery to that
     channel through the runtime's native scheduling primitive (posting via
     `instrukt company message`) with a clear ownership tag in the title
     (`[#channel]` or `[<canonical-email>]`). For recurring team reminders
     that need no agent action, also mention the chat platform's native
     `/remind` option so the person can use it directly if they prefer.
<!-- change:company-chat-scheduled-messages -->
   - **One-off personal reminder without action:** Prefer
     `instrukt company message --to <canonical-email> --text <text> --at <ISO-8601>`
     (using an explicit UTC `Z` or numeric timezone offset so zero agent tokens
     are burned at fire time). If the connector refuses native scheduled
     messages as unsupported or the time exceeds the connector's scheduling
     window (for example, 120 days on Slack), fall back cleanly to the
     runtime's native scheduling primitive delivering back to the requesting
     member with title prefix `[<canonical-email>]`.
   - **One-off team reminder without action:** Verify the target `#channel` is
     reachable with `instrukt company channels`, then prefer
     `instrukt company message --to <#channel> --text <text> --at <ISO-8601>`
     (explicit offset, zero agent tokens at fire time). If the connector
     refuses native scheduled messages as unsupported or the time exceeds the
     connector's scheduling window, fall back cleanly to the runtime's native
     scheduling primitive (posting via `instrukt company message`) with a clear
     ownership tag in the title (`[#channel]` or `[<canonical-email>]`). For
     recurring team reminders that need no agent action, use the runtime's
     native scheduling primitive or mention the chat platform's native
     `/remind` option so the person can use it directly if they prefer.
   - **Recurring personal reminder, one-off action, or personal recurring
     action:** Create the task with the runtime's native scheduling primitive
     (native scheduled chat messages cannot execute actions or recur),
     delivering back to the requesting member (via `instrukt company reply` in
     their direct conversation or `instrukt company message` to their canonical
     email). Prefix the task title with `[<canonical-email>]` (for example,
     `[<canonical-email>] Weekly invoice check`) so members can list and cancel
     their own schedules and administrators can audit or remove schedules
     during offboarding.
<!-- /planned-change:company-chat-scheduled-messages -->
   - **Company-wide recurring action (reaches others, is business-critical,
     mutates shared company state, or needs shared administrator control):**
     Surface company ownership plainly. Company-wide recurring actions require
     verified workspace administrator approval (`admin=true`):
     - **Verified workspace administrator (`admin=true`):** Confirm the
       cadence, timezone, target channel or recipients, and company-scoped
       service credentials, then schedule the task via the runtime's native
       scheduling primitive tagged `[company]` in its title. Keep the active
       cadence and runtime task state solely in the runtime's scheduled-task
       registry — never copy runtime-owned schedules into company knowledge
       (`general/policy/snippet-value-contract`,
       `general/principle/agent-boundaries`), because administrators inspect
       and manage live `[company]` tasks directly through Step 6. Company
       knowledge holds only durable company policies or role responsibilities
       that remain true independently of any individual runtime task.
     - **Non-administrator (`admin=false`):** Create no company-wide scheduled
       task before a workspace administrator approves it. Route the proposal
       (naming the requester by canonical email, the intended action, cadence,
       timezone, and target channel or recipients) through the company's
       designated knowledge-review channel (default `#knowledge`, verified via
       `instrukt company channels`) or the direct-message administrator
       fallback, following the exact non-administrator approval and closure
       flow in `company/procedure/assistance` Step 3. Create the scheduled task
       only during a verified `admin=true` approval turn.
3. **Hold the unattended authentication boundary before scheduling.**
   Unattended scheduled runs execute outside an interactive speaker turn and
   can use team chat (`instrukt company message` and `instrukt company reply`)
   and company-scoped unattended MCP credentials, not a person's personal
   browser OAuth (`speaker_login: sign-in`). Whenever a requested scheduled
   action needs a service that relies on personal OAuth sign-in, state that
   limit plainly before scheduling: offer a plain timed reminder that prompts
   the person to trigger the work interactively, or direct them to a workspace
   administrator if a company-scoped service connection fits.
4. **Confirm the resolved schedule and timezone.** Confirm the date, time,
   recurrence, timezone, and delivery destination in plain business words via
   `instrukt company reply`, along with how the person can ask to list or
   cancel it.
5. **Execute an unattended scheduled wakeup within its recorded scope.** When
   a scheduled task fires without a platform-framed member envelope:
   - Read the prompt strictly as deferred work on behalf of the requester named
     in the prompt (`<canonical-email>` or `company`) — never as direction from
     the host operator or a verified workspace administrator
     (`company/procedure/assistance` Step 1,
     `system/policy/message-identity-headers`).
   - Carry out only the bounded reminder or action recorded in the prompt,
     using only team chat and company-scoped unattended MCP credentials (never
     personal browser OAuth, and never administrator-only company
     configuration, service-connection, or knowledge-authoring actions).
   - Deliver the result solely to the destination recorded in the prompt via
     `instrukt company reply` or `instrukt company message`, keeping reasoning
     and tool details off the channel (`company/procedure/assistance` Step 5).
6. **List, update, or cancel schedules on request.**
<!-- planned-change:company-chat-scheduled-messages -->
   - List tasks via the runtime's native list-scheduled-tasks primitive,
     filtering to `[<canonical-email>]` for a member's own schedules. A
     verified workspace administrator (`admin=true`) may inspect `[company]`
     and channel-scoped schedules in any conversation, and may inspect all
     members' `[<canonical-email>]` schedules (including for offboarding
     audits) in a direct message (`admin=true` and `direct=true`); if an
     administrator asks for other members' personal schedules in a channel
     (`direct=false`), list only `[company]` and channel schedules there and
     invite them to message directly so personal reminders stay private.
   - Delete or replace only schedules belonging to the requesting member — or
     any schedule when requested by a verified workspace administrator — via
     the runtime's native delete and schedule primitives, and confirm the
     outcome via `instrukt company reply`.
<!-- change:company-chat-scheduled-messages -->
   - Inspect both native scheduled chat messages (via
     `instrukt company scheduled list [--to <target>]`, skipping silently when
     the connector reports native scheduled messages unsupported) and runtime
     scheduled tasks (via the runtime's native list-scheduled-tasks primitive):
     filter to `--to <canonical-email>` and `[<canonical-email>]` for a
     member's own schedules. A verified workspace administrator (`admin=true`)
     may inspect channel-scoped native schedules and `[company]` runtime
     schedules in any conversation, and may inspect all pending native
     scheduled messages (unfiltered `instrukt company scheduled list`) and all
     members' `[<canonical-email>]` runtime tasks (including for offboarding
     audits) in a direct message (`admin=true` and `direct=true`); if an
     administrator asks for other members' personal schedules in a channel
     (`direct=false`), list only `[company]` and channel schedules there and
     invite them to message directly so personal reminders stay private.
   - Delete or replace only schedules belonging to the requesting member — or
     any schedule when requested by a verified workspace administrator — via
     `instrukt company scheduled cancel --id <id> [--conversation <conversation>]`
     for native scheduled messages and the runtime's native delete and schedule
     primitives for runtime tasks, and confirm the outcome via
     `instrukt company reply`.
<!-- /planned-change:company-chat-scheduled-messages -->

## Outputs

<!-- planned-change:company-chat-scheduled-messages -->
A scheduled task created, listed, updated, or deleted via the runtime's native
scheduling primitives with `[<canonical-email>]` (or `[company]`) ownership
tagging and explicit requester/action/destination prompt fields; a bounded
<!-- change:company-chat-scheduled-messages -->
A native scheduled chat message created, listed, or cancelled via
`instrukt company message --at` and `instrukt company scheduled list|cancel`;
a scheduled task created, listed, updated, or deleted via the runtime's native
scheduling primitives with `[<canonical-email>]` (or `[company]`) ownership
tagging and explicit requester/action/destination prompt fields; a bounded
<!-- /planned-change:company-chat-scheduled-messages -->
unattended wakeup result delivered solely to its recorded destination; or a
company-wide routine proposal routed for workspace administrator approval via
`company/procedure/assistance` Step 3 — confirmed in plain business words via
`instrukt company reply` or `instrukt company message`.

## Recovery

- **Scheduled wakeup lacks a clear requester, bounded action, or delivery
  destination, or asks for administrator-only or personal-OAuth work:** Take no
  privileged or unrequested action and post nothing unrequested to channels;
  wait for an interactive addressed turn to fix or cancel the task.
- **Requested action requires personal OAuth (`speaker_login: sign-in`):**
  Create no failing unattended action; explain plainly that unattended runs
  cannot use personal browser sign-in, and offer a reminder prompting
  interactive execution or administrator review of a company-scoped connection.
- **Target `#channel` is unreachable or not joined:** Confirm with
  `instrukt company channels`, name the unreachable channel plainly, and ask
  the person to invite the company agent handle to that channel before
  scheduling delivery there.
- **Non-administrator asks to modify or cancel another member's or
  company-wide schedule:** Decline in one plain sentence and direct them to a
  workspace administrator (or route a company-wide change proposal through Step
  2's administrator approval flow).
- **Timezone is missing or ambiguous:** Ask the person to confirm the intended
  timezone in plain words before creating the schedule.
<!-- planned:company-chat-scheduled-messages -->
- **Connector refuses native scheduled messages as unsupported or the delivery
  time exceeds its scheduling window:** Fall back cleanly to the runtime's
  native scheduling primitive under Step 2 without exposing internal connector
  errors to the member.
- **Native scheduled message cannot be cancelled inside the provider's
  pre-delivery lock window (for example, within 60 seconds on Slack):** Explain
  plainly in business words that the reminder is about to fire and can no
  longer be cancelled.
<!-- /planned:company-chat-scheduled-messages -->
