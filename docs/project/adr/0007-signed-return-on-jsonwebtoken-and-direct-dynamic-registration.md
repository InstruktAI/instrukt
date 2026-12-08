---
description: Carry the OpenID Connect hybrid-flow relying-party pieces of the MCP sign-in's signed return on the already-adopted jsonwebtoken and rmcp stack — an in-house OIDC claim layer and a direct RFC 7591 registration request — instead of adopting openidconnect.
number: 7
date: 2026-12-08
---

# Signed Return on jsonwebtoken and a Direct Dynamic Registration Request — ADR

## Context

The runner's MCP sign-in needs a third issuer proof for authorization servers
that announce neither RFC 9207 nor are accepted by the operator: the signed
return, the OpenID Connect hybrid response `code id_token`. Two relying-party
pieces carry it that the runner does not have today:

1. **Verifying the returned ID token before the code is used** (OpenID Connect
   Core 1.0 §3.3.2.11–12, §3.1.3.7): signature under the issuer's published
   key set, `iss`, `aud` and `azp`, `exp`, `nbf`, `iat`, `nonce`, and `c_hash`
   (the left half of the algorithm's SHA-2 digest of the code).
2. **Registering a dynamic client that may use `code id_token`** (RFC 7591;
   OpenID Connect Dynamic Client Registration 1.0 §2, which pairs
   `code id_token` with the `authorization_code` and `implicit` grants) and
   reading whether the answer granted it.

What the runner already holds:

- `jsonwebtoken` 9.3.1 (on `ring`), pinned in the workspace and used to verify
  the token endpoint's ID token (`iss`, `aud`, `exp`, nonce) against a key set
  fetched fresh from the discovered `jwks_uri`. Its `Validation` enforces only
  `exp`, `nbf`, `aud`, `iss`, `sub` as required claims, refuses a validation
  holding algorithms of more than one key family, and accepts an array `iss`;
  OIDC rules beyond those are the caller's.
- `rmcp` 3.12 with `oauth2` 5 for discovery, PKCE, the authorization URL, the
  token exchange with its RFC 9207 `iss` check, and dynamic registration.
  `AuthorizationManager::register_client` sends a fixed
  `response_types: ["code"]` and returns only the client configuration,
  dropping the answer's metadata; `oauth2` has no registration client.

The maintained Rust OpenID Connect relying-party library, `openidconnect`
4.1.0, provides both pieces (`IdTokenVerifier` with `AuthorizationCodeHash`,
and a registration module). Its manifest makes RustCrypto `rsa` 0.9, `p256`,
`p384` and `ed25519-dalek` unconditional dependencies, `rsa` at `^0.9.2`.
`rsa` 0.9 carries RUSTSEC-2023-0071 (Marvin timing side channel), patched only
from `rsa` 0.10, which that requirement cannot take; the repository's
`cargo deny` configuration denies advisories unless listed in its `ignore` set,
where this one is not.

`sdlc/policy/substrate-anchoring` requires adopting a maintained library for an
external protocol unless a grounded record proves a gap that adopting or
bridging it cannot close.

## Decision

Carry both pieces on the stack the runner already adopts, without
`openidconnect`:

- The ID token of a signed return is verified by `jsonwebtoken` — one
  algorithm per decode, the header's, after it is checked against the
  algorithms pinned at sign-in start — with a runner-owned OIDC claim layer on
  top for the rules `jsonwebtoken` does not enforce (single-string `iss`,
  numeric `iat` with its lower bound, `azp`, `nonce`, `c_hash`). The same
  verifier serves the token endpoint's ID token, so the runner keeps one ID-token
  verifier and one key model.
- A dynamic registration that asks for the signed return is sent by the runner
  itself as an RFC 7591 request over its existing admitted HTTP client, with
  `response_types` `code` and `code id_token` and the grants they need, and its
  answer is read for whether `code id_token` was granted. Registrations that do
  not ask for it keep using `rmcp`.
- The authorization URL keeps coming from `rmcp`; the runner rewrites its one
  `response_type` parameter for a signed return, as it already appends `nonce`.

## Alternatives Considered

- **Adopt `openidconnect` 4 for the ID-token check and the registration.**
  Rejected: it brings a second JOSE stack beside `jsonwebtoken` and an advisory
  the dependency policy denies, which would need a standing `cargo deny`
  exception for a timing side channel in RSA, the algorithm family every
  provider in use signs with. The ID-token check would then exist in two
  libraries with two key models (the token endpoint's verification on
  `jsonwebtoken`, the signed return's on `openidconnect`), or the existing
  verification would be rewritten onto the advisory-carrying stack. The rules
  it would supply beyond `jsonwebtoken` are a handful of comparisons over
  already-verified claims and one digest, all fixed by OpenID Connect Core.
- **Use `rmcp`'s `register_client`.** Rejected: its request type is
  crate-private with `response_types` fixed to `code`, and it discards the
  answer, so it can neither ask for `code id_token` nor report whether it was
  granted. Changing `rmcp` upstream (caller-chosen response types, the full
  answer returned) is the bridge that would retire the runner's own request;
  it is not available in the pinned release.
- **Add `openidconnect` for registration only.** Rejected: the same dependency
  and advisory for a single JSON request and answer the admitted HTTP client
  already carries.

## Consequences

- **Positive:** One ID-token verifier, on the library the runner already
  pins, for both the token endpoint's and the signed return's ID tokens; no new
  JOSE stack and no new `cargo deny` exception.
- **Positive:** Registrations for servers that do not take a signed return are
  sent exactly as before, so no working sign-in changes.
- **Negative:** The runner owns the OIDC claim rules `jsonwebtoken` leaves to
  the caller, and must track any change to them in OpenID Connect Core; their
  correctness rests on the runner's own tests rather than a library's.
- **Negative:** The runner owns one RFC 7591 request and answer beside `rmcp`'s
  registration. If `rmcp` gains caller-chosen response types and returns the
  answer, that path should move back to it.
- **Negative:** Re-evaluating `openidconnect` is warranted once a release
  depends on `rsa` 0.10 or later (outside RUSTSEC-2023-0071), or if the runner
  grows further OIDC relying-party surface (signed request objects, JARM,
  logout).

## See Also

- [project/instrukt/adr/0002-openai-compatible-direct-http-client](0002-openai-compatible-direct-http-client.md)
- [project/instrukt/spec/domain/runner](../spec/domain/runner.md)
- [project/instrukt/spec/feature/runner/mcp-access](../spec/feature/runner/mcp-access.md)
