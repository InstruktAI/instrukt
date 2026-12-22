---
source_sha256: b108931395a52dac5421fcb7ff17a182c18d5df7938ff08346218d0480108120
model: claude-opus-5-6
---
- MUST confine peer invocation to the todo's continuing engineering owner (`todo-owner`, through its brief).
- MUST consult one independent adversarial peer when a consequential architectural choice is uncertain after grounding, before committing large effort to an unproved design, or when implementation evidence or repeated review failures suggest the design is disproportionate or wrong.
- MUST have every written `diagnosis` challenged before a fix is written: one independent peer, fresh session with no part in the investigation, forms own explanation from reported symptom and raw evidence first, only then reads the diagnosis and tries to break it; steps in `sdlc/procedure/lifecycle/prepare/diagnose` -- being wrong feels like being right, so a challenge waiting for owner doubt misses those diagnoses.
- MUST owner keep the pen and answer each objection with evidence; disagreement settled by the observation separating both positions, never by either side's standing.
- PREFER a different frontier model family where available -- reduces correlated blind spots.
- NEVER have dispatched sessions (reviewer, verifier, etc.) consult peers on their own -- record unresolved questions in own output/artifacts for owner routing.
- MUST send problem, real constraints and primary-source pointers for judgment formation; NEVER send preferred architecture or pre-framed verdict -- peer reconstructs smallest working extension independently before proposals meet.
- MUST give artifact reviewer target without preferred verdict; reviewer grounds independently before reconciling.
- MUST stop observed dispatched-session consultation under `sdlc/procedure/orchestration` -- owner owns routing.
- MUST build reviewer check a bug's `diagnosis` carries its challenge (`sdlc/policy/definition-of-done-lanes`, Bug-fix review).
- human exception = human MAY direct any session to consult a peer on a named question; direction becomes its brief for that question.
