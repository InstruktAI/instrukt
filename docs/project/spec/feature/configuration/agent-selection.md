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

<!-- planned-change:simplify-core-config-and-fs-guards -->
A home with an explicit account order under
`project/instrukt/spec/feature/configuration/company-homes` uses only those
profiles, in the home's order, taking each profile once and preserving the
role's order of choices for it. This includes company-only choices.
If none match, the candidate list for that home and role is empty.
A home without an account order uses ordinary selection.
<!-- change:simplify-core-config-and-fs-guards -->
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
<!-- /planned-change:simplify-core-config-and-fs-guards -->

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

The upgrade boundary in `project/instrukt/spec/feature/configuration/owned-files`
converts older overrides against the defaults of their source format.
It resolves profile order and model chains with their original inheritance
before flattening the choices for each role and the default. It preserves
the first occurrence of each profile in an old order and the order, effort
and native settings of its distinct model choices. Accounts outside that
order retain their effective choices as company-only candidates so existing
company routes work without exposing those accounts to ordinary starts.
No task preference enters this conversion. Profiles, role identities,
capabilities, bundles and App references survive. An invalid override keeps
its source and identifies what needs repair.

Source role names follow
`project/instrukt/spec/feature/configuration/roles-and-capabilities`.
When a valid schema 4 override names `coordinator` and a profile edit also
changes the shipped `sdlc-coordinator` selection, conversion preserves both
effective lists under their respective keys. Reduction against the shipped
defaults compares each role separately. The resulting document uses the
same validation and editing rules as any other schema 5 file.

A deployment record recognizing an unedited full copy of shipped defaults
allows its removal with the record. An edited or unrecognized file is user
configuration, including when that record is unreadable. Inspection writes
nothing. Conversion of an older file requires the upgrade boundary. A
writing command can still remove a recognized current copy.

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

## See Also

- [project/instrukt/spec/domain/configuration](../../domain/configuration.md)
- [project/instrukt/spec/feature/configuration/roles-and-capabilities](roles-and-capabilities.md)
- [project/instrukt/spec/feature/configuration/owned-files](owned-files.md)
- [project/instrukt/spec/feature/configuration/configuration-skill](configuration-skill.md)
- [project/instrukt/spec/feature/runtime/t3](../runtime/t3.md)
