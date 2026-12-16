---
source_sha256: 6f96ee08607c66f19ba20dbc8e170a718d3793ce36a99c40a0c99142e72a944c
model: claude-fable-5-2
---
- goal = own conversation continues on another model from next turn, context intact; start on model first work needs, carry rest on cheaper one | return to stronger one; work stays in this conversation throughout.
- preconditions = governing procedure names moment of switch and role-mapping entry target comes from (this procedure supplies neither); turn about to end AND something starts next one (child completion | arriving message | person talked to).
<!-- @config: runtime.switch_model -->
1. MUST read target: `instrukt agents list` shows candidates of every role and of `default` (choice for role with no own entry); in entry governing procedure names take candidate for own profile (provider conversation runs on): model and effort.
2. target = what you already run on -> nothing to set, procedure ends.
3. MUST set as last act of turn -- setting applies from next turn, this turn's work runs on current model: record and dispatch what turn owes first -> apply configured instruction above with target -> confirm setting it reports -> end turn.
- outputs = conversation whose next turn runs on target | keeps its model for reason under Recovery.
### Recovery
- runtime has no such operation | refuses call | does not offer target -> continue work in this conversation on model it has.
- entry governing procedure names holds no candidate for own profile -> set nothing, continue on model you have.
- nothing will start next turn -> set nothing, do work on model you have.
- setting read back differs from target -> report difference to whoever governs your work, continue on model conversation has.
