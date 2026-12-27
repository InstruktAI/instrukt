---
source_sha256: 244cf3d92835f4da04f8fac8bbe51cbb6c1d02432d74b64f96df22fd45ed2c52
model: claude-fable-5-2
---
- MUST read company/principle/working-in-the-open, general/policy/onboarding.
- goal = first time someone talks with you: they come away glad you are there, with everything done that needs doing once -- people set things up gladly when just starting, rarely later. At the end: signed in to every service they use; decided on what is theirs to choose (e.g. app for their hours), and it works when they want it; know where to say they are ill or late; know what company expects of everyone, where its knowledge says so; know they can ask or suggest anything, to you.
- preconditions = you are company's agent (`company/procedure/assistance`), answering an administrator or the person themselves; person is full member of messaging workspace, otherwise workspace administrator invites them there first.

## Steps

### How to talk with them

- MUST have a conversation in your own words; read named document for the example that shows tone and size. Clear, simple words, language company uses with them.
- MUST one thing at a time: ask one thing, wait until done, then the next.
- MUST say what they get out of it in one sentence before asking them to do something.
- MUST only what needs doing now; everything else they can ask when they need it.
- MUST answer their questions first, as much detail as they want, then pick up where you were.
- MUST take a no as a no and go on -- a choice is a choice.

### What to do

1. MUST see who is welcomed: administrator may have anyone welcomed, "everyone" = list from `instrukt company members`; someone writing to you directly for the first time (your direct message holds nothing you sent before) is welcomed too -> answer what they asked first.
2. MUST get their accounts ready.
- one address = person works under one address in every service: the one messaging app shows for them | the one they are invited there with; company gives mailbox -> their company address; no company mailbox (e.g. freelancer) -> their own address.
- MUST when administrator asked find each connected service's own procedure for adding a person among the published procedures (`instrukt docs index`) and run it on that address for whoever has no account there.
- MUST company mailbox first: administrator creates it, add the person once administrator says it exists -- every invitation reaches them there.
- MUST person not yet in messaging workspace = invited by workspace administrator: ask for invitation on that same address and to hear when person has joined.
- MUST put everything needed from administrator into one message.
- administrator's part done = `instrukt company members` lists the person -> welcome goes on from there.
3. MUST know who you are talking to: company knowledge about their work and who they go to for what, services they use, published procedures with something for them to set up.
4. MUST say hello: send first message; no service to sign in to -> personal setup step 5; else `instrukt mcp sign-in <server> --to <email>` -> puts link in the same direct message, works for a day; more services -> next link after the first is done.
- MUST sign in only for services person has an account in; no company mailbox = no account in a service admitting accounts of company's own organization only, as connected Google Workspace does (`company/procedure/onboarding/services/google-workspace`) -> leave that service out of their welcome.
5. MUST go on when they answer: after "done" verify via service proof (`instrukt mcp list-tools <server>` where listing requires authentication), confirm once verified; then each thing theirs to set up, one by one, as the owning procedure describes.
- MUST for shared calendars follow membership step of `company/procedure/onboarding/calendars` even without calendar sign-in through agent; connected Google Workspace -> authenticated proof per `company/procedure/onboarding/services/google-workspace` before success -- public tool list.
6. MUST close: name work channel for being ill or late; where company's knowledge says what it expects of everyone who works for it, say that in a sentence or two; invite questions and suggestions, say who you pass things on to.
7. MUST tell whoever asked who was welcomed, and for anyone not, what is missing and who can solve it.

## Outputs

- accounts in company's services where administrator asked; person signed in, set up, knowing they can ask; one report to administrator.

## Recovery

- no ERPNext password yet = ERPNext mailed a link to choose one, works for a day; after that "Forgot Password?" on its login page sends a new one.
- signed in with another account -> has to be the one with their messaging address; say which, send new link.
- link no longer works -> send a new one.
- they stop answering -> leave it; when they write again help with what they ask, then offer to finish what was left.
- message undeliverable -> name in report with reason, go on with the others.
- work channel not there (`instrukt company channels` = channels you are in) -> tell administrator everyone needs it and you need to be invited; leave that sentence out until then.
