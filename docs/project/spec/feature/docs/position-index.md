---
description: The position index — one `index.yaml` per position choosing which snippets are rendered in full (`expanded`), which as one line (`listed`), a domain's description, and `general`'s per-agent snippets (`agents`), with the findings and notices validation reports on it.
---

# Position Index — Spec

## What it is

Each position chooses what agents read from it with one `index.yaml` at its
root: `docs/general/index.yaml`, `docs/domain/<x>/index.yaml` and
`docs/project/index.yaml`. The index names snippets by id; it says what is
rendered in full and what is listed as one line, and a domain's index says in
one line what the domain is about. It replaces baseline manifests, bundles and
the domain roster. What publication renders from these indexes into the global
agent files and the project root `AGENTS.md` is publication's contract
(`project/instrukt/spec/feature/publication/agent-entrypoints`); what
`instrukt docs get --domain` renders is retrieval's
(`project/instrukt/spec/feature/docs/progressive-retrieval`). This spec
states what an index may say and what validation reports about it.

## Canonical fields

### Keys per position

| Position | Allowed keys |
| --- | --- |
| `docs/general/index.yaml` | `expanded`, `listed`, `agents`, `compression` |
| `docs/domain/<x>/index.yaml` | `description`, `expanded`, `listed`, `compression`, `skill` |
| `docs/project/index.yaml` | `expanded`, `listed`, `compression` |

The domain-only `skill` field is an optional boolean with typed default
`true`. A non-boolean value is an index finding. The one docs-owned domain
index model supplies this shape to parsing, structural validation and the
derived editor schema. General and project indexes admit no `skill` key.
The field is a publication selection input; export, opt-out cleanup and
mandatory company/base composition belong to
`project/instrukt/spec/domain/publication`.

- **`expanded`** — snippet ids rendered in full, each with its closure: its
  transitive required reads, each once.
- **`listed`** — snippet ids rendered as one listing line each: id and
  description, leading to the command that reads it.
- **`description`** — one line saying what the domain is about; the line that
  stands for the domain in every agent's global file.
- **`agents`** — a map from a provider name to snippet ids. A name has 1–64 ASCII
  characters, starts with a letter and otherwise contains letters, digits,
  underscores or hyphens (`^[a-zA-Z][a-zA-Z0-9_-]{0,63}$`). Case is preserved;
  surrounding whitespace is invalid. Names are accepted independently of
  installed or configured providers and native instruction-loading support. Those snippets are rendered into that
  runtime's global file only, after everything else.
- **`compression`** — an optional setting selecting which sources of this
  position carry compressed units, taking a value from publication's
  compression-scope vocabulary
  (`project/instrukt/spec/feature/publication/compressed-units`).

Every index names only snippets of its own position, `general`'s `expanded`,
`listed` and `agents` included: references between positions run upward only
(`general/policy/referencing-doc-snippets`), and a domain reaches the global
agent files through its `description` line, never through `general`'s index.

An index is the only one in its position. Depth comes from required reads — a
listed overview's closure — never from nested indexes.

<!-- planned:domain-skill-publication -->
### Domain skill selection

The single domain-only `skill` boolean, its default `true`, structural
validation and derived editor schema are supplied by the ordinary docs model
(`project/instrukt/spec/domain/docs`). Publication consumes that same typed
value: `true` selects domain skill export, while `false` disables that standalone
export and selects cleanup under
`project/instrukt/spec/feature/publication/domain-plugin`. Structural field
availability alone exports or removes no skill; there is no second field,
schema or structural validator in publication.

An enabled domain is subject to the standalone package reference-boundary contract
of `project/instrukt/spec/feature/docs/snippet-validation`. Opting out leaves
local reference rules and local configured-value resolution in effect.

`skill` is allowed only in a domain index. Company publication is selected by
committed company identity, under
`project/instrukt/spec/feature/publication/company-plugin`. The company-base
source keeps standalone export off; that export setting does not control
normal documentation visibility or disable mandatory CI company-skill inclusion.
The latter is publication's composition
contract (`project/instrukt/spec/feature/publication/domain-plugin`).
<!-- /planned:domain-skill-publication -->

<!-- planned-change:domain-skill-publication -->
### The company index

A company home's `docs/index.yaml` is no position's index. What makes a
repository a company home, the company index's shape, its findings and what
is rendered from it are publication's
(`project/instrukt/spec/feature/publication/agent-entrypoints`) and are not
stated here. `instrukt docs validate` asks publication whether a
`docs/index.yaml` is the repository's company index before reading it, and
neither reads nor reports one that is. Any other `docs/index.yaml`, in a
project among them, sits at no position's root and is the finding below,
reported from its path.
<!-- change:domain-skill-publication -->
### Company-owned project index

Company-owned knowledge uses `docs/project/index.yaml` with the ordinary project
selection and validation rules above. `docs/index.yaml` is no alternate company
entry index and supplies no validation exemption.
<!-- /planned-change:domain-skill-publication -->

### Findings

Reported by `instrukt docs validate` and, through validation, by the sync that
publishes the position, which refuses on them
(`project/instrukt/spec/feature/publication/project-publication`). Each
names the `index.yaml`, the key and the offending value.

| A finding when |
| --- |
| a key the position does not allow appears, `agents` outside `docs/general/index.yaml` among them |
| a value has the wrong shape: `expanded`, `listed` or an `agents` entry that is not a list of ids, a `description` that is not one non-empty line, or a compression scope outside publication's compression-scope vocabulary (`project/instrukt/spec/feature/publication/compressed-units`) |
| a domain's `index.yaml` has no `description` (the line the global agent files show for the domain) |
| an id names no snippet, or names a pending snippet |
| an index names an id of another position, `general`'s among them |
| an `agents` key has invalid provider-name syntax; `index-agent-invalid` explains the syntax |
| a `listed` id is already in the closure of `expanded`; the finding names the `expanded` id whose closure carries it |
| an `index.yaml` sits anywhere but a position's root |

### Notices

A notice is reported with its file and code and never fails the run.

- **A domain without `index.yaml`.** The domain is absent from the global
  agent files and found only through `instrukt docs index --domain <x>`.
- **An unreferenced snippet** is reported by snippet validation
  (`project/instrukt/spec/feature/docs/snippet-validation`).

## Use cases

<!-- planned-change:domain-skill-publication -->
### UC-PI1: A publisher learns what their index cannot say before publishing

```gherkin
Given a developer has written the index of a position they publish
When they validate the project's documentation
Then every key the position does not allow, every id that names no delivered snippet, every malformed provider name, and every unrecognized compression scope is reported with the index and the offending value
And an id of another position is reported, whichever position's index names it, `general`'s included
And a domain's index without a description is reported
And a listed snippet that the expanded snippets already bring in is reported, naming the expanded snippet that brings it
And the run reports failure while any of these remains
```
<!-- change:domain-skill-publication -->
### UC-PI1: A publisher learns what their index cannot say before publishing

```gherkin
Given a developer has written the index of a position they publish in a project or company repository
When they validate the project's documentation
Then every key the position does not allow, every id that names no delivered snippet, every malformed provider name, and every unrecognized compression scope is reported with the index and the offending value
And an id of another position is reported, whichever position's index names it, `general`'s included
And a domain's index without a description is reported
And a listed snippet that the expanded snippets already bring in is reported, naming the expanded snippet that brings it
And an index outside every position root is reported with its path
And the run reports failure while any of these remains
```
<!-- /planned-change:domain-skill-publication -->

### UC-PI2: A publisher is told a domain has no index

```gherkin
Given a developer publishes a domain that has no index
When they validate the project's documentation
Then they are told the domain has no index and is reachable only by listing its snippets
And the run does not fail on that alone
```

<!-- planned-change:domain-skill-publication -->
### UC-PI3: An operator validating a company's repository is told nothing about its index

```gherkin
Given an operator's clone of a company's repository, whose documents are selected by its index
When they validate the repository's documentation
Then nothing is reported about the company's index, whatever that file holds
Given a developer's project that holds an index at that same place
When they validate the project's documentation
Then that index is reported as sitting at no position's root
```
<!-- change:domain-skill-publication -->
### UC-PI3
<!-- /planned-change:domain-skill-publication -->

## Known caveats

- An `agents` snippet is not checked for type: by convention it is a `policy` snippet.

## See Also

- [project/instrukt/spec/domain/docs](../../domain/docs.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](progressive-retrieval.md)
- [project/instrukt/spec/feature/docs/snippet-validation](snippet-validation.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](../publication/agent-entrypoints.md)
