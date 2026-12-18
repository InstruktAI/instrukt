---
visibility: internal
number: 10
date: 2026-12-16
description: Use narrow Rust clients for Teams Bot Connector and Graph operations over an injected HTTP transport with library authentication.
---
# Use Narrow Teams REST Clients — ADR

## Context

One company bot receives [Bot Connector activities](https://learn.microsoft.com/en-us/azure/bot-service/rest-api/bot-framework-rest-connector-authentication)
and posts answers. Reading the addressed record, the rest of its thread,
directory evidence and [shared files](https://learn.microsoft.com/en-us/graph/api/driveitem-get-content)
also takes Microsoft Graph. A file read can redirect to a preauthenticated
URL. The caller needs to inspect that destination before connecting, omit
authorization on the second request and stop the stream at its byte limit.
It needs status and rate headers before decoding even a failed response.
Every network attempt counts, and an uncertain post cannot be replayed by
an inner retry layer (`project/instrukt/design/architecture/outside-gate`).

## Decision

Implement only the required Bot Connector and Graph REST operations in a
standalone Rust library with an injected single-attempt HTTP transport.
Use the existing `oauth2` client credentials grant and `jsonwebtoken` verifier
with Microsoft's Connector validation profile. Use the existing HTTP stack
in the host adapter. Keep Microsoft types and error handling usable without
the host, its service lifecycle or its conversation model.

## Alternatives Considered

- [Microsoft Teams SDK](https://github.com/microsoft/teams-sdk) handles the
  channel in supported languages. A sidecar adds another executable, secret
  boundary and cross-process contract between the existing receiver and
  Rust conversation host. It still needs a bridge for individual transport
  attempts and leaves no independent Rust client.
- [muss-teams 0.3.1](https://docs.rs/crate/muss-teams/0.3.1/source/Cargo.toml)
  offers a framework-neutral handler and Graph support. Its Rust requirement
  exceeds both the workspace minimum and pinned toolchain. Even a compiler
  upgrade leaves its production [Graph egress](https://docs.rs/crate/muss-teams/0.3.1/source/src/adapters/secondary/graph/egress.rs)
  and [Connector egress](https://docs.rs/crate/muss-teams/0.3.1/source/src/adapters/secondary/connector/egress.rs)
  on its own HTTP client. A wrapper around a completed operation cannot
  enforce a caller's streaming bound or account for each wire attempt.
- [autumn-plugin-teams 0.3.0](https://docs.rs/crate/autumn-plugin-teams/0.3.0/source/src/auth.rs)
  checks endorsements and allows a transport implementation. Its verifier,
  activity check and [client constructor](https://docs.rs/crate/autumn-plugin-teams/0.3.0/source/src/client.rs)
  are crate-private. Using the plugin to obtain them brings its application
  state, token refresh and retry decisions into the host. The narrower
  [systemprompt-teams 0.30.1 client](https://docs.rs/crate/systemprompt-teams/0.30.1/source/src/client.rs)
  consumes the error body as text and its verifier lacks channel endorsement
  checks. Replacing those paths removes the operations we would adopt.
- [graph-rs-sdk 3.0.1](https://docs.rs/crate/graph-rs-sdk/3.0.1) has useful
  generated requests. Its [graph-http 3.0.0 client](https://docs.rs/crate/graph-http/3.0.0/source/src/client.rs)
  builds its own client with automatic redirects even with retries off.
  Checking the final response comes too late. Using generated paths alone
  leaves URL validation, authenticated execution and pagination to the
  caller. [io-msgraph 0.11.1](https://docs.rs/crate/io-msgraph/0.11.1)
  separates I/O but its resource coverage lacks these Teams operations.
- [Azure Identity](https://github.com/Azure/azure-sdk-for-rust/tree/main/sdk/identity/azure_identity)
  supplies client-secret credentials and caching. The adopted OAuth library
  already supports this grant with a caller-provided HTTP client. Another
  credential stack supplies neither channel checks nor message operations.

## Consequences

The same bounded client works at ingress and in a conversation host. The
project owns wire compatibility, key rotation handling, permission changes,
pagination and redirect policy. It must track Microsoft's changes and
exercise both successful and rejected exchanges. Reconsider a native SDK
when its public interface admits the host's transport and authentication
requirements without replacing those parts of the SDK.
