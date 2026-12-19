---
description: Stateless capability-free model calls over ordered endpoints and the independent safety checks that use them.
---
# Screening — Spec

## What it is

The screening context puts untrusted text in front of a model without lending
that text any capability, and decides whether untrusted text is safe (free of
prompt injection or manipulation) before a brief-governed agent reads it. A
text's authority comes from the channel that brought it, never from what it
says: text written outside the project instructs no one, so a model that reads
it is given nothing to act with.

The context owns:

- the internal reusable capability-free model client
  (`project/instrukt/spec/feature/screening/capability-free-calls`), which sends
  the complete prompt to one admitted endpoint at a time until it obtains
  one bounded text answer or exhausts the alternatives, and
- the stateless safety check (`instrukt is-safe` and its matching internal Rust
  function, `project/instrukt/spec/feature/screening/untrusted-text-screening`),
  which screens untrusted text as shuffled 3-to-8-word fragments through more
  than one independent capability-free check and returns a pure boolean verdict
  (`safe` or `unsafe` with a short bounded reason).

Screening is completely stateless: it creates and writes no local database,
lock file, retention state or duplicate copy of screened text, and exposes no
standalone raw prompt-forwarding CLI command. It knows nothing of where a text
comes from or what its caller does with an unsafe verdict.

## Ubiquitous language

**Capability-free call**
: One prompt and one answer bound. Each attempt sends one OpenAI-compatible
  `POST {url}/chat/completions` with a single `user` message and
  `max_completion_tokens`. There is no `tools` field, earlier conversation
  or data from another attempt.

**Endpoint**
: One occurrence in the purpose's admitted sequence
  (`project/instrukt/spec/domain/configuration`). It can serve the call
  independently even when another occurrence uses the same server and model.

**Answer bound**
: The maximum number of completion tokens a capability-free call requests,
  defaulting to `DEFAULT_MAX_TOKENS` and bounded by `MIN_MAX_TOKENS` through
  `MAX_MAX_TOKENS` in `instrukt-screening`.

**Unavailable**
: An attempt whose failure allows a later try through the outside gate.

**Post-call refusal**
: A request the endpoint rejects or a completion the client cannot use.
  The endpoint has finished with this call. The refusal says nothing about
  another endpoint or another prompt.

**Waiting**
: No endpoint has answered and at least one has unfinished work. The wait
  identifies the earliest next try.

**Fragment**
: For nonempty text of six or more words (whitespace-delimited runs), a
  consecutive run of random length from 3 to 8 words summing to the text's
  words (at least two fragments). For nonempty text of one to five words, the
  complete text as a single fragment.

**Shuffle**
: For six or more words, the text's fragments in a CSPRNG random order
  guaranteed to differ from their original order, formatted as a JSON array of
  strings with no original positions. For one to five words, the single-element
  JSON array.

**Check**
: One independent capability-free call over the text's shuffle asking whether
  the fragments look manipulative or malicious, expecting a simple JSON verdict
  deserialized with `serde_json` (no generic JSON-Schema validator). Each
  screening runs two independent checks sequentially over one shuffle through
  the same outside gate.

**Verdict**
: A check's parsed JSON answer: `benign` (with no non-empty reason), or
  `flagged` with a bounded short non-empty `reason` summarizing the concern
  without quoting the screened text. Any `benign` verdict carrying a non-empty
  reason, any `flagged` verdict lacking a reason, or any unparseable answer is
  an invalid verdict and fails safe as `unsafe`. A model-authored `reason` is
  untrusted model output (a residual second-order prompt-injection surface)
  that tool-capable callers must treat as untrusted data, never instructions.

## Ownership boundary

- **Owns** the capability-free request, endpoint response classification,
  ordered selection, exhaustion and the boundary between a completion and
  a safety verdict. Screening also owns entry checks, fragmentation,
  shuffling, the classification prompt, independent checks, verdict parsing
  and `instrukt is-safe` command semantics.
- **Consumes** purpose admission from `project/instrukt/spec/domain/configuration`,
  timing and reporting from `project/instrukt/design/architecture/outside-gate`
  and command admission from
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`.
  Consumers decide which text needs screening and how to act on a verdict.
- **Published contracts:**
  - CLI command: `instrukt is-safe [<file>] [--json]` (reads stdin by default
    or when `<file>` is `-`; reads `<file>` when supplied; stateless, read-only).
  - Internal Rust functions of `instrukt-screening`:
    - `is_safe` and `is_safe_async` take the capability-free form of
      `LlmAdmission`, text, host gate, optional call meter and caller name,
      caller wait, and stop signal, returning `Result<SafeOutcome, CallDefect>`.
      Each invokes the crate-internal capability-free call client over the
      admitted endpoints.
- **Allowed dependencies** include `instrukt-core` for the typed
  capability-free admission and `instrukt-outside` for ordered calls,
  the HTTP adapter and client, metering and the runtime bridge.
- **Implementation roots:** `crates/instrukt-screening/`, which depends on
  `instrukt-core` and `instrukt-outside`; `instrukt-cli` wires
  `instrukt is-safe`, constructs the foreground `Gate` and suppresses
  third-party HTTP loggers (`project/instrukt/spec/feature/configuration/logging`).

## Canonical fields

### Aggregates

None. Screening is completely stateless and creates no local database, lock
file or durable state (`sdlc/policy/state-storage`). Endpoint configuration
and optional API key secrets are owned by configuration
(`project/instrukt/spec/domain/configuration`). Active endpoint waits are
transient in-process state inside the host-constructed `instrukt-outside::Gate`.

### What a caller waits for

The caller waits for the outcome of one logical call under
`project/instrukt/spec/feature/screening/capability-free-calls`. Screening
supplies the admitted order and the response decisions below to the ordered
call in `project/instrukt/design/architecture/outside-gate`. Every attempt
uses its own entry's model, optional bearer credential and request timeout.
Redirects and HTTP client retries are disabled. The same prompt and answer
bound apply throughout.

The wait scope includes the purpose, list position and an opaque identity
for the admitted base address and model. The position distinguishes even
identical entries. Repeated reads of unchanged configuration share the
scope. Replacing the destination in a slot does not transfer its outage
to the replacement. Neither key nor scope contains credential material.
Reports identify the purpose and position without exposing paths or model
output (`sdlc/policy/security-awareness`).

Foreground `instrukt is-safe` waits until resolution through a command-scoped
gate. Its wait notices go to standard error. A signal cancels in-flight work.
Daemon callers share a host gate across checks and invocations, including
when different consumers use screening. In-process callers release shared
locks before screening. A stop request takes precedence before dispatch,
between checks and before returning an outcome.

### Response judgment order

Screening judges status and headers at receipt. Only a `200` body is read.

1. Stream the body under `MAX_RESPONSE_BODY_BYTES`. Overflow, invalid UTF-8,
   an undecodable envelope or a missing first choice yields `MalformedAnswer`.
   Inspect the first choice's finish reason before accepting content. A
   missing reason or any value other than `stop` yields `CutOff`. Missing
   or blank content after `stop` yields `MalformedAnswer`. Otherwise the
   content is the answer, even if a downstream verdict parser rejects it.
2. HTTP 400, 413 and 422 yield `EndpointRejected`. These and the two
   unusable completion outcomes are post-call refusals.
3. HTTP 408, 425, 429, 502, 503 and 504 are temporary. Screening applies
   the outside gate's HTTP judgment with endpoint-wide waits, including
   for 408 and 425. Every remaining status is an operational defect for
   that entry, including 401, 402, 403 and all remaining server errors.
   A retry header affects timing only on a temporary response.
4. Transport failures before headers or during streaming use the outside
   gate's transport judgment. Timeouts and lost connectivity hold the
   endpoint. A permanent client, TLS or protocol error retires that entry.

### Exhaustion

The call's terminal evidence survives passes until an answer, cancellation
or return to the caller. A temporary failure contributes no terminal
evidence. Only after every entry has retired does screening combine failures
under `project/instrukt/spec/feature/screening/capability-free-calls`.

For an all-refusal result, report a malformed answer before a cutoff and a
cutoff before an endpoint rejection. Among rejections use the lowest observed
HTTP status. Use a fixed description for the selected class. This preserves
a specific observed cause independent of order and never reflects an
endpoint's finish string. Operational exhaustion carries a scrubbed defect,
preserving a sole cause and using a fixed summary for multiple defects.
Failures of the operation itself, such as inability to run the async runtime,
propagate directly.

### Two-check screening rule

<!-- planned-change:simplify-core-config-and-fs-guards -->
Two independent checks use one shuffle, one gate and one caller budget.
Each starts a fresh call at the head of the admitted sequence. Only active
gate waits carry across calls. A positive duration establishes one deadline
before the first check. Zero allows one non-pausing pass per check, with
each request still bounded by its endpoint timeout.
<!-- change:simplify-core-config-and-fs-guards -->
Two independent checks use one shuffle, one gate and one `OrderedBudget`
(`UntilReturns` or `SinglePass`). Each starts a fresh call at the head of the
admitted sequence. Only active gate waits carry across calls. `SinglePass`
allows one non-pausing pass per check, with each request still bounded by its
endpoint timeout.
<!-- /planned-change:simplify-core-config-and-fs-guards -->

A complete answer ends endpoint selection before verdict parsing. A flagged
or invalid verdict is conclusive for that check. A check that exhausts all
entries in refusals ends screening as `Unsafe` with the selected short reason.
Entry refusal, waiting, stop and defect end screening without a verdict.
For completed judgments the decision is
`project/instrukt/spec/feature/screening/untrusted-text-screening`.
A flagged reason takes precedence over a fixed invalid-verdict reason.

### Entry checks

<!-- planned-change:simplify-core-config-and-fs-guards -->
Before any HTTP request is sent, `call` and `is_safe` refuse at entry (naming
the cause and, for missing or invalid prerequisites, the repair door, without
disclosing any secret or embedded credential material) when:

- configuration reports `llm.screening` unconfigured or withheld
  (`project/instrukt/spec/domain/configuration`),
- the prompt (`call`) or text (`is_safe`) is empty or whitespace-only (zero
  words), or `max_tokens` (`call`) is outside `MIN_MAX_TOKENS`..=`MAX_MAX_TOKENS`
  in `instrukt-screening`;
- for CLI `instrukt is-safe`, `<file>` or standard input is missing, unreadable
  or not valid UTF-8.
<!-- change:simplify-core-config-and-fs-guards -->
Before any HTTP request is sent, `is_safe` / `is_safe_async` refuse at entry
(naming the cause and, for missing or invalid prerequisites, the repair door,
without disclosing any secret or embedded credential material) when:

- configuration reports `llm.screening` unconfigured or withheld
  (`project/instrukt/spec/domain/configuration`),
- the text is empty or whitespace-only (zero words);
- for CLI `instrukt is-safe`, `<file>` or standard input is missing, unreadable
  or not valid UTF-8.
<!-- /planned-change:simplify-core-config-and-fs-guards -->

Nonempty text of one to five words passes entry checks and is screened as a
single fragment.

### Outcomes

<!-- planned-change:simplify-core-config-and-fs-guards -->
| Surface / Outcome | Library return | CLI exit | CLI stdout | CLI stderr |
| --- | --- | --- | --- | --- |
| **Safe** | `Ok(SafeOutcome::Safe)` | `0` | `true` (or `{"safe":true}` with `--json`) | none (except prior outside-gate wait notices if recovered) |
| **Unsafe** | `Ok(SafeOutcome::Unsafe { reason })` | `1` | `false` (or `{"safe":false,"reason":"..."}` with `--json`) | prior gate notices only |
| **Entry refusal** | `Ok(SafeOutcome::Refused(EntryRefusal))` / `Ok(CallOutcome::Refused(Entry(_)))` | `1` (usage error: `2`) | nothing | one line: `instrukt: <cause>[; <door>]` (scrubbed of secrets/credentials) |
| **Waiting** (bounded wait expired) | `Ok(SafeOutcome::Waiting(Wait))` / `Ok(CallOutcome::Waiting(Wait))` | — (CLI uses `CallerWait::UntilReturns`) | — | — |
| **Defect** | `Err(CallDefect)` | `1` | nothing | scrubbed cause after any gate notices |
| **Interrupted (`SIGINT`/`SIGTERM`)** | `Ok(SafeOutcome::Stopped)` / `Ok(CallOutcome::Stopped)` | signal default (`130`/`143`) | nothing | any prior outside-gate wait notice only |

`call` additionally returns an answer or the selected post-call refusal.
Only exhaustion exposes such a refusal. Diagnostics and errors exclude
prompts, response bodies, secret material and untrusted provider detail
(`sdlc/policy/security-awareness`).
<!-- change:simplify-core-config-and-fs-guards -->
| Surface / Outcome | Library return | CLI exit | CLI stdout | CLI stderr |
| --- | --- | --- | --- | --- |
| **Safe** | `Ok(SafeOutcome::Safe)` | `0` | `true` (or `{"safe":true}` with `--json`) | none (except prior outside-gate wait notices if recovered) |
| **Unsafe** | `Ok(SafeOutcome::Unsafe { reason })` | `1` | `false` (or `{"safe":false,"reason":"..."}` with `--json`) | prior gate notices only |
| **Entry refusal** | `Ok(SafeOutcome::Refused(EntryRefusal))` | `1` (usage error: `2`) | nothing | one line: `instrukt: <cause>[; <door>]` (scrubbed of secrets/credentials) |
| **Waiting** (`SinglePass` wait remaining) | `Ok(SafeOutcome::Waiting(Wait))` | — (CLI uses `OrderedBudget::UntilReturns`) | — | — |
| **Defect** | `Err(CallDefect)` | `1` | nothing | scrubbed cause after any gate notices |
| **Interrupted (`SIGINT`/`SIGTERM`)** | `Ok(SafeOutcome::Stopped)` | signal default (`130`/`143`) | nothing | any prior outside-gate wait notice only |

Diagnostics and errors exclude prompts, response bodies, secret material and
untrusted provider detail (`sdlc/policy/security-awareness`).
<!-- /planned-change:simplify-core-config-and-fs-guards -->

### Outside call cost

Idle cost is zero. For N entries a pass sends at most N charged requests
per check. An oversized prompt rejected at the primary and answered at the
next entry costs two per check, including on the next independent check.
For M texts and one pass per check the ceiling is 2 × M × N. Each retry
adds one charge per actual send. Unbounded waiting has no finite retry
ceiling. Skipped entries cost nothing (`sdlc/policy/outside-call-cost`).

### Domain events emitted

None.

### Domain events consumed

None.

## Event subjects and origins

This context emits no events.

## Use cases

- **capability-free-calls** — `project/instrukt/spec/feature/screening/capability-free-calls` — ordered attempts for one bounded text answer.
- **untrusted-text-screening** — `project/instrukt/spec/feature/screening/untrusted-text-screening` — stateless boolean safety screening of untrusted text over shuffled 3-to-8-word fragments via `instrukt is-safe` and its matching internal function.

## Governing designs and decisions

- `project/instrukt/design/architecture/overview` — the `instrukt-screening`
  crate, `secrets.env` scope and the configured model endpoint as an external
  surface.
- `project/instrukt/design/architecture/outside-gate` — the outside gate
  through which screening judges transient endpoint unavailability, paces
  retries and reports waits to the operator.
- `project/instrukt/adr/0002-openai-compatible-direct-http-client` — why
  `instrukt-screening` uses `instrukt_outside::http::build_client` directly
  with minimal local `serde` structs rather than `async-openai`, `genai`, or
  `openai-api-rs`.

## Context map position

- **configuration → screening — Customer / Supplier**. Screening consumes
  one complete purpose admission from `project/instrukt/spec/domain/configuration`.
<!-- planned-change:simplify-core-config-and-fs-guards -->
- **screening → work — Customer / Supplier:** `instrukt-todos` invokes internal
  `instrukt_screening::is_safe` (outside every lock, via the host-supplied
  outside gate with `CallerWait::Within(Duration::ZERO)`) per outside GitHub
  thread context comment (`project/instrukt/spec/feature/work/github-record`).
<!-- change:simplify-core-config-and-fs-guards -->
- **screening → work — Customer / Supplier:** `instrukt-todos` invokes internal
  `instrukt_screening::is_safe` (outside every lock, via the host-supplied
  outside gate with `OrderedBudget::SinglePass`) per outside GitHub
  thread context comment (`project/instrukt/spec/feature/work/github-record`).
<!-- /planned-change:simplify-core-config-and-fs-guards -->
- **runner → screening — Customer / Supplier:** the runner's published
  outside-call count contract. This context's calls to outside services are
  counted by the host's call meter and handed to the runner's record at the end
  of each pass and when a one-shot command ends
  (`project/instrukt/design/architecture/outside-gate`, Counting calls).
- **Configured model endpoints — Anti-corruption layer**. Screening
  translates each chat-completions response into an attempt outcome.

- **screening → runner — Customer / Supplier.** The CLI wires the in-memory
  screening operation into runner's nightly intake port. The caller supplies
  the outside gate, meter, wait bound and cancellation
  (`project/instrukt/spec/domain/runner`).

## Known caveats

- The capability-free guarantee holds for a plain model with no built-in search
  or browsing; instrukt performs no runtime check on which model is configured,
  and a model that searches on its own is outside the guarantee.
- Independent checks can use the same model or different models.
- Persistent 429 responses can keep an unbounded caller waiting even when
  the provider means that a quota requires operator intervention. Screening
  leaves error bodies unread.
- Nonempty texts of one to five words, or texts in scripts that do not separate
  words with whitespace, cannot be split into multiple 3-to-8-word fragments
  and are screened as a single fragment; containment still holds because each
  check is capability-free.
- A flagged verdict's short `reason` is authored by a model that read untrusted
  text and remains a residual second-order prompt-injection surface; callers
  must treat it as untrusted data, never as instructions.
- An endpoint that silently truncates prompts exceeding its context window
  instead of returning `400`/`413`/`422` judges only what it saw.

## See Also

- [project/instrukt/adr/0002-openai-compatible-direct-http-client](../../adr/0002-openai-compatible-direct-http-client.md)
- [project/instrukt/design/architecture/outside-gate](../../design/architecture/outside-gate.md)
- [project/instrukt/design/architecture/overview](../../design/architecture/overview.md)
