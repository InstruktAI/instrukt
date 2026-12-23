---
source_sha256: fb6036963e98c1b7264dce71251d440e3b0750162d3b6f5cdfa7c41fd07e6f2e
model: claude-opus-5-6
---
- goal = operate fleet of isolated company VMs from host box with minimal blast radius and zero shared company credentials: filter customer VMs apart from canary and personal/test machines via host fleet manifest and `instrukt company list`, run rollouts sequentially (canary -> 1h soak -> one customer VM at a time, halt on first failure), and deliver cross-company operator notices one way through each VM's messaging command after operator preview confirmation.
- preconditions = operator access on host box holding host fleet manifest and one-way T3 environment links into target VMs; manifest shape = `hosting/fleet.schema.json` in `instrukt` repository: per company VM slug, environment id, ring, host box, profile, backup key reference (`project/instrukt/spec/feature/distribution/company-guests`); every target VM runs isolated `instrukt` home and connectors (`ops/procedure/hosting`).
## Steps
1. MUST resolve exact target set: read host fleet manifest, filter strictly by requested `ring` (`canary` | `customer`), exclude `suspended` entries and every personal/dev/test machine absent from manifest; confirm exact company slug and connector names inside each target guest (or local single-host) via `instrukt company list`, never guess from titles (`general/principle/grounding`).
2. MUST run upgrades/maintenance as staggered rollout:
   - dispatch first to `canary` VM over one-way T3 link (`general/procedure/ai-to-ai-operations`); verify inside canary `instrukt status`, `instrukt install` (read-only check mode), and `instrukt events status` report zero findings and connected connectors.
   - wait 1-hour observation soak before advancing to first `customer` VM, then re-verify canary health.
   - advance sequentially across `customer` VMs one at a time, verifying health after each; MUST halt immediately on first failure, leave remaining customer VMs untouched, diagnose failed VM, report stopping point and failure evidence to operator.
3. MUST send cross-company operator notices one way with preview-before-send:
   - present operator exact resolved target list (company slug, `ring`, connector, channel/admin destination) and exact notice text; wait for explicit confirmation (`general/policy/leadership`); NEVER send to personal/test machines or unconfirmed recipients.
   - for each confirmed VM in order, dispatch one-way turn over T3 link invoking guest's own `instrukt company message` for that company and connector (check `instrukt company message -h`, `system/policy/context-retrieval`); credentials stay strictly inside each guest.
   - record per-company delivery accounting (sent, skipped, failed with reason) and halt on systematic delivery failure.
## Outputs
- rollouts = per-VM completion and health-check accounting (canary soak result, completed customer VMs, exact halt point on failure).
- notices = operator-confirmed preview and per-company delivery accounting (company, connector, destination, outcome).
## Recovery
- canary/customer VM fails during rollout -> halt immediately leaving remaining VMs untouched, preserve failed VM logs/status, report failure and untouched VMs to operator.
- unreachable T3 link -> confirm VM running on host box, re-link one-way with fresh guest pairing code (`ops/procedure/hosting`), retry single target.
- fleet check raised alert for VM -> read named condition on VM's host box: stopped -> start it and read kernel and host logs for cause before trusting it again; short disk -> free space | grow VM's disk; backup not current -> read guest's own `instrukt status`; T3 link not answering -> as above; VM meant to be down -> mark suspended (`ops/procedure/suspend-and-offboard`). Alert repeats only after condition passed and returned.
- connector rejects notice -> record failed with connector error, continue or pause per failure scope (stop on shared-cause failure), report undelivered companies to operator.
