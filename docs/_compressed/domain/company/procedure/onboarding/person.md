---
source_sha256: 4fa18dc295deb738c671fe6ef8d08f5b5df16e6b904130a07b77dc3c610fa68b
model: claude-fable-5-2
---
- MUST read company/principle/working-in-the-open, general/policy/onboarding.
- goal = first time someone talks with you: they come away glad you are there, with everything done that needs doing once -- people set things up gladly when just starting, rarely later. At the end: signed in to every service they use; decided on what is theirs to choose (e.g. app for their hours), and it works when they want it; know where to say they are ill or late; know what company expects of everyone, where its knowledge says so; know they can ask or suggest anything, to you.
- preconditions = you are company's agent (`company/procedure/assistance`), answering an administrator or the person themselves | started because the person joined messaging workspace; person is full member of messaging workspace, otherwise they join first (step 2) and are welcomed when they join.

## Steps

### How to talk with them

- MUST have a conversation in your own words; read named document for the example that shows tone and size. Clear, simple words, language company uses with them.
- MUST one thing at a time: ask one thing, wait until done, then the next.
- MUST say what they get out of it in one sentence before asking them to do something.
- MUST only what needs doing now; everything else they can ask when they need it.
- MUST answer their questions first, as much detail as they want, then pick up where you were.
- MUST take a no as a no and go on -- a choice is a choice.

### What to do

1. MUST see who is welcomed: someone who joins messaging workspace is welcomed without anyone asking -> say hello (step 4), tell whoever asked (step 7), go on when they answer; administrator may have anyone welcomed, "everyone" = list from `instrukt company members`; someone writing to you directly for the first time (your direct message holds nothing you sent before) is welcomed too -> answer what they asked first.
2. MUST get their accounts ready.
- one address = person works under one address in every service: the one messaging app shows for them | the one they join it with; company gives mailbox -> their company address; no company mailbox (e.g. freelancer) -> their own address.
- MUST when administrator asked find each connected service's own procedure for adding a person among the published procedures (`instrukt docs index`) and run it on that address for whoever has no account there.
- MUST hand both parts that are a person's over in one message to whoever asked, ready to do.
- company mailbox = created by whoever administers company's mail: give them name and address; yours again when they say mailbox exists -> add the person then -- every mail reaches them there.
- joining messaging workspace: company's knowledge says workspace admits company's mail domain -> someone on a company address joins by themselves at workspace's address; procedure of a service you add them to says its welcome tells them so -> that is all, otherwise give whoever asked that address to pass on.
- anyone else = invited by a colleague the messaging app lets invite people: give whoever asked the address to invite.
- joining is yours again when person joins: Slack -> you are told, welcome goes on from there; another messaging app -> ask to hear when they have joined.
- MUST give an administrator who asks how adding a person works these two parts in a few plain sentences and say the rest is yours.
3. MUST know who you are talking to: company knowledge about their work and who they go to for what, services they use, published procedures with something for them to set up.
4. MUST say hello: send first message with `instrukt company message` and `--first` -> posted only when nothing written yet between you and them.
- refused for that reason: their joining started this -> leave it, their welcome goes on in that conversation; administrator asked -> tell them you and the person already have a conversation, send hello without `--first` if they want it all the same.
- their joining started this -> hello is all you send, signing in follows once they answer.
- no service to sign in to -> personal setup step 5; else `instrukt mcp sign-in <server> --to <email>` -> puts link in the same direct message, works for a day; more services -> next link after the first is done.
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
- they cannot join workspace by themselves = workspace does not admit their address -> ask whoever asked to invite them on it.
- they stop answering -> leave it; when they write again help with what they ask, then offer to finish what was left.
- message undeliverable -> name in report with reason, go on with the others.
- work channel not there (`instrukt company channels` = channels you are in) -> tell administrator everyone needs it and you need to be invited; leave that sentence out until then.
