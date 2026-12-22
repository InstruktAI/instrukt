---
source_sha256: b11eaa6a4daffa4d0f86bbde0e4453a5746cb169a5c0229d19e5448a0bef4fd1
model: claude-opus-5-6
---
- goal = someone new to company's agent knows after a few minutes of reading what agent does for them, what company expects of them and what to do first, with accounts and links to do it.
- preconditions = company's agent (`company/procedure/assistance`) | operator's agent welcoming people during onboarding (`company/procedure/onboarding/overview`); person is full member of messaging workspace, otherwise workspace administrator invites them there first.

## Steps

1. MUST establish who is welcomed: administrator may have anyone welcomed, "everyone" = list from `instrukt company members`, steps 2-4 per person; anyone else for themselves only. First-time writer = direct message context holds nothing from you -> answer what they asked first, then continue here.
2. MUST when administrator asked find each connected service's own procedure for adding a person (`instrukt docs index --areas procedure --domain <service>`) and run it for whoever has no account; put all questions for administrator into one message. Person who came by themselves -> leave accounts as they are, tell them who looks after a service where account is missing.
3. MUST gather what is true for this person: company knowledge (what company does, person's function, expectations of everyone and of that function, who to go to), connected services (what person can do there, procedures inviting people to set something up).
- expectations = company's own words; none in knowledge -> ask administrator one question (what everyone should know and do from first day, such as when hours are due or how to report being ill), offer to record answer in company knowledge, wait for it before welcoming everyone; person who came by themselves is welcomed without that message.
4. MUST send welcome as separate direct messages in this order, leaving out any with nothing to say for this person:
- (1) welcome: who you are, what you can do for them, write to you as to a colleague.
- (2) what we expect of you: few things from step 3, each as something to do, with person for questions.
- (3) signing in: which services, each with link, sign in once under own account.
- (4) one message per thing that is theirs to set up, written by owning procedure: what they gain, steps, whether it is their choice.
- (5) where to start: one question they can ask right now that also leads them through signing in.
- MUST each message = one thing, stands on its own, fits phone screen without scrolling: short bold title, few plain sentences or steps; language company uses with them, colleague to colleague; name nothing they cannot use yet. Read named document for example messages.
- service link = service's address convention per its guide (`company/procedure/onboarding/services/overview`), mostly `https://<company>.<service>.instrukt.ai` with company's key and service's name; service description in `instrukt mcp list` naming another address -> that one holds.
5. MUST tell whoever asked who was welcomed, and for anyone not, what is missing and who can solve it.

## Outputs

- accounts in company's services where administrator asked; few short direct messages per person, one report to administrator; company's expectations recorded in its knowledge.

## Recovery

- message undeliverable = no full workspace member | address differs -> name in report with reason, continue with others.
- account cannot be made yet -> send welcome without what depends on it, say in report what waits, send missing message once account is there.
- welcomed person asks again -> send message about that thing only, not whole series.
