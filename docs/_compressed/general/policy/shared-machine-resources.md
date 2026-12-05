---
source_sha256: 6c41269e30221e5530a85b6bad42f7e667705520a162baeb17bff981cc5a5580
model: gpt-6.2-sol
---
- MUST keep >=20 GiB free across shared machine regardless project.
- MUST creator of worktree/clone/review copy/temp `HOME`/scratch remove regenerable output at work end (Rust `target/`, `node_modules`, `.venv`, build/test caches, temp homes), checkout once unneeded; preserve committed/nonregenerable work.
- MUST delegator name cleanup in brief when delegated work creates checkouts, and remove finished delegates' regenerable output at round end.
- todo worktrees and ad-hoc linked worktrees handed off via `instrukt repo submit` = instrukt reclamation; NEVER session shell-delete their output/worktree/branch.
- runner removes project-declared regenerable output (`instrukt.yaml`) from idle todo worktree (candidate handed to integration, parked/held, returned to preparation) or waiting submitted ad-hoc clean/idle/at submitted head; removes delivered todo worktree/work branch and merged submitted ad-hoc worktree/local and `origin` branches when unchanged, clean, unlocked, idle.
- MUST retain output/worktree during todo build/review/fix or submitted ad-hoc with newer commits/uncommitted changes/active turn; waiting clean committed tree, branch and published head intact; resume regenerates by build.
- no declared regenerable output -> nothing removed until whole delivered todo/merged submitted ad-hoc worktree removed; unsubmitted ad-hoc/clones/review copies/temp homes/scratch creator-owned.
- MUST before build/install/full test in checkout without output check free volume; <20 GiB -> clean own output first; still <20 GiB -> stop/report free space and largest regenerable directories, no build.
- MUST writing session in todo worktree run `instrukt repo reclaim` whenever below floor before or during build; removes only declared regenerable output.
- MUST cite existing build evidence for same commit (hook/CI) instead of duplicate build when only evidence needed.
- MUST remove only own/delegates' output, NEVER another live session's checkout/output; ended session output delegator's duty.
- MUST start ephemeral server/container/load/reproduction in tracked group and tear down via guaranteed cleanup (`trap` / `finally` / process-group kill) immediately on evidence capture; NEVER detached resource leak.
- scope = all agents/sessions/projects/machines; reviewer process miss = required cleanup omitted or orphan ephemeral process; no exceptions.
