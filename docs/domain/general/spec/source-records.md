---
description: One content-identity record of material taken in and what it produced, shared by every host that keeps one.
delivered_by: [restore-company-analysis]
---

# Source Records — Spec

## What it is

A source record is the one account of which material was already taken in,
when, and what came of it, so later work continues from it instead of redoing
it. Every host that remembers what it ingested, extracted or read keeps this
record; no host keeps a second account of its own.

## Canonical fields

- **One entry per identity.** Each entry carries the material's identity, its
  name, when it was handled and what it produced. An entry that produced
  nothing records an empty result, so a skipped or rejected piece is still
  known.
- **Identity, not name, decides sameness.** An identity already recorded gets
  no second entry and is not taken in again, whatever name it arrives under;
  what a repeat adds to the existing entry is its host's to say. A name whose
  identity changed is new material with an entry of its own.
- **Removal keeps history.** An entry stays when its material is gone; the
  knowledge it produced stays until a person or a later entry changes it.
- **Unknown stays unknown.** An entry carried forward from an earlier record
  that lacked a field records that field as unknown, never a guessed value
  (`general/principle/grounding`).
- **The record names material, never holds it.** No copy of the material
  travels with the record.
- **Recording is explicit and travels with its result.** The agent that
  produced the result records the entry in the same change that carries it,
  so the record and the knowledge are reviewed together.
- **Hosts.** A company's knowledge repository keeps one file per identity
  under `sources/`, named by the identity's 64 hexadecimal digits without its
  `sha256:` prefix (`sources/<64-hex>.yaml`), committed beside the knowledge
  it produced. Its entry also holds every further name the same identity
  arrived under, the size, and what its walk-through decides: the
  disposition with the reason, notes of parts left out, where the original
  lives or that it was not retained, and the entry a changed file supersedes,
  whose produced knowledge alone is revisited. A living workspace keeps its
  entries in its envelope, written only through `instrukt workspace`
  (`general/spec/living-workspaces`); recording an identity again adds only
  the snippets it newly produced, and the workspace adds no field. No host
  redefines a shared field.

## Allowed values

| Field | Value |
| --- | --- |
| Identity of a file or archive member | `sha256:` followed by the 64 lowercase hexadecimal digits of the SHA-256 of its exact bytes |
| Identity of a repository read | The repository reference and the full commit revision read (`general/procedure/git-repo-ingestion`) |
| When handled | RFC 3339 UTC timestamp, or unknown |
| Produced | Canonical snippet identities, possibly none |
| Disposition (company repository) | `accepted`, `rejected` or `part-ignored`, with the reason |

## Known caveats

Identity proves bytes are equal, not that their meaning is current. A changed
identity says the material changed, never what changed in it; judging that
stays with the agent (`general/principle/intelligence-boundaries`).

## See Also

- [general/spec/living-workspaces](living-workspaces.md)
- [general/procedure/git-repo-ingestion](../procedure/git-repo-ingestion.md)
