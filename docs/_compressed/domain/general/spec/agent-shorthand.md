---
source_sha256: 4b699504ffa8e28f456d64ae3966be19253b9f63492151e8a848901f0e7464c3
model: gemini-4-neon
---
- agent shorthand = protocol for compression when enabled, not when to enable; [general/principle/communication-compression](../principle/communication-compression.md) governs opt-in.
- MUST default every exchange to `L1`; higher levels require explicit human authorization | verified agent-only channel genuinely without human observer.
- compressed unit = dense counterpart of one prose source held in entrypoint rendering, fixed plain-ASCII notation.
- register = exchange type/context for opt-in, never auto-prescribes level.
- `human-present` = human participating or actively observing.
- `human-aware` = human opted into structured compression.
- `agent-only` = no human observer.
- `structured-report` = worker-style report to orchestrator or supervisor.
- `L1` = prose, human-native explanation and all durable artifacts.
- `L2` = labeled assertions, human-scannable structured exchange.
- `L3` = symbolic compressed, recoverable shorthand with disambiguation anchors.
- `L4` = semantic tokens, minimal same-model exchange with tight context.
- `[inhale]` = diverging, add options, do not converge.
- `[hold]` = tensions visible, sit with them.
- `[exhale]` = converge on decisions or synthesis.
- phase marker "[" + U+2713 + "exhale]" = final artifact-writing phase.
- MUST use phase markers for level switching only within already-enabled compressed exchange, never as authorization.
- MUST once enabled have initiator send negotiation line stating protocol; if receiver does not recognize or follow it, receiver responds in prose and initiator adapts; negotiation one exchange, not thread.
- MUST on correction churn, reconstruction drift or ambiguity immediately drop level: `L4` -> `L3`; `L3` -> `L1`.
- NEVER exceed `L3` across model families/peer models -- `L4` tight context does not survive model boundaries.
- MUST if human enters exchange or asks "what's happening here?" immediately fall back to `L1` for remainder.
- MUST write durable artifacts (requirements, reports, plans, commit messages, doc snippets) in prose readable without working exchange.
- compressed unit = derived rendering, not authored artifact of own; committed beside docs, source remains prose authority; every rendering names source, full prose one read away; same notation for instruction-file renderings and local domain-baseline reads; direct snippet and closure reads retain prose authority.

## Compressed-unit notation

- MUST use fixed notation, explained by one legend per rendering holding units -- readers across models and people lack shared working context.
- MUST use plain ASCII only, no typographic quotes, dashes, arrows or other non-ASCII symbols.
- MUST use one flat list, each line `- `, one line per rule; headings only for source parts reader must distinguish; ordered steps stay numbered.
- MUST open rule lines with one keyword matching source modality: `MUST` = inviolable requirement; `NEVER` = inviolable prohibition; `MAY` = permitted not required; `PREFER` = rebuttable default, `SHOULD` or craft guidance yielding to stated reason or higher-tier concern; rule in telegraphic words.
- NEVER upgrade a `SHOULD`, default or preference into `MUST` or `NEVER`; state heuristics, open questions and descriptive context in plain declarative form (or fact lines) rather than forcing a rule keyword onto them.
- MUST put reason after ` -- ` in one clause naming invariant protected or failure prevented.
- fact line = `<term> = <meaning>` (term rules rest on).
- connectives = `->` leads to or then; `|` or; `vs` two forces in tension.
- MUST keep snippet ids, commands, paths, code spans and `@config` directives verbatim, backticks where source has them.
- MUST write and renew units via `general/procedure/compressed-unit-authoring`.
- MUST preserve source rules, not reasoning beyond one clause; unsettled case -> source full prose.

## Output validity

- default emit state = false in agent-to-agent exchange.
- MAY emit only answer to direct question | blocker, contradiction, scope change or decision point | new information changing receiver's next action | command result, artifact or computed answer.
- NEVER emit acknowledgment-only replies (`idle`, `done`, `ack`, `noted`, `got it`), echo or narration announcing work without findings; no filler when no valid form applies.
