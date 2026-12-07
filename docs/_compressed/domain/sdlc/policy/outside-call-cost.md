---
source_sha256: 38a93689ef9746f3face95bb5dc412af24f71fe61f81427738930e7910763c37
model: claude-fable-5-2
---
- MUST let a call to an outside service follow a change in that service | a change in the system's own record the service must show | a request a person or agent made; time passing causes none: nothing changed and nobody asked -> no charged call -- cost paid by the clock grows with subjects times cadence whatever the need, and one allowance is shared by every part using the same credential, so a quiet loop makes unrelated work wait.
- MUST receive a service's changes as events where it offers a webhook, stream or subscription, and read only the subject the event names; event = where to look, subject's current state = what is read -- repeated or reordered delivery changes nothing.
- periodic read = safety net | declared fallback.
- safety net = catches a change whose event was missed; MUST run at start and at a cadence slow enough that its cost when nothing changed is negligible against the service's allowance.
- fallback = replaces events where none can arrive (service sends nothing | installation no service can reach); MUST be a setting that installation declares, its design stating cost per subject and per hour.
- MUST know own writes from own record: write where the record differs from what was last written there; read own writes back only when an event or the safety net reports someone else changed them.
- MUST state cost in any design that runs without a request (loop, schedule, retry, sweep) or calls a service the project does not run: charged calls when nothing changes, charged calls per change, how both grow with number of subjects; each = property a count can prove false (e.g. "idle: no charged calls") -- a design reviewed without idle cost hides it until the allowance runs out.
- MUST count calls where they leave: per outside service, per caller, split charged vs not charged, readable by operator and reviewer; caller nearing the service's allowance raises attention before the allowance is spent.
- MUST cite the service's own documentation for any statement that a kind of call is free; it holds for this system once the count confirms it -- unmeasured belief about what a service charges hides cost longer.
- cost compounds across every installation of the same software and falls on a service someone else runs.
- scope = everyone who designs, builds or reviews code calling a service the project does not run: API client, poller, connector, reflection of system state onto another system, installer that downloads.
- enforcement = plan review and code review read each such design's stated cost and compare it with the count for its caller.
- exceptions = none.
