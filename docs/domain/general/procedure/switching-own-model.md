---
description: 'Change the model your own conversation runs on: take the target from the role mapping, set it through the runtime as the last act of a turn, and keep working on the model you have where that is not possible.'
visibility: local
---

# Switching Own Model — Procedure

## Goal

Your conversation continues on another model from its next turn, with its
context intact. A conversation that starts on the model its first work needs
can then carry the rest of its work on a cheaper one, or return to the
stronger one, and the work stays in this conversation throughout.

## Preconditions

- The procedure you work under names the moment you switch and the entry of
  the role mapping your target comes from. This procedure supplies neither.
- Your turn is about to end, and something will start the next one: a child's
  completion, an arriving message, or the person you are talking to.

## Steps

<!-- @config: runtime.switch_model -->

1. **Read the target.** `instrukt agents list` shows the candidates of every
   role and of `default`, the choice for a role with no entry of its own. In
   the entry your procedure names, take the candidate for your own profile,
   the provider your conversation runs on: its model and its effort.
2. **Compare.** When that is what you already run on, there is nothing to
   set and this procedure ends.
3. **Set it as the last act of the turn.** The setting applies from the next
   turn, so this turn's work is done on the current model: record and
   dispatch what the turn owes first. Then apply the configured instruction
   above with the target, confirm the setting it reports, and end the turn.

## Outputs

- A conversation whose next turn runs on the target, or one that keeps its
  model for a reason named under Recovery.

## Recovery

- The runtime has no such operation, refuses the call, or does not offer the
  target: continue your work in this conversation on the model it has.
- The entry your procedure names holds no candidate for your profile: set
  nothing, and continue on the model you have.
- Nothing will start a next turn: set nothing, and do the work on the model
  you have.
- The setting read back differs from the target: report the difference to
  whoever governs your work, and continue on the model the conversation has.
