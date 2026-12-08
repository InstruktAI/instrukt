---
source_sha256: 55aaed75c28694b693a2337a163553b3b1ba68e96e1c669d1e5a483a71073d85
model: claude-opus-5-5
---
- source record = one account of which material was already taken in, when, and what came of it, so later work continues instead of redoing it.
- MUST every host remembering what it ingested, extracted or read keep this record; NEVER a second account of its own per host.
- MUST one entry per identity carrying identity, names it arrived under, when handled, what it produced; entry producing nothing records empty result -- skipped or rejected piece still known.
- MUST identity, not name, decide sameness: same identity under another name adds that name to existing entry, not handled again; name whose identity changed = new material with entry of its own.
- MUST keep entry when its material is gone; produced knowledge stays until a person or later entry changes it.
- MUST record a field missing from an earlier carried-forward record as unknown; NEVER guessed value (`general/principle/grounding`).
- NEVER copy material with the record.
- MUST agent that produced the result record the entry in the same change carrying it -- record and knowledge reviewed together.
- company knowledge repository host = one file per identity `sources/<identity>.yaml` committed beside the knowledge it produced; adds what its walk-through decides: disposition with reason, notes of parts left out, where original lives | that it was not retained, entry a changed file supersedes -> only that entry's produced knowledge revisited.
- living workspace host = entries in its envelope written only through `instrukt workspace` (`general/spec/living-workspaces`); adds nothing to shared fields.
- NEVER host redefine a shared field.
- identity of file|archive member = `sha256:` + 64 lowercase hex digits of exact bytes; identity of repository read = repository reference + full commit revision read (`general/procedure/git-repo-ingestion`).
- when handled = RFC 3339 UTC timestamp | unknown; produced = canonical snippet identities, possibly none.
- disposition (company repository) = `accepted` | `rejected` | `part-ignored`, with the reason.
- identity proves bytes equal, not meaning current; changed identity says material changed, never what changed; judging that stays with agent (`general/principle/intelligence-boundaries`).
