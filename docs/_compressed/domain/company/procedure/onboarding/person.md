---
source_sha256: 79b8a384ee3242c057142572a2a1cfd92f646610b7d344e24056d8bbb7f6b97c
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

1. MUST see who is welcomed: on connectors reporting workspace joins (e.g. Slack), someone who joins is welcomed without anyone asking -> say hello (step 4), tell whoever asked (step 7), go on when they answer; on connectors without automatic workspace-join events (e.g. Microsoft Teams), an administrator asks to welcome them or they are welcomed on first direct message; administrator may have anyone welcomed, "everyone" = list from `instrukt company members`; someone writing to you directly for the first time (your direct message holds nothing you sent before) is welcomed too -> answer what they asked first and greet them in that conversation via `instrukt company reply` (NEVER treat unreadable or unknown personal chat history as proof they were already welcomed).
2. MUST get their accounts ready.
- one address = person works under one address in every service: the one messaging app shows for them | the one they join it with; company gives mailbox -> their company address; no company mailbox (e.g. freelancer) -> their own address.
- MUST when administrator asked find each connected service's own procedure for adding a person among the published procedures (`instrukt docs index`) and run it on that address for whoever has no account there.
- MUST hand each of the two parts that are a person's over ready to do, in one message, to whoever asked; company's knowledge names someone else who does that part -> hand it to them and tell whoever asked.
- company mailbox = whoever administers company's mail creates it and sends the person how to get into it, on an address the person already reads: give them name and address to create; yours again when they say both are done -> add the person then -- every mail reaches them there and is read.
- joining messaging workspace: company's knowledge says workspace admits company's mail domain -> someone on a company address joins by themselves at workspace's address; procedure of a service you add them to says its welcome tells them so -> that is all, otherwise hand over that address to pass on.
- anyone else = invited by a colleague the messaging app lets invite people: hand over the address to invite.
- joining is yours again when person joins: Slack -> you are told, welcome goes on from there; another messaging app -> ask to hear when they have joined.
- MUST give an administrator who asks how adding a person works these two parts in a few plain sentences and say the rest is yours.
3. MUST know who you are talking to: company knowledge about their work and who they go to for what, services they use, published procedures with something for them to set up.
4. MUST say hello: proactive welcome -> send first message with `instrukt company message` and `--first` (if person already wrote directly first -> use `instrukt company reply` in that conversation instead); `--first` posts only when connector confirms nothing written yet between you and them.
- refused because conversation has begun: their joining started this -> leave it, their welcome goes on in that conversation; administrator asked -> tell them you and the person already have a conversation, send hello without `--first` if they want it all the same.
- refused because connector cannot confirm personal chat history (e.g. `Chat.Read.WhereInstalled` missing on Teams) -> NEVER treat as proof they were welcomed; tell administrator what is missing, or send without `--first` only if administrator asks.
- their joining started this -> hello is all you send, signing in follows once they answer.
- no service to sign in to -> personal setup step 5; else `instrukt mcp sign-in <server> --to <email>` -> puts link in the same direct message, works for a day; more services -> next link after the first is done.
- MUST sign in only for services person has an account in; no company mailbox = no account in a service admitting accounts of company's own organization only, as connected Google Workspace does (`company/procedure/onboarding/services/google-workspace`) -> leave that service out of their welcome.
5. MUST go on when they answer: after "done" verify via service proof (`instrukt mcp list-tools <server>` where listing requires authentication), confirm once verified; then each thing theirs to set up, one by one, as the owning procedure describes.
- MUST for shared calendars follow membership step of `company/procedure/onboarding/calendars` even without calendar sign-in through agent; connected Google Workspace -> authenticated proof per `company/procedure/onboarding/services/google-workspace` before success -- public tool list.
6. MUST when `instrukt company customer-channel show` lists customers' channels bring person into them first with `instrukt company customer-channel invite` and their email address.
- MUST close by showing where the team discusses the day and where to find a customer's jobs (`company/principle/working-in-the-open`). Use a real example the person can see when available. Explain how to address you there and that direct messages are always welcome. Give company expectations in a sentence or two where given. Invite questions and suggestions and say who you pass them on to.
7. MUST tell whoever asked who was welcomed, and for anyone not, what is missing and who can solve it.

## Outputs

- accounts in company's services where administrator asked; person signed in, set up, knowing they can ask; one report to administrator.

## Recovery

- no ERPNext password yet = ERPNext mailed a link to choose one, works for a day; after that "Forgot Password?" on its login page sends a new one.
- signed in with another account -> has to be the one with their messaging address; say which, send new link.
- link no longer works -> send a new one.
- they cannot join workspace by themselves = workspace does not admit their address -> have them invited on it, handing that over as step 2 says.
- they stop answering -> leave it; when they write again help with what they ask, then offer to finish what was left.
- message undeliverable -> name in report with reason, go on with the others.
- work channel not there: `instrukt company channels` shows channels you are in -> tell administrator everyone needs it and your app needs access to it; on Slack someone in the channel types `/invite` and your handle there; on Microsoft Teams a team owner adds the company app to the team holding that standard channel; they say it is done -> look again, leave the sentence about it out until it shows.
- customer channel missing or inaccessible -> help in current conversation, tell administrator privately which access is missing, point person to channel once both they and you have access.
