---
source_sha256: be7b484992f8fb9987374299165e702bb915ab1cd94e9e233b5b1f0a65110d79
model: gemini-4-neon
---
- MUST make a call to an outside service only on a change in that service, a change in the system's own record the service must show, or a request a person or agent made; NEVER on time passing; nothing changed and nobody asked = no charged call -- clock-paid cost grows with subjects x cadence whatever the need.
- MUST receive changes as events where the service offers webhook | stream | subscription, and read only the subject the event names; event says where to look, subject's current state is what is read -- repeated or reordered delivery changes nothing.
- NEVER make a periodic read other than a safety net | a declared fallback.
- safety net = periodic read catching a change whose event was missed; MUST run at start and slow enough that idle cost is negligible against service allowance.
- fallback = periodic read replacing events where none can arrive; MUST be an installation-declared setting stating cost per subject and per hour.
- PREFER knowing recurring external state from the system's own record (write where record differs, read back on event, safety net, write confirmation or uncertain-write recovery); MAY use bounded live reconciliation on rare or one-shot event-driven transitions when a persistent local mirror, cache or TTL retention state machine would add disproportionate complexity relative to measured call cost (`sdlc/policy/code-quality`) -- explicitly state cold-start and ambiguous-write behavior.
- MUST state cost in every design that runs without a request (loop, schedule, retry, sweep) or calls a service the project does not run: charged calls when nothing changes, per change, and growth with subjects; each a property a count can prove false.
- MUST count calls where they leave: per outside service, per caller, charged vs uncharged apart, readable by operator and reviewer; caller nearing allowance raises attention before spent.
- MUST cite the service's own documentation for any claim a call kind is free; claim holds once count confirms it.
- scope = everyone designing, building or reviewing code calling a service the project does not run; enforcement = design and code review compare stated cost with caller's count; exceptions = none.
