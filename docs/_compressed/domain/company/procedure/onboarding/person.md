---
source_sha256: 94b5ca5aea758e62a644739eaf13dfca499f5c5684b97b1c71c5f71bf80b3c5b
model: claude-opus-5-6
---
- MUST read company/principle/working-in-the-open.
- goal = someone new to company's agent knows after a minute of reading who agent is, the few things they need to do soon, and that they can simply ask for everything else; signed in to every service they use, so no later question is held up by it.
- preconditions = you are company's agent (`company/procedure/assistance`), answering an administrator or the person themselves -- welcome comes from the agent people will talk to, so their answer reaches it; person is full member of messaging workspace, otherwise workspace administrator invites them there first.

## Steps

1. MUST establish who is welcomed: administrator may have anyone welcomed, "everyone" = list from `instrukt company members`, steps 2-4 per person; anyone else for themselves only. First-time writer = their direct message with you holds nothing you sent before it -> answer what they asked first, then continue here.
2. MUST when administrator asked find each connected service's own procedure for adding a person among the published procedures (`instrukt docs index`) and run it for whoever has no account; put all questions for administrator into one message. Person who came by themselves -> leave accounts as they are, tell them who looks after a service where account is missing.
3. MUST gather what is true for this person: company knowledge (what company does, person's function, expectations of everyone and of that function, who to go to), connected services (what person can do there, procedures inviting people to set something up).
- expectations at every company unless its knowledge says otherwise = what concerns others, such as not coming in today, is said in the work channel; hours approved same evening | next morning where company records hours; planned absence told to you as soon as known so you record it; plus company's own. Name work channel only when `instrukt company channels` shows it; missing -> tell administrator once that everyone needs it, leave that line out.
4. MUST send welcome as separate direct messages in this order, leaving out any with nothing to say for this person:
- (1) welcome: who you are and what you do for them, two or three sentences.
- (2) what we count on you for: few things from step 3 they need to know or do in their first days, each as something to do, with person for questions.
- (3) sign in: services they use by name; they answer "ready" to receive a sign-in link for each -- a link can only be made while they are in conversation with you, works ten minutes.
- (4) one message per thing that is theirs to set up now, written by owning procedure: what they gain, steps, whether it is their choice.
- (5) just ask: three or four example questions that fit their work and you can answer today, invitation to ask their first question now.
- everything that needs doing once is done now -- this is the moment people are willing; everything that needs only knowing waits until they ask.
- MUST each message = one thing, stands on its own, fits phone screen without scrolling: short bold title, few plain sentences or steps; language company uses with them, colleague to colleague; name nothing they cannot use yet. Read named document for example messages.
- link to a service = its address convention per its guide (`company/procedure/onboarding/services/overview`), mostly `https://<company>.<service>.instrukt.ai` with company's key and service's name; service description in `instrukt mcp list` naming another address -> that one holds.
5. MUST when they answer the welcome ask every service they use for its tools at the same time (`instrukt mcp list-tools <server>`) -> each one not signed in to sends its link by direct message, all together; person who wrote by themselves is there already -> do this right after the welcome without waiting for "ready", leave that line out; tell them in one sentence when every service is done; link ran out -> offer a new one.
6. MUST tell whoever asked who was welcomed, and for anyone not, what is missing and who can solve it.

## Outputs

- accounts in company's services where administrator asked; few short direct messages per person, one report to administrator.

## Recovery

- sign-in refused = other account used than the one with their messaging address -> name the address to use, send new link.
- message undeliverable = no full workspace member | address differs -> name in report with reason, continue with others.
- account cannot be made yet -> send welcome without what depends on it, say in report what waits, send missing message once account is there.
- welcomed person asks again -> send message about that thing only, not whole series.
