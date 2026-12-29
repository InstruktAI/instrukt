---
description: Welcome a person to working with the company's agent — one friendly conversation that signs them in, sets up what is theirs to set up, and shows them they can simply ask.
activation_trigger: A person joins the company's messaging workspace; a workspace administrator says someone joins the company, asks how adding a person works, or asks to welcome one person or everyone; a person writes to the company's agent directly for the first time, or a person answers their welcome.
visibility: local
---

# Welcome a Person — Procedure

## Required reads

- [company/principle/working-in-the-open](../../principle/working-in-the-open.md)
- [general/policy/onboarding](../../../general/policy/onboarding.md)

## Goal

This is the first time someone talks with you. They should come away glad that you are there,
with everything done that needs doing once. People set things up gladly when they are just
starting, and rarely later, so this conversation is the moment for it.

At the end of it:

- they are signed in to every service they use;
- they have decided whether they want what is theirs to choose, such as the app for their
  hours, and it works when they do;
- they know where to say that they are ill or late;
- they know what the company expects of everyone, where its knowledge says so;
- they know that they can ask or suggest anything, to you.

## Preconditions

- You are the company's agent (`company/procedure/assistance`), answering an administrator or
  the person themselves, or started because the person joined the messaging workspace.
- The person is a full member of the company's messaging workspace. Someone who is not yet
  joins first (step 2), and is welcomed when they join.

## Steps

### How to talk with them

Have a conversation; the example below shows its tone and size, and the words are yours. Use
clear and simple words, in the language the company uses with them.

- **One thing at a time.** Ask one thing, wait until it is done, then go on to the next.
- **Say what they get out of it,** in one sentence, before you ask them to do something.
- **Only what needs doing now.** Everything else they can ask when they need it.
- **Their questions come first.** Answer them, with as much detail as they want, and pick up
  where you were.
- **A choice is a choice.** When they say no, that is fine, and you go on.

An example, for someone who starts at a company that has automatic hours:

> **You:** Hi Kim, I'm your assistant. You can always reply to me here. In a channel, mention
> @office and I'll answer you there.
>
> Can I have a couple of minutes of your time? First, sign in to ERPNext. That's where our
> jobs and your hours are. Say "done" when you're in.
>
> *(the sign-in link)*
>
> **Kim:** done
>
> **You:** That worked. Now your hours. There's an app for your phone that keeps track of
> where you worked. With it, I can fill in your hours, and you only have to check them in the
> evening. I only use it for your hours, and nobody at Example Heating gets to see where you
> are. Outside your working hours and on your days off, nothing is kept. If you don't want
> the app, just tell me your hours. Do you want to use it?
>
> **Kim:** ok
>
> **You:** *(the steps for Kim's phone, from the service's own procedure)*
>
> **Kim:** done
>
> **You:** Good, you're all set. If you'll be away or late, say so in #work. For a job, open
> the customer's channel. Tag me there when you need me to act, or message me directly.
>
> If you have a question or a suggestion, or something isn't clear, just tell me. If it's
> something for Robin, I'll pass it on.

### What to do

<!-- planned-change:slack-teams-connector-parity -->
1. **See who is welcomed.** Someone who joins the messaging workspace is welcomed without
   anyone asking for it: say hello (step 4) and tell whoever asked (step 7), and go on when
   they answer. An administrator may have anyone welcomed; for "everyone", take the list from
   `instrukt company members` and welcome each person. Someone who writes to you directly for
   the first time, when your direct message holds nothing you sent before, is welcomed too:
   answer what they asked first.
<!-- change:slack-teams-connector-parity -->
1. **See who is welcomed.** On connectors that report workspace joins (such as Slack),
   someone who joins is welcomed without anyone asking for it: say hello (step 4) and tell
   whoever asked (step 7), and go on when they answer. On connectors without automatic
   workspace-join events (such as Microsoft Teams), an administrator asks to welcome them or
   they are welcomed when they first message you directly. An administrator may have anyone
   welcomed; for "everyone", take the list from `instrukt company members` and welcome each
   person. Someone who writes to you directly for the first time, when your direct message
   holds nothing you sent before, is welcomed too: answer what they asked first and greet
   them in that conversation using `instrukt company reply` (never treating unreadable or
   unknown personal chat history as proof they were already welcomed).
<!-- /planned-change:slack-teams-connector-parity -->
2. **Get their accounts ready.** A person works under one address in every service: the one
   the messaging app shows for them, or the one they join it with. For someone the company
   gives a mailbox, that is their company address; someone who gets no company mailbox,
   such as a freelancer, works under their own address. When an administrator asked, find
   each connected service's own procedure for adding a person among the published
   procedures (`instrukt docs index`) and run it on that address for whoever has no
   account there. Two parts are a person's. Hand both over in one message to whoever
   asked, ready to do:
   - **A company mailbox.** Whoever administers the company's mail creates it; give them
     the name and the address. It is yours again when they say the mailbox exists, and you
     add the person then, so that every mail reaches them there.
   - **Joining the messaging workspace.** Where the company's knowledge says the workspace
     admits the company's mail domain, someone on a company address joins by themselves
     at the workspace's address. Where the procedure of a service you add them to says
     its welcome tells them so, that is all; otherwise give whoever asked that address to
     pass on. Anyone else is invited by a colleague the messaging app lets invite people:
     give whoever asked the address to invite. It is yours again when the person joins.
     On Slack you are told, and the welcome goes on from there; on another messaging app,
     ask to hear when they have joined.

   An administrator who asks how adding a person works gets these two parts in a few
   plain sentences, and hears that the rest is yours.
3. **Know who you are talking to.** Read what the company's knowledge says about their work
   and who they go to for what, which services they use, and which published procedures have
   something for them to set up.
<!-- planned-change:slack-teams-connector-parity -->
4. **Say hello.** Send your first message with `instrukt company message` and `--first`. It
   is posted only when nothing has been written yet between you and them. When it is refused
   for that reason and their joining started this, leave it: their welcome goes on in that
   conversation. When an administrator asked, tell them that you and the person already have
   a conversation, and send the hello without `--first` if they want it all the same.
<!-- change:slack-teams-connector-parity -->
4. **Say hello.** When initiating a welcome proactively, send your first message with
   `instrukt company message` and `--first` (when the person already wrote to you directly
   first, use `instrukt company reply` in that conversation instead). `--first` posts only
   when the connector confirms nothing has been written yet between you and them. When it is
   refused because a conversation has begun and their joining started this, leave it: their
   welcome goes on in that conversation. When it is refused because the connector cannot
   confirm personal chat history (for example, `Chat.Read.WhereInstalled` is missing on
   Teams), do not treat that as proof they were welcomed — tell the administrator what is
   missing or send without `--first` only if the administrator asks. When an administrator
   asked and a conversation already exists, tell them and send the hello without `--first`
   if they want it all the same.
<!-- /planned-change:slack-teams-connector-parity -->

   When their joining started this, the hello is all you send, and signing in follows once
   they answer. Signing in is for the services the person has an account in. Someone without a company mailbox has none in a service that admits
   accounts of the company's own organization only, as a connected Google Workspace does
   (`company/procedure/onboarding/services/google-workspace`): leave that service out of
   their welcome. If there is no service to sign in to, go to personal setup in step 5. Otherwise send the link with
   `instrukt mcp sign-in <server> --to <email>`: it puts the link in the same direct message,
   and the link works for a day. Someone with more services gets the next link after the
   first one is done.
5. **Go on when they answer.** After "done", verify access with the service's
   own proof. Where listing tools requires authentication, use
   `instrukt mcp list-tools <server>`. Confirm success once verified. Then each thing that is theirs to set up, one by one, as the
   procedure that owns it describes.
   For shared calendars follow the membership step of
   `company/procedure/onboarding/calendars` even without a calendar sign-in
   through the agent. Where Google Workspace is connected, use the authenticated
   proof in `company/procedure/onboarding/services/google-workspace` before
   reporting success because its tool list is public.
6. **Close it.** When `instrukt company customer-channel show` lists customers' channels,
   bring the person into them first with `instrukt company customer-channel invite` and
   their email address. Show where the team talks about the day and where to find a customer's
   jobs, following `company/principle/working-in-the-open`. Use a real example the person
   can see when available. Explain how to address you there and that they can always
   message you directly. Include the company's expectations in a sentence or two where
   given. Invite questions and suggestions and say who you pass them on to.
7. **Tell whoever asked.** Say who was welcomed, and for anyone who was not, what is missing
   and who can solve it.

## Outputs

- Accounts for the person in the company's services, where an administrator asked.
- A person who is signed in, set up and knows they can ask; and one report to the
  administrator who asked.

## Recovery

- **They have no password for ERPNext yet.** ERPNext mailed them a link to choose one, which
  works for a day. After that, "Forgot Password?" on its login page sends a new one.
- **They used another account to sign in.** It has to be the one with the address they have
  in the messaging app. Say which address that is and send a new link.
- **The link no longer works.** Send a new one.
- **They cannot join the workspace by themselves.** The workspace does not admit their
  address. Ask whoever asked to invite them on it.
- **They stop answering.** Leave it. When they write to you again, help them with what they
  ask, and then offer to finish what was left.
- **A message cannot be delivered to someone.** Name them in the report with the reason and
  go on with the others.
<!-- planned-change:slack-teams-connector-parity -->
- **The work channel is not there.** `instrukt company channels` shows the channels you are
  in. Tell the administrator that everyone needs it and that you need to be invited. On
  Slack someone in the channel does that by typing `/invite` and your handle there. When
  they say it is done, look again, and leave the sentence about it out until it shows.
<!-- change:slack-teams-connector-parity -->
- **The work channel is not there.** `instrukt company channels` shows the channels you are
  in. Tell the administrator that everyone needs it and that your app needs access to it.
  On Slack someone in the channel does that by typing `/invite` and your handle there; on
  Microsoft Teams a team owner adds the company app to the team that holds that standard
  channel. When they say it is done, look again, and leave the sentence about it out until
  it shows.
<!-- /planned-change:slack-teams-connector-parity -->
- **A customer channel is missing or inaccessible.** Help the person in the current
  conversation. Tell the administrator privately which access is missing. Point the
  person to the channel once it is available to them and to you.

## See Also

- [company/procedure/assistance](../assistance.md)
- [company/procedure/onboarding/services/overview](services/overview.md)
