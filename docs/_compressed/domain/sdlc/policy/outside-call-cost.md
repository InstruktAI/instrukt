---
source_sha256: 38a93689ef9746f3face95bb5dc412af24f71fe61f81427738930e7910763c37
model: claude-opus-5-5
---
- MUST make a call to an outside service only on a change in that service, a change in the system's own record the service must show, or a request a person or agent made; NEVER on time passing; nothing changed and nobody asked = no charged call -- clock-paid cost grows with subjects x cadence whatever the need.
- MUST receive changes as events where the service offers webhook | stream | subscription, and read only the subject the event names; event says where to look, subject's current state is what is read -- repeated or reordered delivery changes nothing.
- NEVER make a periodic read other than a safety net | a declared fallback.
- safety net = periodic read catching a change whose event was missed.
- MUST run a safety net at start and at a cadence slow enough that its cost when nothing changed is negligible against the service's allowance.
- fallback = periodic read replacing events where none can arrive (e.g. service sends nothing | installation no service can reach).
- MUST make a fallback a setting the installation declares, its design stating what it costs per subject and per hour.
- MUST know what the system wrote from its own record: write to an outside service where the record differs from what it last wrote there; read own writes back only when an event or the safety net reports someone else changed them.
- MUST state cost in every design that runs without a request (loop, schedule, retry, sweep) or calls a service the project does not run: charged calls when nothing changes, charged calls per change, and how both grow with the number of subjects; each a property a count can prove false (e.g. "idle: no charged calls") -- a design reviewed without its idle cost hides it until the allowance runs out, and the cost compounds across every installation and falls on a service someone else runs.
- MUST count calls where they leave: per outside service, per caller, charged vs uncharged apart, readable by operator and reviewer; a caller nearing the service's allowance raises attention before it is spent -- one allowance is shared by every part using the same credential, so a quiet loop spending it makes unrelated work wait.
- MUST cite the service's own documentation for a claim that a kind of call is free; claim holds for this system once the count confirms it -- an unmeasured belief about what a service charges hides the cost longer.
- scope = everyone who designs, builds or reviews code calling a service the project does not run (API client, poller, connector, reflection of system state onto another system, downloading installer).
- enforcement = plan review and code review read each such design's stated cost and compare it with its caller's count.
- exceptions = none.
