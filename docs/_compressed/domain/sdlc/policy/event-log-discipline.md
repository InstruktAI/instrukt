---
source_sha256: ef101a7f444d9bc08ff4940da1dae553035a270d66fd19ce8c8fc524fa0439cd
model: gpt-6.2-astra
---
- scope = append-only event, audit, source-entry and projection streams outliving their writer code; no exceptions.
- NEVER delete, migrate, rewrite or reinterpret an immutable event or source-entry record merely because executable vocabulary changed -- stored record is audit truth.
- MUST render archive/history from stored self-contained prose and open metadata; writer stores presentation prose at creation, reader never reconstructs its meaning from current code.
- MUST read identities whose executable registry may narrow as open metadata; unknown | retired -> generic presentation. Curated registry = lookup only.
- MAY validate new writes or select current handlers with closed types; review rejects coercing historical identities through current registry -- membership cannot gate historical readability or validity.
- MAY transform structure with separately versioned read-boundary upcaster; NEVER mutate source.
- MUST classify cursor-to-now failures per record: immutable record-local interpretation failure -> permanent -> log stable row identity without stored prose or other sensitive body content, skip, advance cursor.
- NEVER retry permanent failure, abort window, block later records, propagate to unrelated parent loop or surface internal error to user -- later records must drain.
- MUST leave cursor before record on transient downstream delivery failure -- existing delivery path retries handoff.
- review rejects = all-or-nothing decode windows, advancing past failed handoff, retrying permanently unreadable immutable record.
