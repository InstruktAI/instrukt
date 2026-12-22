---
source_sha256: 897346fc68f2fcb13cbb86884d9cfc2ad327f3c650e6727ae911ce6998bbb167
model: claude-opus-5-6
---
- MUST verify change against standard originating outside producing session -- self-authored work and correctness statement establish agreement, not verification.
- qualifying standards = human-written contract (requirement | acceptance scenario) | human-ratified artifact (approved baseline | blessed capture) | behavior of real running system | type system rejecting illegal state before code runs.
- verification possible = at least one qualifying standard; none -> green means consistency only.
- MUST ask where standard came from, not whether checks exist.
## Who checks
- MUST have work checked by another agent than its maker, from another provider whenever one is available; provider = company making the model, whichever app or account runs it; a todo's owner = maker of all its work, whoever it had write a part.
- independent agent matters most, another provider = welcome addition -- models of one provider tend to miss the same things; maker's provider does the check when only one listed or available; NEVER hold up or leave out a check over the provider.
- person keeps one preferred order per role; for a check maker's provider moves to the end, rest unchanged; unknown maker changes nothing; re-check of the same work stays with the checker that gave the earlier verdict.
## Rationale and implications
- self-check failure = missing independent information regardless of model capability; agreeableness training undermines adversarial distrust and instruction cannot restore it; check cost in-session vs value later -> agent-maintained checks erode.
- compiler = external oracle rejecting unconsidered illegal states without check maintenance.
- MUST expect colocated unit tests where compiler enforces unit-level correctness; NEVER author agent unit tests grading own code where compiler does not -- substrate determines external standard, values unchanged.
- exhaustive matching and closed types = substantial unit-level external standard; dynamically patched language = none there, cheap collaborator fakes enable empty green.
- MUST perform live verification driving real running system (CLI invocation, API call, browser walk of changed flow); restrictions on other checks never justify skipping it.
- MUST have captured baseline ratified for trustworthy verification; author blessing own change's diff destroys independence -- rendered baseline is recorded reality.
- MUST record project's verification posture as deliberate decision based on substrate: no checks | hold and run existing ones without authoring more | author new ones bound to external contracts.
- NEVER author check without external standard -- manufactures unearned assurance; deletion withdraws claim.
- independence vs coverage = honest external standards scarce, smaller coverage genuinely less reach; NEVER pretend otherwise.
- NEVER treat type system as total verification -- rejects illegal states, not wrong intentions.
- live verification vs blast radius = proves only walked flow, blind elsewhere; captured-and-ratified baselines cover this blindness.
- deletion safety vs lost signal = asymmetry favors deletion only for self-referential standard; deleting externally grounded check loses real regression signal.
- principle vs momentum = declining cheap same-session self-authored checks costs effort every time.
