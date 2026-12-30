---
source_sha256: 92e099e255a1d6591b1891d7e85286ca6bd3376f3344b6eda9f024e73848b6fc
model: gemini-4-neon
---
- MUST read company/principle/working-in-the-open.
- goal = a customer has one channel inside company, right people in it, whoever asked knows what happened.
- request = someone asks for a customer's channel | who is missing from one | a new colleague is brought in (`company/procedure/onboarding/person`); conversation about a customer's work, new customer or new project = no request; MAY offer a channel there, then wait for a yes.
- company knowledge may say who can ask, which customers get a channel, how it is named; says nothing -> any member may ask for any customer.

## Steps

1. MUST know which customer: look up in service that keeps company's customers, with access of person who asks; project leads to its customer; more than one fits -> ask, naming what tells them apart. Reference = `<service>:<id>`, service as `instrukt mcp list` names it, id = identifier customer's record has there; always use that same reference; a name is none.
2. MUST look first: `instrukt company customer-channel show` with customer's reference; there is a channel -> that is the answer, step 4. `-h` of each command here says how to give it what it needs.
3. MUST set it up: name per company knowledge, otherwise customer's everyday name, with the place when two customers share it; run `instrukt company customer-channel ensure` with reference and name; colleagues the company chose are invited with it.
- name taken = nothing was made -> tell person which channel has the name, ask whether it is this customer's; not sure -> ask a workspace administrator; have the same command adopt that channel only after a person who knows said yes -- two customers can have the same name.
4. MUST say what happened: channel, whether new, who is not in it yet and what stands in the way.
- MUST bring in people missing from a channel that was there already only when asked, with `instrukt company customer-channel invite` -- someone may have left on purpose.
- what only a workspace administrator can solve -> one of them, direct message, ready to do.
5. MUST keep access to channel apart from access to the work: being in it opens no records and no files; someone who needs those gets them the way company gives them, under own sign-in.

## Outputs

- one channel for the customer, and an answer naming it and whoever is not in it yet.

## Recovery

- connector does not support customer channels (e.g. Microsoft Teams) -> tell person plainly automatic customer-channel provisioning is unsupported on this messaging app; NEVER tell them an operator can simply enable a setting or create a public channel for adoption.
- customer channels off | messaging app lacks a permission for them on a supporting connector (e.g. Slack) -> tell a workspace administrator what it would give company, that everyone in workspace can find and read such a channel, that their operator can turn it on; tell person who asked that you did.
- supporting messaging app does not let you create a channel -> ask a workspace administrator to create it, public, under the name you give; adopt once they say it is there.
- channel cannot be used (command names every reason) -> post nothing in it, invite nobody, go on helping the person where they asked; archived -> a workspace administrator restores it; private, shared or someone from outside in it -> tell an administrator privately what you found; whether it changes or customer gets another channel is theirs to decide.
- recorded channel not found -> ask a workspace administrator to look; only when they say it is gone run `instrukt company customer-channel forget` for that customer and set up another.
- reference changed (two customers merged | record got another identifier) -> forget channel under old reference, adopt under new one.
- people invited but who is in not confirmed -> run `show` again before you report.
