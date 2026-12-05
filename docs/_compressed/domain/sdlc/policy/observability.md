---
source_sha256: 568b7ca955af2d84abb7a74ec5b1c796b9eab9113cf5530c6a5cc9224019c141
model: gpt-6.2-astra
---
- scope = all production code, every language, plus project-scoped extensions.
- INFO = production default without configuration change; business-relevant events (user-visible state changes, lifecycle, deploy status).
- DEBUG = successful outcomes, one line per operation with duration/summary.
- TRACE = high-volume chatter (starts, loop ticks, raw payloads).
- WARNING = recoverable anomalies (retries, unexpected states, missing optional data).
- ERROR/CRITICAL = failures | contract violations needing repair.
- MUST pass context as structured key/value fields, never preformat into message; reuse one consistent event token per event (`event=heartbeat_sent`, `duration_ms=...`); throttle | aggregate repetitive records.
- PREFER one DEBUG completion carrying duration per operation; genuinely needed start -> TRACE, completion stays DEBUG.
- MUST observe significant operations (external calls, state transitions, durable writes) at entry | completion, never both.
- NEVER log passwords, tokens, API keys, PII or entire production payloads; use TRACE when payload genuinely needed. Aggregate minor operations instead of logging each success/failure.
- MUST preserve full identifiers in fields and format strings -- session, native session, operation, message and every future identifier.
- language logging owner = logger selection, configuration call, field syntax, level plumbing and enforcement commands.
- MUST cite this policy in review for levels, coverage, structured fields, never-log and identifier integrity; cite language policy for mechanism. Language/project restatement instead of reference = wrong-owner placement under `sdlc/policy/language-policy-ownership`.
- exceptions = none; deviation requires documented, approved project-scoped extension.
