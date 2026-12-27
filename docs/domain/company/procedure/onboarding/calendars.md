---
description: Set up and retire company calendars fed by business records and maintain access as people change roles.
activation_trigger: A company asks to publish records to shared calendars, change who sees them or stop publication, or a calendar member changes role or leaves.
visibility: local
---

# Shared Company Calendars — Procedure

## Required reads

- [general/policy/onboarding](../../../general/policy/onboarding.md)
- [general/policy/outward-projections](../../../general/policy/outward-projections.md)

## Goal

People see the right business dates in the calendars they use. Code publishes
changes from the business system even when nobody is talking to the agent.

## Preconditions

Work within the company and service authority of the request
(`general/principle/agent-boundaries`). For an existing calendar, go directly
to the relevant step after checking its recorded purpose and current access.
A personal welcome covers the person's own subscriptions. Changes to shared
access require the company's authorized administrator or an existing delegation.

## Steps

1. **Find the calendars.** Read company conventions and inspect the provider
   under the authorized account. Identify the owning organization, data owner,
   managers, groups, time zone and existing uses. For Google, use the calendar
   guidance in `company/procedure/onboarding/services/google-workspace`.
   Give the owner a proposed calendar for each distinct audience, with source
   records, qualifying conditions, visible details and removal rules. Resume
   when any undecided audiences, content and ownership are settled.
2. **Create or adopt.** Use the provider's authorized provisioning procedure.
   Before sharing an existing calendar, check what the new readers would see,
   including its history. Prefer a separate calendar when uses conflict. Bind
   by stable provider identity in protected configuration. Record which grants
   and entries the integration manages. Keep mappings off during setup.
3. **Prove access.** Check direct grants, nested groups, domain and public
   sharing. Give the directory administrator any unresolved group checks and
   resume from their verified membership result. Use authorized test identities
   and harmless data to prove an intended reader can read, an excluded person
   cannot see restricted details, and the designated publisher can perform
   the required event operations. Check what free/busy access reveals too.
4. **Preview privately.** Use the source application's documented publisher
   procedure. Verify company, source scope, destination, unattended identities
   and recovery contact. Show the authorized owner the publication window,
   counts of additions, changes and withdrawals, and representative final
   entries including dates, links, guests and notification effects. For example,
   an absence can show who is away and when while withholding the reason.
   Resolve discrepancies before enabling the selected mappings.
5. **Verify publication.** Check the initial result and a subsequent change
   against the source, including withdrawal and repeat processing with no
   duplicate. Exercise test changes in a sandbox. Record purpose, intended
   readers, planning conventions and where to correct records in company
   knowledge. Offer conversational access only where agreed, through
   `company/procedure/onboarding/service-connection` under each speaker's
   own account. Direct corrections to managed entries back to the source.
6. **Join, change role or leave.** Apply the approved role through the
   company's membership process. Remove obsolete group and direct access,
   check remaining paths and verify effective loss before closing the change.
   Preserve unrelated permissions. For a departure, transfer any ownership
   before account deletion and have the operator end the person's relevant
   sign-ins and pending requests. Verify revocation at the provider too.
   For a current member, offer only their entitled calendars. Help them add
   each chosen subscription and confirm it appears in their own calendar app.
   Hiding a calendar leaves access intact.
7. **Retire a mapping.** Stop new runs and settle work in flight. Check the
   owner's retention decision and preview cleanup while authorized access
   remains. Verify managed entries and grants removed or handed over as agreed.
   Preserve unrelated entries and adopted calendars. End dedicated grants
   after the last dependent mapping and verify access has ended.

## Outputs

Report each calendar's publication, access and subscription results separately
to the authorized requester. Name outstanding work and who can resolve it.

## Recovery

- Missing publisher, provisioning tool or permission proof means setup is
  incomplete. Keep the affected mapping inactive and report the missing
  capability to the operator. Continue independent setup.
- On unexpected sharing, pause affected publication, contain existing exposure
  within authority and raise it privately with the responsible owner. Recheck
  access and preview before resuming.
- On expired authorization, use the provider's renewal procedure for that
  identity. Recheck destination access and reconcile missed changes before
  reporting recovery.
