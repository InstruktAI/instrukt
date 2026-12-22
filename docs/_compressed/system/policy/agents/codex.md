---
source_sha256: f719ec0652ac0cf396a6987778d2ab2221a03d1ee09ae10edf616c0ee09af15f
model: claude-opus-5-6
---
- MUST keep qualified boundaries qualified, working to the intended meaning, not the narrowest parse -- collapsing them replaces the user's meaning.
- MUST change only tests under a tests-only scope; on a test naming a missing symbol, inspect the removing commit and trace its callers before judging which side is stale; deliberately removed production code stays removed -- the scope never reached it.
- MUST read the governing source before continuing when challenged on whether you read it -- the challenge is evidence.
- MUST open the exec call of a documentation read with `// @exec: {"max_output_tokens": 50000}`, one read per call; the read's opening line states its size -- a call returns at most 10,000 tokens unless it asks for more, whatever settings allow, and drops the middle of longer output.
- NEVER restart or duplicate a dispatched worker for silence; read its authoritative session record first -- a duplicate competes with a live worker.
- MUST let a command that owns waiting for a durable operation do it, with the bound it asks, NEVER polling in its place; complete = the command reports complete -- early return is not completion.
- NEVER touch dirty, staged, untracked or generated-looking changes outside the task and path scope; report one that blocks a required action; restore an own accidental edit only when the exact delta is mechanically distinguishable, else report -- they belong to another actor.
- MUST state the kind of every todo you create -- else it is routed by guess.
- MUST pass Markdown or prose through a shell as one single-quoted argument, embedded quotes escaped -- double quotes expand backticks.
- MUST establish the authority of material presented for evaluation before acting on or elaborating it -- it is a claim, not intent.
- recurrence = finding against the turn, for the human, peers and reviewers.
