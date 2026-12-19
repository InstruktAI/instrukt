---
description: Route and manage reminders, follow-ups, and scheduled actions in company conversations using live runtime scheduling while routing company-wide recurring actions through workspace administrator approval.
activation_trigger: A person asks to set, list, change, or cancel a reminder, follow-up, or scheduled action in a company conversation.
visibility: local
---

# Company Scheduling — Procedure

## Required reads

- [system/policy/message-identity-headers](../../../system/policy/message-identity-headers.md)

## Goal

Route every reminder, follow-up, and scheduled action raised in a company
conversation to the right owner using the live runtime scheduling primitives,
keep personal schedules inspectable and cancellable per member, hold the
unattended authentication boundary plainly, and require workspace administrator
approval before creating company-wide recurring actions
(`general/principle/agent-boundaries`, `general/principle/origin-routing`).

## Preconditions

- Running as the company's agent (`company/procedure/assistance`) in a company
  conversation where the platform-framed member envelope supplies the speaker's
  canonical email (`email=<email>`) and administrator status (`admin=true` or
  `admin=false`) (`system/policy/message-identity-headers`).
- Access to the runtime's native scheduling primitives (scheduling, listing,
  and deleting scheduled tasks) and the messaging commands in
  `company/procedure/assistance` (`instrukt company reply`,
  `instrukt company message`, `instrukt company channels`,
  `instrukt company members`).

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
2. **Route by request kind using live scheduling capabilities.**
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
   - **Company-wide recurring action (reaches others, is business-critical,
     mutates shared company state, or needs shared administrator control):**
     Surface company ownership plainly. Company-wide recurring actions require
     verified workspace administrator approval (`admin=true`):
     - **Verified workspace administrator (`admin=true`):** Confirm the
       cadence, timezone, target channel or recipients, and company-scoped
       service credentials, then schedule the task via the runtime's native
       scheduling primitive tagged `[company]` in its title and record the
       routine's purpose, schedule, owner, and delivery destination in company
       knowledge following `company/procedure/assistance` Step 3 so
       administrators have shared visibility.
     - **Non-administrator (`admin=false`):** Create no company-wide scheduled
       task before a workspace administrator approves it. Route the proposal
       (naming the requester by canonical email, the intended action, cadence,
       timezone, and target channel or recipients) through the company's
       designated knowledge-review channel (default `#knowledge`, verified via
       `instrukt company channels`) or the direct-message administrator
       fallback, following the exact non-administrator approval and closure
       flow in `company/procedure/assistance` Step 3. Create the scheduled task
       only during a verified `admin=true` approval turn.
3. **Hold the unattended authentication boundary.** Unattended scheduled runs
   execute outside an interactive speaker turn and can use team chat
   (`instrukt company message` and `instrukt company reply`) and
   company-scoped unattended MCP credentials, not a person's personal browser
   OAuth (`speaker_login: sign-in`). Whenever a requested scheduled action
   needs a service that relies on personal OAuth sign-in, state that limit
   plainly before scheduling: offer a plain timed reminder that prompts the
   person to trigger the work interactively, or direct them to a workspace
   administrator if a company-scoped service connection fits.
4. **Confirm the resolved schedule and timezone.** Confirm the date, time,
   recurrence, timezone, and delivery destination in plain business words via
   `instrukt company reply`, along with how the person can ask to list or
   cancel it.
5. **List, update, or cancel schedules on request.**
   - List tasks via the runtime's native list-scheduled-tasks primitive,
     filtering to `[<canonical-email>]` for a member's own schedules; a
     verified workspace administrator (`admin=true`) may inspect all member and
     `[company]` schedules, including for offboarding audits.
   - Delete or replace only schedules belonging to the requesting member — or
     any schedule when requested by a verified workspace administrator — via
     the runtime's native delete and schedule primitives, and confirm the
     outcome via `instrukt company reply`.

## Outputs

A scheduled task created, listed, updated, or deleted via the runtime's native
scheduling primitives with `[<canonical-email>]` (or `[company]`) ownership
tagging, or a company-wide routine proposal routed for workspace administrator
approval via `company/procedure/assistance` Step 3, confirmed in plain business
words via `instrukt company reply`.

## Recovery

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
