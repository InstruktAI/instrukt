---
description: Send OpenAI-compatible multipart audio transcription calls from instrukt-company directly through instrukt-outside's reqwest client with a minimal local serde response struct instead of adopting async-openai, genai, or openai-api-rs.
number: 6
date: 2026-12-07
---

# Direct OpenAI-Compatible Audio Transcription Client Under the Outside Gate — ADR

## Context

`instrukt-company` calls one OpenAI-compatible HTTP endpoint (`POST {url}/audio/transcriptions`) with `multipart/form-data` (`file`, `model`, `response_format=json`) to transcribe company members' voice messages against local servers (such as `mlx-audio`) and cloud endpoints configured under global `llm.transcription`.

`project/instrukt/adr/0002-openai-compatible-direct-http-client` adopted a direct `reqwest` transport over `instrukt-outside::Gate` for `instrukt-screening`'s `POST {url}/chat/completions` endpoint and named Audio as a trigger to revisit adopting a Rust OpenAI SDK. Under `sdlc/policy/substrate-anchoring`, adding a second OpenAI-compatible endpoint requires re-examining the maintained Rust SDKs against the audio transcription path's governing contracts:

1. **Single retry layer with `Retry-After` preservation (`project/instrukt/design/architecture/outside-gate`):** Every try routes through `instrukt-outside::Gate::attempt_async` (pacing bounded JetStream redeliveries via `KeyedOutcome::RetryAfter`) and `instrukt_outside::http::judge_response` / `judge_reqwest_error` with zero secondary retry loops and no SDK-fighting middleware shim.
2. **Pre-body status/header judgment and bounded streaming reads (`sdlc/policy/security-awareness`, `project/instrukt/spec/domain/company`):** `(status, headers, received_at)` is judged before reading any response body, non-`200` bodies stay unread, and `200 OK` bodies stream under a 1 MiB cap (`read_bounded_body`) before JSON parsing so oversized or stalled responses cannot exhaust memory or mask status classification.
3. **Zero audio, transcript, raw-body, or credential leakage (`sdlc/policy/security-awareness`, `sdlc/policy/observability`, `project/instrukt/spec/feature/configuration/owned-files`):** Neither uploaded audio bytes, returned transcripts, unredacted raw endpoint error bodies, nor API keys may appear in logs or operator status — including inside long-lived daemon processes (`instrukt run`) where third-party loggers are active — and process environment variables must never supply or override credentials.
4. **Universal OpenAI-compatible interoperability:** Local servers (`mlx-audio`, Whisper servers) and cloud endpoints return `{"text": "..."}` (optionally alongside extra vendor fields) for `response_format=json`, and non-OpenAI gateways may return plain-text or HTML `4xx`/`413`/`422`/`429` error bodies.

Re-examining the three maintained Rust OpenAI SDKs on the `Audio::transcriptions().create(...)` path establishes that the structural incompatibilities documented in `project/instrukt/adr/0002-openai-compatible-direct-http-client` persist unchanged on Audio:

- **`async-openai` (`0.43.0`, `reqwest ^0.13`):** `client.audio().transcription().create(...)` executes through the exact same `Client::execute_response` -> `read_error_response` / `read_response` pipeline in `src/client.rs`:
  1. Buffers both `200 OK` and non-`2xx` bodies unbounded via `response.bytes().await` with no streaming body cap.
  2. Discards `HeaderMap` / `Retry-After` on error responses and loses HTTP `StatusCode` when a non-JSON `4xx` body falls through to `OpenAIError::JSONDeserialize`.
  3. Emits unredacted raw response bodies via `tracing::warn!` (`read_error_response`) and `tracing::error!` (`map_deserialization_error`), directly violating the zero-raw-body and zero-transcript logging guarantee inside `instrukt run`.
  4. Hardcodes `OpenAIRetryLayer::default()` as a second retry loop outside `instrukt-outside::Gate`; bypassing `execute_response` via a custom `tower::Service` replaces the SDK's transport and error pipeline with a fighting shim forbidden by `outside-gate`.
- **`genai` (`0.7.6`, `reqwest ^0.13`):** Buffers success and error responses unbounded via `res.text().await?` before returning status or headers, embeds raw response bodies in `Error::Display`, and does not provide a non-buffering pre-body hook for multipart audio transcription.
- **`openai-api-rs` (`10.0.2`):** Pins `reqwest ^0.12`, incompatible with the workspace's `reqwest 0.13` and `instrukt_outside::http::build_client`.

Meanwhile, `reqwest 0.13` is already a workspace dependency; enabling its `"multipart"` feature provides `reqwest::multipart::Form` and `Part::bytes` with zero additional third-party SDK dependencies and full compatibility with `instrukt_outside::http`.

## Decision

Implement `instrukt-company`'s OpenAI-compatible audio transcription adapter directly over `instrukt_outside::http::build_client` (`reqwest` 0.13 with `"multipart"`, `follow_redirects: false`) and the host-supplied `instrukt-outside::Gate` behind an internal `Transcriber` port, using a minimal lenient local `serde` response struct (`{ text: Option<String> }`).

Each try builds one `POST {url}/audio/transcriptions` `multipart/form-data` request (`file` with bounded in-memory bytes, safe filename carrying an audio extension, and MIME type; `model`; `response_format=json`; optional `Authorization: Bearer` header only when configured), stamps `received_at = gate.now()` on response header receipt, judges `(status, headers, received_at)` before reading any body (`429`/`408`/`425`/`5xx` and transient transport errors as `Unavailable` via `instrukt_outside::http::judge_response` / `judge_reqwest_error`; non-transient `4xx`, `3xx`, and non-`200` `2xx` as terminal untranscribable outcomes with unread bodies), streams only `200 OK` bodies under a 1 MiB cap, requires non-empty trimmed `text`, scrubs all errors with `reqwest::Error::without_url()` and `redact_url`, and never logs audio bytes, transcripts, raw bodies, or credentials.

Keep transcription transport ownership inside `instrukt-company` rather than importing `instrukt-screening`: the two contexts have independent domain semantics and failure contracts (chat completions for safety screening vs. multipart speech-to-text for company messages), and both already share the common HTTP and retry primitives in `instrukt-outside::http`.

## Alternatives Considered

- **Adopt `async-openai` (`audio` + `middleware` features):** Rejected because `client.audio().transcription().create(...)` runs through `execute_response` / `read_error_response` / `read_response`, retaining unbounded body buffering, `Retry-After` and status loss on non-JSON `4xx`, raw-body `WARN`/`ERROR` logging inside the daemon process, and a second retry layer unless bypassed by a fighting Tower shim.
- **Adopt `genai` or `openai-api-rs`:** Rejected for unbounded pre-status buffering and raw-body `Display` leakage (`genai`) and `reqwest ^0.12` incompatibility (`openai-api-rs`).
- **Share a combined OpenAI client inside `instrukt-screening` and depend on `instrukt-screening` from `instrukt-company`:** Rejected because `instrukt-screening` owns capability-free chat-completions safety screening (`project/instrukt/spec/domain/screening`), whereas voice-message transcription belongs to `company` (`sdlc/policy/domain-ownership`). Coupling `instrukt-company` to `instrukt-screening` would conflate two bounded contexts merely to share ~30 lines of HTTP setup that `instrukt-outside::http` already factors out.

## Consequences

- **Positive:** `instrukt-company` keeps a small, self-contained (~150-line) multipart audio client over `instrukt_outside::http::build_client` and `reqwest`'s `"multipart"` feature with zero new third-party SDK dependencies, zero workspace crate-dependency changes, and zero `deny.toml` exceptions.
- **Positive:** `instrukt-outside::Gate` remains the single retry/availability layer with `Retry-After` preservation and shared per-`(host[:port], model)` cooldowns across concurrent company conversation workers; `200 OK` transcript responses stay capped at 1 MiB while streaming; and audio, transcripts, raw bodies, and credentials never enter logs.
- **Positive:** Placing transcription behind an internal `Transcriber` port in `instrukt-company` keeps provider-neutral message-attachment routing isolated from HTTP transport details and testable through the port or a loopback HTTP fake.
- **Negative:** `instrukt` now maintains two small direct OpenAI-compatible HTTP adapters (`POST /chat/completions` in `instrukt-screening` and `POST /audio/transcriptions` in `instrukt-company`). If OpenAI's audio transcription multipart/JSON surface changes, `instrukt-company` must update its adapter directly (a narrow surface of three form fields and one response field).
- **Negative:** Re-evaluating SDK adoption remains warranted if a future `async-openai` release adds pre-body status/header hooks without raw-body logging, bounded streaming reads, and non-retrying execution, or if `instrukt` expands to broad multi-endpoint OpenAI API coverage.

## See Also

- [project/instrukt/adr/0002-openai-compatible-direct-http-client](0002-openai-compatible-direct-http-client.md)
- [project/instrukt/design/architecture/outside-gate](../design/architecture/outside-gate.md)
- [project/instrukt/design/architecture/overview](../design/architecture/overview.md)
- [project/instrukt/spec/domain/company](../spec/domain/company.md)
