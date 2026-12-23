---
description: How a developer chooses models, effort and fallback order for each role and keeps account routing intact across upgrades.
---
# Agent Selection — Spec

## What it is

The developer sets a role's model choices in one place, the role entry in
`agents.yaml`. Procedures identify roles. Changing a model or its reasoning
effort requires editing only that entry. A todo describes work and has no
selection input. Direct capability-free calls have a separate contract in
`project/instrukt/spec/feature/screening/capability-free-calls`.

## Canonical fields

### File and selection inputs

| Field | Meaning |
| --- | --- |
| `default.candidates` | Ordered fallback list for a role without a list of its own. |
| `roles.<role>.candidates` | The role's complete ordered list. |
| Candidate `profile` | A name in `profiles`. Multiple names can address distinct accounts of the same kind. |
| Candidate `model` | Nonblank native model name. |
| Candidate `effort` | The reasoning setting in the harness's supported vocabulary. Omission leaves effort unspecified where the harness supplies it. |
| Candidate settings | Typed native settings alongside the model, including `serviceTier` where supported. ACP carries scalar native values under `options`. |
| Candidate `company_only` | When true, only a company home explicitly routing to this profile can use the candidate. |
| `profiles.<name>` | The existing provider `instance` and harness `kind` that determine account identity and supported settings. |

The same entries carry class, grants and App references under
`project/instrukt/spec/feature/configuration/roles-and-capabilities` and
`project/instrukt/spec/feature/work/github-apps`. Selection leaves the
assigned role and those identities intact.

For ordinary starts, read candidates in list order, skipping company-only
entries. A profile can recur after another profile. The model, effort and
settings travel together at every position.

### Company accounts

A home with an explicit account order under
`project/instrukt/spec/feature/configuration/company-homes` uses only those
profiles, in the home's order, taking each profile once. For each profile, it
takes the role's matching choices in role order; if the role lists no choice
for that profile, it falls back to matching choices in the effective
`default.candidates` in default order (without mixing default choices into a
profile the role already lists). This includes company-only choices; a user
override replacing `default.candidates` replaces that fallback list whole. If
neither the role nor `default.candidates` lists a choice for any of the home's
profiles, the candidate list for that home and role is empty. A home without an
account order uses ordinary selection.

### Order for a role that checks work

Work is checked by another provider than the one that made it whenever one is
available (`general/principle/verification-independence`). A new selection for
a role that checks work takes that role's candidates, moves those whose vendor
made the work to the end, and walks the result like any other order. The moved
candidates keep their order among themselves, as do the others. No candidate is
left out, so the maker's vendor does the check when no other is listed or
available. The vendor is the company that makes a model, apart from the
profile, provider instance and harness that reach it.

| Question | Answer |
| --- | --- |
| Which roles check work | Those whose `can` names the `review` bundle (`project/instrukt/spec/feature/configuration/roles-and-capabilities`). Every other start keeps the plain order. |
| Whose model a candidate is | The company its model name shows by family, such as `opus`, `gpt` or `gemini`; else the name's `vendor/` prefix; else the company whose own models the harness serves. |
| Who made a todo's work | The session that reserves the attempt, which holds the todo's claim. |
| Who made commits the runner has reviewed | The sessions named in the `Session:` trailers of the commits from the requested base to the requested head. |
| Who made commits an agent has reviewed | The session that runs `instrukt agents select`. |
| Several makers | Each of their vendors moves to the end. |
| An unknown maker | It moves nothing. A maker's session that cannot be read, or whose model and provider say nothing, is logged as `work_maker_unknown` and the start goes on. |


A maker's vendor is the one of the model its session runs on when the checker is
selected. instrukt derives it at that moment: no setting, stored fact or
argument carries it. A continued session keeps the selection it has until its
role's choices change
(`project/instrukt/spec/feature/runner/session-continuity`).


`instrukt agents select <role>` prints the choice a native start of the role
takes now, as a native assignment carries it: profile, kind, provider instance,
model, effort and native options. It reserves and records nothing.


### A change of a role's choices

What a role starts on in a home is its ordered candidates as that home reads
them, resolved to provider instance, model, effort and settings, and whether
the role checks work. The runner compares this at every wake-up with what it
recorded at the one before, for each role and for the default, on ordinary
starts and in each company home. A difference is a change of the role's
choices, whatever made it: an edit of `agents.yaml`, another account order in
a company home, or an upgrade that ships other defaults. An edit that leaves
the choices as they were is none, and neither is a mark on an account.

Each change is announced as `instrukt.agents.reconfigured`
(`project/instrukt/spec/domain/runner`), one event for each role and home.
The default stands for all roles without a list of their own. The running
sessions of the role follow
(`project/instrukt/spec/feature/runner/session-continuity`).

| Situation | What happens |
| --- | --- |
| The first wake-up on a new home | The choices are recorded; no session ran on earlier ones. |
| A home with wake-ups but no recorded choices | Every role is announced once, since what its sessions started on is unknown. |
| A role gains or loses its own list | Its choices compare with the default it had or now has. |
| A company home that is new to the computer | Its choices compare with those of ordinary starts. |
| A company home that is not admitted, or whose accounts cannot be read | What was recorded for it stays, and its choices are compared when they can be read again. The other homes are compared as usual. |
| No runtime is configured | Nothing is compared or recorded. |


<!-- planned:quota-failover-events -->

### An account that runs out

An account is a profile. It is out of quota while the marks instrukt sets by
itself (`project/instrukt/spec/feature/runner/session-continuity`) cover every
model configured on it; until then only the models they cover are out. A mark
a person sets is a choice and does not count.

Each time an account or one model of it runs out, that is announced as
`instrukt.agents.exhausted`, and when it has quota again as
`instrukt.agents.restored` (`project/instrukt/spec/domain/runner`). The
announcement says what ran out or came back, not what to start on instead:
whoever reacts reads the role's choices then. The running sessions follow
(`project/instrukt/spec/feature/runner/session-continuity`).

| Situation | What is announced |
| --- | --- |
| A usage window is full, or a run ended on its quota | What is out now and was not announced as out. |
| The last model left on an account runs out | The account. |
| A model announced on its own, while its whole account is out | Nothing: it counts as out until the account is not. |
| A mark is cleared by a later usage window, by a run that succeeded, or by a person | What has quota again. |
| A mark lapses at its reset | What has quota again, at the next wake-up. |
| A run ends on a quota announced before | The account or model, again, naming the session whose run it was. It concerns that session alone. |
| No runtime is configured | Nothing. |

<!-- /planned:quota-failover-events -->

### Shipped defaults and upgrades

Preparing a task can select a session. Executing it preserves that
session's selection. The shipped role map has no separate task executor.
A retained override for an earlier execution role supplies no choice or
grants to the preparer. Conversion preserves the user's overrides and
the meaning of past assignments.

The program ships profiles and role entries. The optional file overlays
`profiles`, `roles` and `bundles` by key. Omitted fields on a shipped entry
retain the shipped field. An effective role without candidates inherits the
entire effective default list, as does an unlisted role. Each supplied list
replaces a list whole. A role taking its list from the default follows later
edits to that default. Revision-checked edits and reduction to overrides
belong to `project/instrukt/spec/feature/configuration/configuration-editing`.

Schema versions below the current floor (`schema_version: 5`) are refused
fail-closed with upgrade guidance (`UPGRADING.md`); schema versions above the
current floor are refused directing the operator to upgrade `instrukt`.

### Validation and inspection

Validate the merged document as a whole. Require a supported schema version,
known kinds, declared profiles, nonempty lists with ordinary choices and
kind-valid effort and native settings. Reject unknown fields and malformed or
null candidate values. Open model names need no catalogue entry. The
hand-maintained agents editor schema offers suggestions. Runtime acceptance
is separate from shape validation. Report roles lacking an installed
procedure subject to the reserved roles in
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.

`instrukt config show agents` shows each role's effective list, including
inherited choices, the default, profiles, classes, expanded grants and App
references. `instrukt agents list` shows profiles and effective choices.
Inspection exposes no credentials. ACP discovery and account setup follow
`project/instrukt/spec/feature/configuration/configuration-skill`.

### Selection consumers

For eligibility and session continuity see
`project/instrukt/spec/feature/runner/session-continuity`, for dispatch
outcomes `project/instrukt/spec/feature/runner/work-dispatch` and for
provider translation `project/instrukt/spec/feature/runtime/adapter`.

## Use cases

### UC-AS1: Change model choice without editing a procedure

```gherkin
Given a developer uses two accounts and has a procedure with a named role
When they give the role an ordered choice of models that returns to the first account after the second
Then the effective choices show each model with its account and reasoning setting in that order
And later selections follow that order without changing the procedure
And an unlisted role uses the default choices
```

### UC-AS2: Exhaust one ready profile before trying the next (retired)

### UC-AS3: Configure a new model name within the harness shape

```gherkin
Given a developer enters a model name absent from the editor's suggestions
When the candidate uses a declared profile and valid effort and settings for its harness
Then validation accepts that model name
But malformed settings or unsupported effort produce findings
And configured roles with no installed procedure are reported
```

### UC-AS4: Receive new defaults while keeping one's own choices

```gherkin
Given a developer overrides the model choices of one shipped role
When work starts for that role and for a shipped role they left untouched
Then the first starts with the developer's choice
And the second starts with its shipped choice
```

### UC-AS5: Check a harness before creating a thread and contain quota marking (retired)

### UC-AS6: Have work checked by another provider than made it

```gherkin
Given a person lists reviewers in one order that starts with the provider the todo's owner runs on
When the owner has its work checked
Then the check starts with the first listed reviewer of another provider
And with no other provider available, the owner's own provider does the check
And a role that makes work still starts with the first choice listed
```

## Known caveats

- A session reports the model it runs on now. After its model changes, that can
  be of another vendor than the model that made the work.

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](roles-and-capabilities.md)
- [project/instrukt/spec/feature/configuration/owned-files](owned-files.md)
- [project/instrukt/spec/feature/configuration/configuration-skill](configuration-skill.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
