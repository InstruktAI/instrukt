---
description: The position index — one `index.yaml` per position choosing which snippets are rendered in full (`expanded`), which as one line (`listed`), a domain's description, and `general`'s per-agent snippets (`agents`), with the findings and notices validation reports on it.
---

# Position Index — Spec

## What it is

<!-- planned-change:system-bootstrap-and-on-demand-general -->
Each position chooses what agents read from it with one `index.yaml` at its
root: `docs/general/index.yaml`, `docs/domain/<x>/index.yaml` and
`docs/project/index.yaml`. The index names snippets by id; it says what is
<!-- change:system-bootstrap-and-on-demand-general -->
Each position chooses what agents read from it with one `index.yaml` at its
root: `docs/system/index.yaml`, `docs/domain/<x>/index.yaml` and
`docs/project/index.yaml`. The index names snippets by id; it says what is
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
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

<!-- planned-change:system-bootstrap-and-on-demand-general -->
| Position | Allowed keys |
| --- | --- |
| `docs/general/index.yaml` | `expanded`, `listed`, `agents`, `compression` |
| `docs/domain/<x>/index.yaml` | `description`, `expanded`, `listed`, `compression`, `skill` |
| `docs/project/index.yaml` | `expanded`, `listed`, `compression` |

The domain-only `skill` field is an optional boolean with typed default
`true`. A non-boolean value is an index finding. The one docs-owned domain
index model supplies this shape to parsing, structural validation and the
derived editor schema. General and project indexes admit no `skill` key.
<!-- change:system-bootstrap-and-on-demand-general -->
| Position | Allowed keys |
| --- | --- |
| `docs/system/index.yaml` | `expanded`, `listed`, `agents`, `compression` |
| `docs/domain/<x>/index.yaml` | `description`, `expanded`, `listed`, `compression`, `skill` |
| `docs/project/index.yaml` | `expanded`, `listed`, `compression` |

The domain-only `skill` field is an optional boolean with typed default
`true`. A non-boolean value is an index finding. The one docs-owned domain
index model supplies this shape to parsing, structural validation and the
derived editor schema. System and project indexes admit no `skill` key.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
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

<!-- planned-change:system-bootstrap-and-on-demand-general -->
Every index names only snippets of its own position, `general`'s `expanded`,
`listed` and `agents` included: references between positions run upward only
(`general/policy/referencing-doc-snippets`), and a domain reaches the global
agent files through its `description` line, never through `general`'s index.
<!-- change:system-bootstrap-and-on-demand-general -->
Every index names only snippets of its own position, `system`'s `expanded`,
`listed` and `agents` included: references between positions run upward only
(`general/policy/referencing-doc-snippets`), and a domain reaches the global
agent files through its `description` line, never through `system`'s index.
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

An index is the only one in its position. Depth comes from required reads — a
listed overview's closure — never from nested indexes.
### Domain skill selection

The single domain-only `skill` boolean, its default `true`, structural
validation and derived editor schema are supplied by the ordinary docs model
(`project/instrukt/spec/domain/docs`). Publication consumes that same typed
value: `true` selects domain skill export, while `false` disables that standalone
export and selects cleanup under
`project/instrukt/spec/feature/publication/domain-plugin`. There is no second
field, schema or structural validator in publication.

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

### Company-owned project index

Company-owned knowledge uses `docs/project/index.yaml` with the ordinary project
selection and validation rules above. `docs/index.yaml` is no alternate company
entry index and supplies no validation exemption.

### Findings

Reported by `instrukt docs validate` and, through validation, by the sync that
publishes the position, which refuses on them
(`project/instrukt/spec/feature/publication/project-publication`). Each
names the `index.yaml`, the key and the offending value.

| A finding when |
| --- |
<!-- planned-change:system-bootstrap-and-on-demand-general -->
| a key the position does not allow appears, `agents` outside `docs/general/index.yaml` among them |
| a value has the wrong shape: `expanded`, `listed` or an `agents` entry that is not a list of ids, a `description` that is not one non-empty line, or a compression scope outside publication's compression-scope vocabulary (`project/instrukt/spec/feature/publication/compressed-units`) |
| a domain's `index.yaml` has no `description` (the line the global agent files show for the domain) |
| an id names no snippet, or names a pending snippet |
| an index names an id of another position, `general`'s among them |
<!-- change:system-bootstrap-and-on-demand-general -->
| a key the position does not allow appears, `agents` outside `docs/system/index.yaml` among them |
| a value has the wrong shape: `expanded`, `listed` or an `agents` entry that is not a list of ids, a `description` that is not one non-empty line, or a compression scope outside publication's compression-scope vocabulary (`project/instrukt/spec/feature/publication/compressed-units`) |
| a domain's `index.yaml` has no `description` (the line the global agent files show for the domain) |
| an id names no snippet, or names a pending snippet |
| an index names an id of another position, `system`'s among them |
<!-- /planned-change:system-bootstrap-and-on-demand-general -->
| an `agents` key has invalid provider-name syntax; `index-agent-invalid` explains the syntax |
| a `listed` id is already in the closure of `expanded`; the finding names the `expanded` id whose closure carries it |
| a `listed` id names a procedure declaring `activation_trigger`; `index-listed-triggered` directs removing it from `listed` because it renders automatically under Triggered procedures |
| a `listed` id names a procedure declaring `subscriptions`; `index-listed-subscribed` directs removing it from `listed` because subscribed procedures are runner-activated and surfaced under Configured Responsibilities |
| an `index.yaml` sits anywhere but a position's root |

### Notices

A notice is reported with its file and code and never fails the run.

- **A domain without `index.yaml`.** The domain is absent from the global
  agent files and found only through `instrukt docs index --domain <x>`.
- **An unreferenced snippet** is reported by snippet validation
  (`project/instrukt/spec/feature/docs/snippet-validation`).

## Use cases

<!-- planned-change:system-bootstrap-and-on-demand-general -->
### UC-PI1: A publisher learns what their index cannot say before publishing

```gherkin
Given a developer has written the index of a position they publish in a project or company repository
When they validate the project's documentation
Then every key the position does not allow, every id that names no delivered snippet, every malformed provider name, and every unrecognized compression scope is reported with the index and the offending value
And an id of another position is reported, whichever position's index names it, `general`'s included
And a domain's index without a description is reported
And a listed snippet that the expanded snippets already bring in is reported, naming the expanded snippet that brings it
And a listed procedure that activates automatically on a trigger or event is reported, naming the index and the offending procedure
And an index outside every position root is reported with its path
And the run reports failure while any of these remains
```
<!-- change:system-bootstrap-and-on-demand-general -->
### UC-PI1: A publisher learns what their index cannot say before publishing

```gherkin
Given a developer has written the index of a position they publish in a project or company repository
When they validate the project's documentation
Then every key the position does not allow, every id that names no delivered snippet, every malformed provider name, and every unrecognized compression scope is reported with the index and the offending value
And an id of another position is reported, whichever position's index names it, `system`'s included
And a domain's index without a description is reported
And a listed snippet that the expanded snippets already bring in is reported, naming the expanded snippet that brings it
And a listed procedure that activates automatically on a trigger or event is reported, naming the index and the offending procedure
And an index outside every position root is reported with its path
And the run reports failure while any of these remains
```
<!-- /planned-change:system-bootstrap-and-on-demand-general -->

### UC-PI2: A publisher is told a domain has no index

```gherkin
Given a developer publishes a domain that has no index
When they validate the project's documentation
Then they are told the domain has no index and is reachable only by listing its snippets
And the run does not fail on that alone
```

### UC-PI3

## Known caveats

- An `agents` snippet is not checked for type: by convention it is a `policy` snippet.

## See Also

- [project/instrukt/spec/domain/docs](../../domain/docs.md)
- [project/instrukt/spec/feature/docs/progressive-retrieval](progressive-retrieval.md)
- [project/instrukt/spec/feature/docs/snippet-validation](snippet-validation.md)
- [project/instrukt/spec/feature/publication/agent-entrypoints](../publication/agent-entrypoints.md)
