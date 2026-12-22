---
source_sha256: 92920a9c967aa943f961326b36df4775b71d4c3ceb3c388485a3f6b1a111445e
model: claude-opus-5-6
---
- goal = know why a bug happens before writing anything to stop it; `todo-owner` investigates and writes `diagnosis`, one independent peer challenges it; fix designed from settled diagnosis (`sdlc/procedure/lifecycle/work/build`).
- settled = diagnosis accounts for every reported occurrence, challenge recorded in it, no objection open.
- entry = `bug` that cleared preparation-entry audit (evidence holds, no other todo owns defect, `sdlc/policy/todo-creation-discipline`) and whose cause is not directly visible.
- directly visible cause = failing site itself shows wrong behavior and its reason, and an observation ties that site to reported symptom; needs no `diagnosis`, goes straight to build, build reviewer judges cause and fix together.
## Steps
### 1. Start from the symptom
- MUST read `input`, open cited evidence; establish from applicable contract what operation should have done under observed conditions and what it did instead; confirm current default branch still behaves this way.
- cause or remedy named in `input` = hypothesis; asks for a solution -> recover wrong behavior that prompted it; carries causal account with evidence -> open sources, build on what they show.
- MUST reproduce where possible; synthetic reproduction shows a cause can produce the symptom, state what still separates it from the occurrence.
### 2. Trace back to the origin
- MUST follow wrong value/state back to earliest broken contract; where error shows = where trace begins.
- MUST separate failure from its handling: operation missing expected outcome vs defect in reporting/handling that miss = different causes; handling that steers execution, recovery or resulting state belongs to causal chain; presentation-only cause holds only with evidence underlying outcome met its contract.
- MUST tie each reported occurrence to the cause or show by evidence it is a different problem -- same error signature can have different causes; falling outside your explanation is no such evidence; occurrence left unexplained keeps diagnosis unsettled.
- MUST when origin is a contract several places implement or rely on check its producers, entry paths and consumers.
- MUST name strongest other explanation and make the observation separating it from yours.
- MUST look in git history for the breaking change when behavior used to work.
### 3. Write the diagnosis
- MUST write via `instrukt todo artifacts write {slug} diagnosis '<content>'`, as short as a reader who did not follow the investigation can check; observations apart from conclusions, each observation with an address that reader can open.
- Symptom = expected and observed behavior, contract setting the expectation, how far reproduced.
- Cause = chain trigger to symptom, each step with carrying observation; name governing design/decision record prescribing the behavior and whether its `Failure modes` already record this failure; state which reported occurrences the cause explains and evidence excluding any other.
- Strongest rival = other explanation and observation ruling it out | why none fits.
- Affected sites = failing site and, for shared contract, each producer, entry path, consumer with whether cause reaches it; site elsewhere merely of same shape noted as lead (family site).
- Unknowns = what evidence does not establish.
- MUST stop at the cause; fix decided after settlement.
- MUST when cause or repairing state it damaged crosses one-way door (`general/principle/intelligence-boundaries`) state that in diagnosis and record irreversible classification through `instrukt todo stamp`.
### 4. Have it challenged
- MUST delegate one independent peer under `sdlc/policy/peer-invocation`, giving slug, evidence addresses and this order of work:
1. read `input` and raw evidence, form own explanation.
2. read `diagnosis` and try to break it: named cause origin or only where error shows, what else explains same observations, which occurrence/site/user of shared contract is missing.
3. return each objection with its evidence and, for each part it could not break, what it checked.
- peer holds no workspace attempt, changes no file and no record.
### 5. Answer and settle
- MUST answer each objection with evidence and revise the diagnosis yourself; remaining disagreement -> name the observation that would settle it and obtain it first; cause changes -> revised diagnosis challenged again by same peer | by a fresh one when new cause is the explanation that peer proposed.
- MUST record under Challenge in the diagnosis: peer's session and model, each objection, evidence that answered it, what changed; settled -> continue with design and build.
## Outputs
- settled `diagnosis` carrying its challenge | a Recovery outcome; no fix, test or other repository change.
## Recovery
- no cause holds | reported occurrence stays unexplained | disagreement cannot be settled -> record in diagnosis what is verified, what is unexplained, each position still standing, observation that would decide it; hold or retire under `sdlc/policy/todo-creation-discipline`; hold via `instrukt todo stamp {slug} --diagnosis-unresolved --reason "<condition and next contribution>"`, which records outcome and places hold.
- reported behavior correct = a diagnosis too: write it, have it challenged; once settled retire todo under `sdlc/policy/todo-creation-discipline`.
- behavior no longer occurs -> record change that ended it in `log`, retire todo under same policy.
- cause is process gap -> settle as usual; bug MAY correct it within its symptom and cause (`sdlc/policy/process-change-authority`).
- cause is governing decision that failed this way before -> remedy reopens that decision (`sdlc/policy/preparation-artifact-quality`).
- no independent peer can be started -> diagnosis stays unsettled, fix unwritten; handle obstruction under `sdlc/procedure/orchestration`.
