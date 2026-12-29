---
description: Set up a customer's internal channel when someone asks for it, bring in the colleagues who belong there, and say who still lacks access.
visibility: local
---
# Customer Channels — Procedure

## Required reads

- [company/principle/working-in-the-open](../principle/working-in-the-open.md)

## Goal

A customer has one channel inside the company, the right people are in it, and
whoever asked knows what happened.

## Preconditions

- Someone asks for a customer's channel, asks who is missing from one, or a new
  colleague is brought in (`company/procedure/onboarding/person`). A conversation
  about a customer's work, a new customer or a new project is no request. You may
  offer a channel there, and wait for a yes.
- The company's knowledge may say who can ask, which customers get a channel and
  how it is named. Where it says nothing, any member may ask for any customer.

## Steps

1. **Know which customer.** Look the customer up in the service that keeps the
   company's customers, with the access of the person who asks. A project leads to
   its customer. When more than one fits, ask, and name what tells them apart. You
   then have the reference the commands take: `<service>:<id>`, the service as
   `instrukt mcp list` names it and the identifier the customer's record has there.
   Always use that same reference. A name is none.
2. **Look before you make one.** `instrukt company customer-channel show` with the
   customer's reference tells you whether there is a channel. When there is, that is
   the answer: go to step 4. The `-h` of each command here says how to give it what
   it needs.
3. **Set it up.** Form the name as the company's knowledge says; otherwise use
   the customer's everyday name, with the place when two customers share it. Run
   `instrukt company customer-channel ensure` with the reference and the name. The
   colleagues the company chose are invited with it.

   When the name is taken, nothing was made. Tell the person which channel has
   the name and ask whether it is this customer's. Ask a workspace administrator
   when they are not sure. Have the same command adopt that channel only after a
   person who knows said yes: two customers can have the same name.
4. **Say what happened.** Name the channel, whether it is new, and who is not in it
   yet with what stands in the way. Someone may have left on purpose, so bring in
   the people missing from a channel that was there already only when that is
   what was asked, with `instrukt company customer-channel invite`.
   What only a workspace administrator can solve goes to one of them in a direct
   message, ready to do.
5. **Keep access to the channel apart from access to the work.** Being in it opens
   no records and no files. Someone who needs those gets them the way the company
   gives them, under their own sign-in.

## Outputs

- One channel for the customer, and an answer that names it and whoever is not in
  it yet.

## Recovery

<!-- planned-change:slack-teams-connector-parity -->
- **Customer channels are off, or the messaging app lacks a permission for them.**
  Tell a workspace administrator what it would give the company, that everyone in
  the workspace can find and read such a channel, and that their operator can turn
  it on. Tell the person who asked that you did.
- **The messaging app does not let you create a channel.** Ask a workspace
  administrator to create it, public, under the name you give them, and adopt it
  once they say it is there.
<!-- change:slack-teams-connector-parity -->
- **This connector does not support customer channels (for example, Microsoft
  Teams).** Tell the person plainly that automatic customer-channel provisioning
  is not supported on this messaging app, and do not tell them an operator can
  simply enable a setting or create a public channel for adoption.
- **Customer channels are off, or the messaging app lacks a permission for them
  on a supporting connector (such as Slack).** Tell a workspace administrator
  what it would give the company, that everyone in the workspace can find and
  read such a channel, and that their operator can turn it on. Tell the person
  who asked that you did.
- **A supporting messaging app does not let you create a channel.** Ask a
  workspace administrator to create it, public, under the name you give them,
  and adopt it once they say it is there.
<!-- /planned-change:slack-teams-connector-parity -->
- **The channel cannot be used.** The command names every reason. Post nothing in it
  and invite nobody. An archived one is restored by a workspace administrator.
  When it is private, shared, or has someone from outside in it, tell an
  administrator privately what you found: whether it changes or the customer gets
  another channel is theirs to decide. Go on helping the person where they asked.
- **The recorded channel cannot be found.** Ask a workspace administrator to look.
  Only when they say it is gone, run `instrukt company customer-channel forget` for
  that customer and set up another.
- **The reference changed**, because two customers were merged or a record got
  another identifier. Forget the channel under the old reference and adopt it
  under the new one.
- **People were invited, but who is in is not confirmed.** Run `show` again before
  you report.

## See Also

- company/procedure/assistance
- company/procedure/onboarding/person
