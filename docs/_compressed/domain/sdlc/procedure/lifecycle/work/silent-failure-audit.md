---
source_sha256: af98019878c96499800b0ca4eac63a3e725dff9b6d932181add15eb3297cab0e
model: gpt-6.2-astra
---
- preconditions = files with error handling, fallbacks or retries available; project logging patterns and error identifier conventions known or discoverable.
1. Locate error handling paths
- MUST find all in-scope try/catch blocks, error callbacks, fallback values, optional chaining and retries.
2. Evaluate each handler
- MUST check logging context (request ID, user, operation) and level, clear actionable user feedback, catch specificity (broad `Exception`, `Error`, `*` hide unexpected failures), misleading silent fallback and observability of degradation, correct propagation (rethrow, transform or swallow).
3. Flag hidden failures
- MUST flag empty catches, log-and-continue without informing caller, masking defaults (`catch { return [] }`), optional chaining obscuring null/undefined propagation and retries without escalation.
4. Report each issue
- MUST give file:line, severity, description, errors potentially masked and remediation guidance; rank by blast radius, silent state corruption and hidden user-facing failures highest.
- MUST prioritize public API boundaries, data mutations and user-facing flows when scope exceeds one pass; unclear logging patterns -> inspect existing error sites before reporting gaps.
