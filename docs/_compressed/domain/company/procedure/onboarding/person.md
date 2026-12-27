---
source_sha256: d4d6d9e2c36f18af4bf3689d6e505f5ad0afb1de94528f44fc8d42eb0bb1010e
model: gpt-6.3-astra
---
- MUST read company/principle/working-in-the-open.
- goal = first time someone talks with you: they come away glad you are there, with everything done that needs doing once -- people set things up gladly when just starting, rarely later. At the end: signed in to every service they use; decided on what is theirs to choose (e.g. app for their hours), and it works when they want it; know where to say they are ill or late; know they can ask or suggest anything, to you.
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
2. MUST when administrator asked find each connected service's own procedure for adding a person among the published procedures (`instrukt docs index`) and run it for whoever has no account; put all questions for administrator into one message.
3. MUST know who you are talking to: company knowledge about their work and who they go to for what, services they use, published procedures with something for them to set up.
4. MUST say hello; no service sign-in -> personal setup step 5; else first message, then `instrukt mcp sign-in <server> --to <email>` -> puts link in the same direct message, works for a day; more services -> next link after the first is done.
5. MUST go on when they answer: after "done" verify via service proof (`instrukt mcp list-tools <server>` where listing requires authentication), confirm once verified; then each thing theirs to set up, one by one, as the owning procedure describes.
- MUST for shared calendars follow membership step of `company/procedure/onboarding/calendars` even without calendar sign-in through agent; connected Google Workspace -> authenticated proof per `company/procedure/onboarding/services/google-workspace` before success -- public tool list.
6. MUST close: name work channel for being ill or late, invite questions and suggestions, say who you pass things on to.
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
