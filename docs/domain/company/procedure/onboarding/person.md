---
description: Welcome a person to working with the company's agent — get their accounts ready, send a few short messages with only what they need to do soon, sign them in everywhere at once, and invite them to ask anything.
activation_trigger: A workspace administrator says someone joins the company, or asks to welcome one person or everyone; a person writes to the company's agent directly for the first time, or a person answers their welcome.
visibility: local
---

# Welcome a Person — Procedure

## Required reads

- [company/principle/working-in-the-open](../../principle/working-in-the-open.md)

## Goal

Someone who is new to working with the company's agent knows after a minute of reading who
the agent is, the few things they need to do soon, and that they can simply ask for everything
else. They are signed in to every service they use, so no later question is held up by it.

## Preconditions

- You are the company's agent (`company/procedure/assistance`), answering an administrator or
  the person themselves. The welcome comes from the agent people will talk to, so that their
  answer reaches it.
- The person is a full member of the company's messaging workspace. Someone who is not yet is
  invited there by a workspace administrator first.

## Steps

1. **Establish who is welcomed.** An administrator may have anyone welcomed; for "everyone",
   take the list from `instrukt company members` and run steps 2 to 4 for each person. Anyone
   else is welcomed for themselves only. A person writes for the first time when their direct
   message with you holds nothing you sent before it. Answer what they asked first, then
   continue here.
2. **Get their accounts ready.** When an administrator asked, look for each connected
   service's own procedure for adding a person among the published procedures (`instrukt docs
   index`) and run it for whoever has no account there. Put everything you need to know from
   the administrator for this into one message. For a person who came by themselves, leave
   the accounts as they are; when one is missing, tell the person who looks after that
   service.
3. **Gather what is true for this person.** From the company's knowledge: what the company
   does, what this person's function is, what the company expects of everyone and of that
   function, and who to go to for what. From the connected services: what this person can do
   there, and which procedures invite people to set something up for themselves.

   Three expectations hold at every company, unless its knowledge says otherwise: what
   concerns others, such as not coming in today, is said in the work channel; hours are
   approved the same evening or the next morning, where the company records hours; and a
   planned absence is told to you as soon as it is known, so that you record it. The company's
   own expectations come with them. Name the work channel only when `instrukt company
   channels` shows it; when it is missing, tell the administrator once that everyone needs
   it, and leave that line out.
4. **Send the welcome.** Send these as separate direct messages, in this order, and leave out
   any that has nothing to say for this person:

   1. **Welcome.** Who you are and what you do for them, in two or three sentences.
   2. **What we count on you for.** The few things from step 3 that they need to know or do
      in their first days, each as something to do, with the person to go to for questions.
   3. **Sign in.** Which services they use, by name, and that they answer "ready" to receive
      a sign-in link for each. A link can only be made while they are in conversation with
      you, and works for ten minutes.
   4. **One message for each thing that is theirs to set up now**, written by the procedure
      that owns it. It says what they gain, the steps, and whether it is their choice.
   5. **Just ask.** The kinds of things they can always ask you, as three or four example
      questions that fit their work and that you can answer today, and an invitation to ask
      their first question now.

   This is the moment people are willing to set things up, so everything that needs doing
   once is done now. Everything that needs only knowing waits until they ask. Each message
   is about one thing, stands on its own, and fits on a phone screen without scrolling: a
   short bold title, then a few plain sentences or steps. Write in the language the company
   uses with them, as one colleague to another. Name nothing they cannot use yet. For
   example, for someone who installs heat pumps:

   ```
   **Welcome to Example Heating, Kim**
   I'm the company's assistant. You can write to me like you would to a colleague: I look things up, and I write things down for you, such as the hours you worked.
   ```

   ```
   **What we count on you for**
   • Not coming in today, or running late? Say so in #work, so everyone knows. You don't have to say why.
   • Your hours are in the same evening, or the next morning.
   • Planning time off? Tell me as soon as you know, and I'll write it down.
   Questions about any of this go to Robin.
   ```

   ```
   **Sign in once, and you're set**
   You use ERPNext, where your jobs and hours are. Answer "ready" when you have two minutes, and I send you your sign-in link. It works for ten minutes.
   ```

   ```
   **The rest you can just ask me**
   For example:
   • "Which jobs do I have this week?"
   • "What's the address of the Harbour Street job?"
   • "How do we report damaged material?"
   Maybe you already have a first question?
   ```

   Where a message links to a service, the link follows that service's address convention,
   which its guide states (`company/procedure/onboarding/services/overview`): most of the
   company's own services are at `https://<company>.<service>.instrukt.ai`, with the
   company's key and the service's name. Where a service's description in `instrukt mcp list`
   names another address, that one holds.
5. **Sign them in when they are ready.** When they answer the welcome, ask every service they
   use for its tools at the same time (`instrukt mcp list-tools <server>`). Each one they are
   not signed in to sends them its link in a direct message, so all links arrive together.
   Someone who wrote to you by themselves is there already: do this right after the welcome,
   without waiting for "ready", and leave that line out. Tell them in one sentence when every
   service is done. For a link that ran out, offer a new one.
6. **Tell whoever asked.** Name who was welcomed, and for anyone who was not, what is missing
   and who can solve it.

## Outputs

- Accounts for the person in the company's services, where an administrator asked.
- A few short direct messages to each person, and one report to the administrator who asked.
- The person signed in to each service they use.

## Recovery

- **A sign-in is refused.** They used another account than the one with their messaging
  address. Name the address to use and send a new link.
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
