---
source_sha256: 81c0410696011298079c5eb3c05b64ea24d7a7f1dfb96181097e619805fe1c11
model: gpt-6.2-astra
---
- scope = shell scripts and entrypoints in repos using Bash or a compatible declared shell.
- MUST put executable shell behavior in standalone scripts owned by this policy; config and orchestration only delegate.
- MUST enable `set -euo pipefail` in Bash unless shell lacks feature or script documents intentional narrower error posture.
- MAY substitute declared POSIX-shell or other runtime mechanics with explicit equivalent safety posture.
- MUST quote expansions, use arrays for argument vectors and protect filenames from word splitting and glob expansion.
- PREFER built-ins and direct commands over string-built commands or `eval`.
- MUST keep scripts `shellcheck`-clean under repo config; suppress narrowly, locally, with justification at suppressed line.
- MUST invoke script directly via declared repo task or package surface; NEVER copy command sequence into carrier.
- enforcement = repo shell lint config and review; reviewers reject unquoted data expansion, unjustified `eval`, silent weakening of error posture and embedded shell logic in non-script carriers.
