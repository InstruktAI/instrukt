---
source_sha256: 87be104d8ceba76ca80f2ed53fc19287cd498bc8cd0e7640edd61538d3ce4358
model: gemini-4-neon
---
- goal = route reminders, follow-ups, and scheduled actions in company conversations to the right owner using live runtime scheduling primitives, keep personal schedules inspectable/cancellable per member, hold unattended authentication boundary plainly, and require workspace admin approval before creating company-wide recurring actions (`general/principle/agent-boundaries`, `general/principle/origin-routing`).
- preconditions = running as `company/procedure/assistance` in company conversation with platform-framed member envelope supplying speaker `email=<email>` and `admin=true` | `admin=false` (`system/policy/message-identity-headers`); access to runtime native scheduling primitives (scheduling, listing, deleting scheduled tasks) and `instrukt company reply`, `instrukt company message`, `instrukt company channels`, `instrukt company members`.

## Steps

1. MUST discern personal vs company ownership before scheduling: check company-ownership signals (reaches others: colleagues, team channel, customers, or suppliers; must outlive this chat for business continuity if speaker is away or leaves; mutates shared company state on a schedule; needs shared administrator visibility and control).
- none apply -> handle locally as personal work -- keep natural chat workflow intact.
- any applies -> MUST name signal plainly in business words and confirm company-owned routine vs personal; respect preference to keep personal whenever within personal scope.
2. MUST route by request kind using live scheduling capabilities:
- personal reminder | one-off action | personal recurring action -> schedule via runtime native scheduling primitive delivering back to requesting member (`instrukt company reply` in DM | `instrukt company message` to canonical email); MUST prefix task title with `[<canonical-email>]` (e.g. `[<canonical-email>] Weekly invoice check`) -- enables member listing/cancellation and offboarding audit.
- team reminder without action -> MUST verify target `#channel` reachable via `instrukt company channels`, schedule delivery to channel via runtime native scheduling primitive (posting via `instrukt company message`) with ownership title tag (`[#channel]` | `[<canonical-email>]`); for recurring team reminders needing no agent action, also mention chat platform's native `/remind` option.
- company-wide recurring action (reaches others | business-critical | mutates shared company state | needs shared admin control) -> MUST surface company ownership plainly; requires verified workspace admin approval (`admin=true`):
  - verified workspace admin (`admin=true`) -> MUST confirm cadence, timezone, target channel/recipients, and company-scoped service credentials, schedule via runtime native scheduling primitive tagged `[company]` in title, and record routine purpose, schedule, owner, and delivery destination in company knowledge per `company/procedure/assistance` Step 3 -- shared admin visibility.
  - non-admin (`admin=false`) -> NEVER create company-wide scheduled task before workspace admin approves; MUST route proposal (requester canonical email, action, cadence, timezone, target channel/recipients) through designated knowledge-review channel (default `#knowledge`, verified via `instrukt company channels`) | direct-message admin fallback per `company/procedure/assistance` Step 3 approval and closure flow; create scheduled task only during verified `admin=true` approval turn.
3. MUST hold unattended authentication boundary: unattended scheduled runs execute outside interactive speaker turn and can use team chat (`instrukt company message`, `instrukt company reply`) and company-scoped unattended MCP credentials, NEVER personal browser OAuth (`speaker_login: sign-in`); when requested scheduled action needs personal OAuth sign-in, state limit plainly before scheduling and offer plain timed reminder prompting interactive execution | direct to workspace admin if company-scoped connection fits.
4. MUST confirm resolved date, time, recurrence, timezone, delivery destination, and how to list or cancel in plain business words via `instrukt company reply`.
5. MUST handle list, update, or cancel requests:
- list tasks via runtime native list-scheduled-tasks primitive filtered to `[<canonical-email>]` for member's own schedules; verified workspace admin (`admin=true`) MAY inspect all member and `[company]` schedules, including offboarding audits.
- delete/replace only requesting member's own schedules (or any schedule on verified workspace admin request) via runtime native delete and schedule primitives; confirm outcome via `instrukt company reply`.

## Outputs

- scheduled task created, listed, updated, or deleted via runtime native scheduling primitives with `[<canonical-email>]` | `[company]` ownership tag, or company-wide routine proposal routed for workspace admin approval via `company/procedure/assistance` Step 3, confirmed in plain business words via `instrukt company reply`.

## Recovery

- requested action requires personal OAuth (`speaker_login: sign-in`) -> NEVER create failing unattended action; explain plainly unattended runs cannot use personal browser sign-in, offer reminder prompting interactive run | admin review of company-scoped connection.
- target `#channel` unreachable | not joined -> confirm via `instrukt company channels`, name unreachable channel plainly, ask person to invite company agent handle before scheduling delivery there.
- non-admin asks to modify/cancel another member's or company-wide schedule -> decline in one plain sentence and direct to workspace admin | route company-wide change proposal through Step 2 admin approval flow.
- missing | ambiguous timezone -> ask person to confirm intended timezone in plain words before creating schedule.
