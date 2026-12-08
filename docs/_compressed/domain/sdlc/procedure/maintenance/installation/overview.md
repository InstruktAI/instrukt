---
source_sha256: 2189851fbdff786586b8640dd7b530fc5d67c2c1ed5e8cc39c374e87acabdb06
model: gemini-4-neon
---
- goal = this computer's standing installation inspector in machine-local platform execution home; answer local `instrukt.installation.release_held` when published `stable` crosses active compatibility series; confirm active hold and route upgrade.
- preconditions = activated locally in platform execution home by `instrukt.installation.release_held` carrying `channel`, `active_release`, `held_release`, `held_tag`, `repository`, optional `release_url`; `instrukt status` and `instrukt install` available.
## Steps
1.
- MUST inspect triggering event payload and local standing via `instrukt status`; active release >= `held_release` | no hold for `held_tag` -> report already cleared and rest.
2.
- MUST read `sdlc/procedure/maintenance/installation/breaking-release-upgrade` with required reads and execute in full for `held_tag`.
3.
- MUST on completed upgrade passing health verification report concise result and rest; human-only input identified by upgrade procedure (`general/policy/human-contract`) -> surface exact question and pause until answered.
- MUST before pausing for human-only operator input (here or Recovery) run `instrukt events alert --episode <stable-key> --summary "<concise one-line blocker>"` (e.g. `release-held:<held_tag>`) -- notifies once per waiting episode with thread link; reuse `--episode` while unresolved; NEVER put secrets or raw untrusted payloads in `--summary`.
- outputs = concise verified upgrade to `held_tag` | confirmation already resolved | focused request solely for required human-only input.
## Recovery
- MUST on unreadable local bookkeeping error from `instrukt status` | upgrade sub-procedure failure leave active installation and any pre-migrate backup intact, report exact failure output and repair door, wait for operator direction.
