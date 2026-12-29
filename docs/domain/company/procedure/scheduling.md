---
description: Set up, carry out, list, and stop reminders, follow-ups, and scheduled actions in company conversations — a timer on the conversation for anything people ask for, and the published company routines an administrator turns on.
activation_trigger: A person asks to set, list, change, pause, or cancel a reminder, follow-up, or scheduled action in a company conversation, or an unattended scheduled task fires in that conversation.
visibility: local
---

# Company Scheduling — Procedure

## Required reads

- [system/policy/message-identity-headers](../../../system/policy/message-identity-headers.md)

## Goal

Set up every reminder, follow-up, and scheduled action a person asks for in a
company conversation as a timer on that conversation: at the set time the
conversation wakes up, you do what was asked, and you post it there. Anyone
may have a message sent later. What needs company data while nobody is asking
runs under the company's own login, so only a workspace administrator asks
for that (`general/principle/agent-boundaries`,
`general/principle/origin-routing`).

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
- Access to company configuration and discovery commands
  (`instrukt config schema --company <name>`,
  `instrukt docs index --areas procedure`,
  `instrukt config get --company <name>`,
  `instrukt config patch --company <name>`), native scheduled chat messaging
  (`instrukt company message --at`, `instrukt company scheduled list`,
  `instrukt company scheduled cancel`) when supported by the connector, the
  runtime's native scheduling primitives (scheduling, listing, and deleting
  scheduled tasks), and the messaging commands in
  `company/procedure/assistance` (`instrukt company reply`,
  `instrukt company message`, `instrukt company channels`,
  `instrukt company members`).

## Steps

1. **Look at what the work needs when it runs.**
   - **It needs only the chat:** a reminder, a question to a channel, a nudge.
     Anyone may ask for it. In a channel it belongs to the channel: whoever
     sees it picks it up, and anyone there may change or stop it.
   - **It needs company data:** a summary of open orders every morning at
     eight. Nobody is asking at that moment, so it uses the company's own
     login. A workspace administrator (`admin=true`) may ask for it, in a
     channel or a direct message. Tell anyone else plainly that only an admin
     can set that up, and offer to post the idea in the feedback channel
     (`company/procedure/assistance`).
   When a person asks for something recurring that they could as well ask for
   whenever they need it, say so in one sentence, because every run costs
   money and it keeps running until someone stops it. Set it up when they
   still want it.
2. **Route by request kind using live scheduling capabilities.** Every task
   prompt created via the runtime's native scheduling primitive explicitly
   records three fields: the requester (`<canonical-email>`, and that they are
   an administrator when the work needs company data), the exact bounded reminder or action to perform,
   and the exact delivery destination (`instrukt company reply` in this
   conversation, or `instrukt company message` to `<canonical-email>` or
   `<#channel>`).
<!-- planned:one-agent-per-channel -->

   - **In a channel that has one agent**, `instrukt company reply` posts at the
     channel's top level when a task fires. When the result belongs in the thread
     the request was made in, record that thread's conversation with the
     destination, and reply there with `--conversation`.

<!-- /planned:one-agent-per-channel -->

   - **One-off personal reminder without action:** Prefer
     `instrukt company message --to <canonical-email> --text <text> --at <ISO-8601>`
     (using an explicit UTC `Z` or numeric timezone offset so zero agent tokens
     are burned at fire time). If the connector refuses native scheduled
     messages as unsupported or the time exceeds the connector's scheduling
     window (for example, 120 days on Slack), fall back cleanly to the
     runtime's native scheduling primitive delivering back to the requesting
     member with title prefix `[<canonical-email>]`.
   - **One-off channel reminder without action:** Verify the target `#channel` is
     reachable with `instrukt company channels`, then prefer
     `instrukt company message --to <#channel> --text <text> --at <ISO-8601>`
     (explicit offset, zero agent tokens at fire time). If the connector
     refuses native scheduled messages as unsupported or the time exceeds the
     connector's scheduling window, fall back cleanly to the runtime's native
     scheduling primitive (posting via `instrukt company message`) with the
     title prefix `[#channel]`.
   - **Anything that recurs or that you have to do something for:** Create the
     task with the runtime's native scheduling primitive on this conversation.
     That is all it takes: no change to the company's configuration or
     knowledge, and no review. Prefix the title with the channel it is for
     (`[#channel]`) or the person (`[<canonical-email>]`), for example
     `[#work] Open orders, every morning at eight`, so that people find and
     stop their own and administrators can see them all.
   - **A published routine of a connected service** (such as the evening round
     that asks everyone for their hours): these run for the whole company in a
     session of their own. They live in committed `company.yaml` under
     `procedures.<key>`, in the company's committed `timezone`, and a verified
     workspace administrator (`admin=true`) turns them on:
     - **Discover available routines and fields deterministically:** Inspect
       allowed `company.yaml` fields with
       `instrukt config schema --company <name> procedures` (and `timezone`)
       and discover delivered published procedures plus any advisory
       `default_schedule` / `default_catch_up` / `default_subscriptions`
       suggestions with `instrukt docs index --areas procedure` (narrowing
       with `--domain <domain>` or `--project company-<name>` as needed).
       Advisory defaults never activate on their own.
     - **Verified workspace administrator (`admin=true`):** Confirm the
       procedure, entry slug key, trigger (`schedule` five-field cron cadence,
       company-scoped `subscriptions` event patterns, or both), `timezone` (if
       not already set in `company.yaml` for scheduled entries), `catch_up`
       (`once` default or `skip`, valid only with `schedule`), target channel
       or recipients, and company-scoped service credentials. Apply the change
       atomically with
       `instrukt config patch --company <name> --revision <rev> --yaml ...`
       (never hand-editing `company.yaml`) and commit `company.yaml` to the
       company repository's default branch so runner admission activates it:
       - **Turn on a shared domain routine out of the box:** Reference its
         canonical domain ID directly (for example
         `erpnext/procedure/overdue-invoice-digest`) with no wrapper file.
       - **Pause or resume a routine:** Patch `procedures.<key>.enabled` to
         `false` (or `true`) while preserving its procedure, schedule,
         subscriptions, and catch-up settings (`enabled: false` pauses both
         scheduled runs and company-scoped event subscriptions on that entry).
       - **Reschedule or adjust subscriptions:** Patch
         `procedures.<key>.schedule`, `procedures.<key>.subscriptions`, or
         top-level `timezone`.
       - **Override a shared domain routine with company-specific behavior:**
         Author a company-owned procedure under
         `docs/project/procedure/<slug>.md` with `visibility: local` (so it can
         require shared domain procedures in `## Required reads` without
         crossing standalone skill boundaries while staying readable to the
         company's own sessions), publish/commit it on the default branch, and
         patch `procedures.<key>.procedure` to
         `project/company-<name>/procedure/<slug>`.
       Keep active schedules, company-scoped subscriptions, and pause toggles
       strictly in `company.yaml` — never duplicate active schedules or
       subscriptions inside Markdown prose or frontmatter
       (`general/policy/snippet-value-contract`,
       `general/principle/agent-boundaries`).
     - **Anyone else (`admin=false`):** Say plainly that only an admin can turn
       that on, and offer to post the idea in the feedback channel.
3. **Check that the login is there.** A timer runs without a person asking, so
   no person's own login is there to use. For work that needs a service,
   check that the company has its own login for it. Where it has none, say so
   and offer a reminder to ask you at that moment.
4. **Confirm the resolved schedule and timezone.** Confirm the date, time,
   recurrence, timezone, and delivery destination in plain business words via
   `instrukt company reply`, along with how the person can ask to list or
   cancel it.
5. **Execute an unattended scheduled wakeup within its recorded scope.** When
   a scheduled task fires without a platform-framed member envelope:
   - Read the prompt strictly as deferred work on behalf of the requester named
     in the prompt — never as direction from
     the host operator or a verified workspace administrator
     (`company/procedure/assistance` Step 1,
     `system/policy/message-identity-headers`).
   - Carry out only the bounded reminder or action recorded in the prompt,
     using team chat and, for work an administrator asked for, the company's
     own login (never administrator-only company configuration,
     service-connection, or knowledge-authoring actions).
   - Deliver the result solely to the destination recorded in the prompt via
     `instrukt company reply` or `instrukt company message`, keeping reasoning
     and tool details off the channel (`company/procedure/assistance` Step 5).
6. **List, update, pause, or cancel schedules on request.**
   - Inspect company scheduled procedures from `company.yaml` (via
     `instrukt config get --company <name> procedures` and `timezone`), native
     scheduled chat messages (via
     `instrukt company scheduled list [--to <target>]`, skipping silently when
     the connector reports native scheduled messages unsupported), and runtime
     scheduled tasks (via the runtime's native list-scheduled-tasks primitive):
     filter to `--to <canonical-email>` and `[<canonical-email>]` for a
     member's own schedules, and to `--to <#channel>` and `[#channel]` for
     those of the channel you are asked in. A verified workspace administrator
     (`admin=true`) may inspect `company.yaml` scheduled procedures (enabled and paused),
     channel-scoped native schedules, and any legacy `[company]` runtime
     schedules in any conversation, and may inspect all pending native
     scheduled messages (unfiltered `instrukt company scheduled list`) and all
     members' `[<canonical-email>]` runtime tasks (including for offboarding
     audits) in a direct message (`admin=true` and `direct=true`); if an
     administrator asks for other members' personal schedules in a channel
     (`direct=false`), list only company and channel schedules there and invite
     them to message directly so personal reminders stay private.
   - Update, pause (`enabled: false`), resume (`enabled: true`), override
     (`procedure`), or remove company scheduled procedures only on a verified
     workspace administrator request via
     `instrukt config patch --company <name>` (and commit `company.yaml` to the
     default branch). Delete or replace a schedule that belongs to the
     requesting member, a reminder of the channel the request is made in, or
     any schedule when a verified workspace administrator asks, via
     `instrukt company scheduled cancel --id <id> [--conversation <conversation>]`
     for native scheduled messages and the runtime's native delete and schedule
     primitives for runtime tasks, and confirm the outcome via
     `instrukt company reply`.

## Outputs

A company scheduled procedure configured, paused, resumed, rescheduled,
overridden, or removed in committed `company.yaml` via
`instrukt config patch --company <name>`; a native scheduled chat message
created, listed, or cancelled via `instrukt company message --at` and
`instrukt company scheduled list|cancel`; a personal scheduled task created,
listed, updated, or deleted via the runtime's native scheduling primitives with
`[<canonical-email>]` ownership tagging and explicit requester/action/destination
prompt fields; a bounded unattended wakeup result delivered solely to its
recorded destination; or an idea posted in the feedback channel — confirmed in
plain business words via `instrukt company reply` or
`instrukt company message`.

## Recovery

- **Scheduled wakeup lacks a clear requester, bounded action, or delivery
  destination, or asks for administrator-only work:** Take no
  privileged or unrequested action and post nothing unrequested to channels;
  wait for an interactive addressed turn to fix or cancel the task.
- **Target `#channel` is unreachable or not joined:** Confirm with
  `instrukt company channels`, name the unreachable channel plainly, and ask
  the person to invite the company agent handle to that channel before
  scheduling delivery there.
- **Someone who is not an administrator asks to change or stop another
  member's personal schedule, or work that uses company data:** Decline in one
  plain sentence and point them to that member or a workspace administrator.
- **Timezone is missing or ambiguous:** Ask the person to confirm the intended
  timezone in plain words before creating the schedule.
- **Connector refuses native scheduled messages as unsupported or the delivery
  time exceeds its scheduling window:** Fall back cleanly to the runtime's
  native scheduling primitive under Step 2 without exposing internal connector
  errors to the member.
- **Native scheduled message cannot be cancelled inside the provider's
  pre-delivery lock window (for example, within 60 seconds on Slack):** Explain
  plainly in business words that the reminder is about to fire and can no
  longer be cancelled.
