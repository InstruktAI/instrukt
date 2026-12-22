---
description: Welcome a person to working with the company's agent — get their accounts ready, then send a few short messages, each about one thing — who the agent is, what the company expects of them, signing in, what is theirs to set up, and where to start.
activation_trigger: A workspace administrator says someone joins the company, or asks to welcome one person or everyone; or a person writes to the company's agent directly for the first time.
visibility: local
---

# Welcome a Person — Procedure

## Goal

Someone who is new to working with the company's agent knows after a few minutes of reading
what the agent does for them, what the company expects of them, and what to do first, and has
the accounts and links to do it.

## Preconditions

- You are the company's agent (`company/procedure/assistance`), or the operator's agent
  welcoming a company's people during onboarding (`company/procedure/onboarding/overview`).
- The person is a full member of the company's messaging workspace. Someone who is not yet is
  invited there by a workspace administrator first.

## Steps

1. **Establish who is welcomed.** An administrator may have anyone welcomed; for "everyone",
   take the list from `instrukt company members` and run steps 2 to 4 for each person. Anyone
   else is welcomed for themselves only. A person writes for the first time when the context
   of their direct message holds nothing from you. Answer what they asked first, then
   continue here.
2. **Get their accounts ready.** When an administrator asked, look for each connected
   service's own procedure for adding a person (`instrukt docs index --areas procedure
   --domain <service>`) and run it for whoever has no account there. Put everything you need
   to know from the administrator for this into one message. For a person who came by
   themselves, leave the accounts as they are; when one is missing, tell the person who looks
   after that service.
3. **Gather what is true for this person.** From the company's knowledge: what the company
   does, what this person's function is, what the company expects of everyone and of that
   function, and who to go to for what. From the connected services: what this person can do
   there, and which procedures invite people to set something up for themselves.

   Expectations are the company's own words. When its knowledge holds none, ask the
   administrator one question: what everyone should know and do from their first day, such as
   when hours are due or how to report being ill. Offer to record the answer in the company's
   knowledge, and wait for it before welcoming everyone. A person who came by themselves is
   welcomed without that message.
4. **Send the welcome.** Send these as separate direct messages, in this order, and leave out
   any that has nothing to say for this person:

   1. **Welcome.** Who you are, what you can do for them, and that they can write to you as
      they would to a colleague.
   2. **What we expect of you.** The few things from step 3, each as something to do, with
      the person to go to for questions.
   3. **Signing in.** Which services they have, each with its link, and that they sign in
      once under their own account.
   4. **One message for each thing that is theirs to set up**, written by the procedure that
      owns it. It says what they gain, the steps, and whether it is their choice.
   5. **Where to start.** One question they can ask you right now, chosen so that asking it
      also leads them through signing in.

   Each message is about one thing, stands on its own, and fits on a phone screen without
   scrolling: a short bold title, then a few plain sentences or steps. Write in the language
   the company uses with them, as one colleague to another. Name nothing they cannot use
   yet. For example, for someone who installs heat pumps:

   ```
   **Welcome to Example Heating, Kim**
   I'm the company's assistant. Ask me about your jobs, your hours or how we do things here, in your own words. I also write things down for you, such as the hours you worked.
   A few short messages follow, so you have everything in one place.
   ```

   ```
   **What we count on you for**
   • Your hours are in by the end of each week.
   • You tell us before eight if you are ill.
   • Material you take from the stock is noted the same day.
   Questions about any of this go to Robin.
   ```

   ```
   **Try this first**
   Ask me: "Which jobs do I have this week?" The first time, I send you a link to sign in. After that I remember you.
   ```

   A link to a service follows that service's address convention, which its guide states
   (`company/procedure/onboarding/services/overview`): most of the company's own services are
   at `https://<company>.<service>.instrukt.ai`, with the company's key and the service's
   name. Where a service's description in `instrukt mcp list` names another address, that
   one holds.
5. **Tell whoever asked.** Name who was welcomed, and for anyone who was not, what is missing
   and who can solve it.

## Outputs

- Accounts for the person in the company's services, where an administrator asked.
- A few short direct messages to each person, and one report to the administrator who asked.
- What the company expects of its people, recorded in its knowledge.

## Recovery

- **A message cannot be delivered to someone.** They are no full member of the workspace, or
  the address differs. Name them in the report with that reason and continue with the others.
- **An account cannot be made yet.** Send the welcome without what depends on it, and say in
  the report what waits. Send the missing message once the account is there.
- **Someone who was welcomed before asks again.** Send the message about the thing they ask
  about, not the whole series.

## See Also

- [company/procedure/onboarding/overview](overview.md)
- [company/procedure/assistance](../assistance.md)
- [company/procedure/onboarding/services/overview](services/overview.md)
