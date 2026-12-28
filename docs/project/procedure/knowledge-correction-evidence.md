---
description: Establish from real work how far an authorized knowledge correction came, from the confirmed fact to later work that needed no person to repeat it, and record what stays unobserved.
visibility: local
delivered_by:
  - refresh-standing-knowledge
---

# Knowledge Correction Evidence — Procedure

## Required reads

- [project/instrukt/design/architecture/knowledge-publication](../design/architecture/knowledge-publication.md)
- system/policy/public-surface-privacy
- general/principle/intelligence-boundaries

## Goal

Say of one real correction which stages it reached, on what evidence, and
which stages nobody has observed. Tests with synthetic material establish that
the software carries a correction through; only real work shows that a
company's correction arrived and held.

## Preconditions

- The correction came from the company's own work, and the person who decides
  that fact confirmed it. A correction made up to be followed is a test.
- The operator authorized using it as evidence, and any rollout it needs. This
  procedure grants neither, and changes nothing about who confirms company
  facts or merges proposals.
- The evidence can be read where it lives: the company's repository, its
  computer and, with the person's agreement, the client they use.

## Steps

1. Keep the evidence and its addresses in the company's private home. What
   leaves it is the outcome per stage, without names, wording or identifiers.
2. Follow the correction through the stages and establish each one from its own
   evidence.

   | Stage | What establishes it | What does not |
   | --- | --- | --- |
   | Confirmed | The person who decides the fact confirmed it in their conversation | An agent's inference that it is durable |
   | Reviewed | An independent approval bound to the proposal's current head | An approval of an earlier head |
   | Integrated | The canonical branch holds the approved commit | The approval, or its handoff to integration |
   | Published | The company's computer records publication of a commit that holds it | The merge |
   | Stated | A delivery composed after publication states a new revision to the running responsibility | The publication |
   | Read | The responsibility's conversation shows the read that returned that revision, before its next dependent act | The delivery that stated it |
   | Generated | The repository's company skill holds it, and the catalog lists the next version | A skill rendered elsewhere |
   | Offered | The marketplace the person's client uses lists that version | The repository's catalog |
   | Effective | The client reports that version as the one in use | The marketplace listing |
   | Applied | The next work the correction applies to followed it, on the responsibility and in the client separately | A reading, or work it does not apply to |
   | Held | Over later applicable work no person had to give the same correction again | Silence, or a period without applicable work |

3. Record each stage as observed, with the address of its evidence and its
   time; as contradicted, with what was seen instead; or as missing, with what
   would show it. A later stage does not establish an earlier one.
4. Read the real conversations and the work itself to judge whether a durable
   correction was recognized when nobody called it one, whether confirmation
   was asked of the person who decides it, and whether later outcomes were
   right. Say what you read and over which period. This is a reader's
   judgment; no score, scan or staged session replaces it.
5. For a person who had to correct again, find the last stage the first
   correction reached. Report the defect there with that occurrence.

## Outputs

- A private record with every stage observed, contradicted or missing.
- A statement of the furthest stage observed on each path, the responsibility's
  and the client's, and of the stages still missing, fit for the audience that
  asked.

## Recovery

- Evidence that cannot be read, or whose use nobody authorized, leaves its
  stage missing. Name what is needed and continue with the stages you can read.
- When the correction itself changes on the way, follow the version that was
  confirmed last and start again at the stage where it entered.
