---
description: "Webhook addresses, the declarations that open them, and how the reacting computer verifies, names and refuses a delivery."
---
# Inbound Webhook Endpoint Framework — Spec

## What it is

A project or a company home opens an inbound source by declaring `webhooks:`
in its own configuration. The ingress stores every delivery whose address has
the form below, unread
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`).
The reacting computer holds the declaring home. It reads the declaration for
each delivery, verifies the original bytes and publishes an ordinary cluster
event, or refuses the delivery.

## Canonical fields

### Declaration and address

```yaml
webhooks:
  erpnext: {verify: native, secret: ${ERPNEXT_HOOK_SECRET}, previous_secret: ${ERPNEXT_HOOK_PREVIOUS_SECRET}}
  github: {verify: github, secret: ${GITHUB_HOOK_SECRET}}
  billing: {verify: hmac-sha256, header: Billing-Signature, secret: ${BILLING_SECRET}, name_from: type}
  sentry: {verify: hmac-sha256, header: Sentry-Hook-Signature, secret: ${SENTRY_SECRET}, name: issue_alert}
  studio: {verify: bearer, secret: ${STUDIO_WEBHOOK_TOKEN}, name: document_saved}
```

Sources sit directly under `webhooks`, keyed by the event domain, with no
direction or `sources` subkey. Domain matches `[a-z][a-z0-9_]*`. Each
registered project and each company home
(`project/instrukt/spec/feature/configuration/company-homes`) can declare
several domains, each selecting its own verification scheme, secret references
and event-name source. The declaring home and its secrets exist on the
reacting computer. The ingress needs neither.

| Source | Derived POST path | Origin and subject |
| --- | --- | --- |
| A project's declared domain | `/hooks/inbound/project/<slug>/<domain>` | Project origin; `inbound_source:<domain>:project:<slug>` subject |
| A company home's declared domain | `/hooks/inbound/company/<name>/<domain>` | Company origin; `inbound_source:<domain>:company:<name>` subject |
| GitHub example | `/hooks/inbound/project/<slug>/github` | Project origin; `inbound_source:github:project:<slug>` subject |

The form of a delivery address is `/hooks/inbound/<kind>/<slug>/<domain>`, with
kind `project` or `company`, a valid slug and a valid domain, and nothing
after it: no further segment and no query. Kind and slug name the origin home;
domain selects its declared source and the event domain. Secrets never occur in
URLs. A person home is vocabulary only and has no address.

The form is all the ingress checks. Whether the home exists and declares the
domain is decided on the reacting computer, so an address that names nothing is
stored like any other and refused there. Declared sources on computers that are
not the reacting computer validate as static configuration and verify nothing.

Three other paths under the same prefix are no delivery addresses. The
conversation path `/hooks/inbound/conversations/<route>` uses the
push-conversation verification boundary in `project/instrukt/spec/domain/runner`,
accepting `POST` deliveries (with single- or multi-message batch admission) and,
for push connector kinds that declare a subscription handshake, `GET`
verification requests whose query parameters are never logged. The sign-in path
`/hooks/inbound/sign-in/<return id>` belongs to
`project/instrukt/spec/feature/runner/mcp-access`, and
`/hooks/inbound/helpdesk/verify/<token>` to
`project/instrukt/spec/feature/company/visitor-assistance`. None of them selects
a source or publishes a domain event.

### Verification schemes

`verify` is required. Supported values are `native`, `github`, `hmac-sha256`
and `bearer`. An unknown scheme such as `stripe` is a validation finding naming
the scheme, never an unauthenticated fallback.

| Scheme | Proof | Event name |
| --- | --- | --- |
| `native` | `X-Hook-Signature: sha256=<hex digest>` over the raw body | The `name` of its own document |
| `github` | `X-Hub-Signature-256: sha256=<hex digest>` over the raw body | GitHub's event header |
| `hmac-sha256` | The declared `header`, a hex digest over the raw body with or without the `sha256=` prefix | `name` or `name_from` |
| `bearer` | One `Authorization` header: `Bearer`, case-insensitive, one ASCII space and the exact token | `name` |

Generic HMAC requires a declared valid HTTP `header` name; the other schemes
use their built-in headers and reject a header override. `native` and `github`
admit neither `name` nor `name_from`. `hmac-sha256` requires exactly one of
them. Static `bearer` authentication is strictly opt-in: it requires a fixed
`name` and refuses `name_from`, so each bearer-authenticated webhook can raise
only its one configured event type. A bearer token is never read from a query
string, a duplicate header or an alternative header. It never satisfies a
signed source, and an HMAC signature never satisfies a bearer source.

Missing secrets, a missing scheme, invalid domains, unknown source fields,
missing or conflicting name sources, invalid fixed names and empty `name_from`
fields are validation findings. Optional fields cannot be null.

Verification precedes any reading of the body. HMAC-SHA256 verification uses
constant-time comparison over the exact bytes the sender sent. A bearer
comparison compares cryptographic digests of the presented and the stored token
in constant time.

### Secrets

`secret` is required; `previous_secret` is optional. Both are raw `${NAME}`
references, never literal signing material. Raw-reference validation precedes
interpolation. On the reacting computer a project source's references resolve
solely from the owner-only machine-local `~/.instrukt/secrets.env`, and a
company source's solely from its home's `secrets.env`, with permission checks on
read under `project/instrukt/spec/feature/configuration/owned-files`. No `.env`,
process environment or working directory supplies a fallback. A missing, blank or
unreadable required value (including a declared previous value) prevents that
declaration from validating on the reacting computer. Other computers, the
ingress included, validate reference shape without needing the values. Responses,
configuration reads and logs expose reference names and the declaring home,
never expanded values.

Current and previous secrets both verify during overlap, without reporting which
matched; removing previous immediately ends its acceptance. Resolved bearer
tokens consist solely of nonempty visible ASCII without whitespace or control
characters.

A `verify: bearer` source's credential is scoped exclusively to that one webhook
and fixed event type: its `secret` and `previous_secret` references cannot be
reused by any other source in the same home's `webhooks:` map (whether bearer or
signed), and on the reacting computer any bearer source whose resolved current
or previous token value matches another readable source's resolved current or
previous secret across registered projects or company homes fails closed without
disclosing values or sibling homes. A `verify: bearer` source also requires a
strict `https` `ingress.url` in the reacting computer's configuration; without
it that bearer source verifies nothing and signed sources are unaffected.

Added, changed, removed and rotated declarations take effect on the next
delivery the reacting computer takes, without restarting anything and without a
change on the ingress. The files are read for it as they are then, also where
the runner still works with the configuration it admitted before.

### Event type, name and data

Every event type is `<domain>.<name>`, with domain solely from the address and
the matching declaration. A name is one or more dot-separated segments, each
matching `[a-z][a-z0-9_]*`. Unknown well-formed event names require no catalog
entry. The envelope extension `inbound_verify` records the verification scheme
so consumers retain protocol provenance independently of the domain-named
subject. No request header supplies session or caller attribution.

A body is read only as far as the declaration names a way to read it:

| Declaration | What is read | Event data |
| --- | --- | --- |
| `verify: native` | instrukt's own document: a JSON object with exactly `name` and an object `payload` | The payload, opaque |
| `verify: github` | GitHub's document (`project/instrukt/spec/feature/runner/github-webhook-normalization`) | The whole document |
| `name_from` or `subject_from` | A JSON object whose named field is read | The whole object, the named field included |
| A fixed `name` alone | Nothing | The body as received |

With a fixed `name` alone, a body of any kind is accepted. Event data then has
`content_type`, the sender's content type or null, and the body unchanged: as
`body` when it is valid UTF-8 text, otherwise as `body_base64`. instrukt makes
no statement about what it contains.

`name_from: <field>` reads that top-level string field, lowercases ASCII letters
and replaces each character other than ASCII letters, digits, underscore or dot
with underscore. The result must match the name grammar. Fixed `name:` must
already match it, and any `name`, `type` or `domain` inside the body stays data
without affecting the event type.

The native document belongs to producers of ours, which map their own domain
vocabulary onto its `name`. A `domain` field in it is refused.

`verify: github` takes a JSON object or `application/x-www-form-urlencoded`
(media-type parameters allowed) with exactly one `payload` field containing that
JSON object. Duplicate fields, additional fields, missing payload, malformed
form or JSON and a nonobject are malformed. Both encodings carry identical event
data; signatures remain over their different original bytes.

### Refusals and retries

The ingress answers every delivery that has the right form in the same way
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`), so
the outcome of verification shows on the reacting computer and never in an
answer to the sender.

| Found on the reacting computer | Effect |
| --- | --- |
| The address names no registered project or company home | Refused: `unknown_home` |
| The home declares no such domain | Refused: `undeclared_source` |
| The signature or bearer token is missing, malformed, duplicated or wrong | Refused: `unauthenticated` |
| A verified body does not have the document, field or name its declaration requires | Refused: `malformed` |
| The event made from a verified body is larger than the event stream's server accepts in one message | Refused: `too_large` |
| The home exists and its configuration or secret cannot be read, a bearer source fails its conditions, or the event cannot be published | Kept and tried again |
| The event was appended, or recognized as a duplicate | Settled |

A refused delivery publishes no event and is removed. A delivery that is kept
holds up no delivery for another home. It is tried again until it settles or
reaches the queue's age bound, soon at first and then at growing intervals of
minutes. `instrukt events status` names each home or source that cannot verify
its deliveries, with the unresolved reference and never a value.

An event can be larger than the delivery it is made from: a body passed on
unread is written as JSON text, and one that is not text in base64. That is why
`too_large` is found only after verification.

`instrukt events status` on the reacting computer shows how many deliveries
wait, how long the oldest has waited, and the refusals: per address and reason,
how many there were and when the latest arrived. A refusal keeps the address,
the reason, the count and the time, and nothing a sender put in headers or body.
The runner keeps them in `state/instrukt.db` for a bounded number of addresses
and counts the remaining refusals together, overlong addresses among them, so a
stranger who tries many addresses cannot grow the store. The refusals of an address the reacting
computer's homes declare are kept in preference to those of unknown ones.

Signature or bearer-token validity authenticates a source; event content remains
untrusted data, not authorization to mutate work
(`system/policy/information-boundaries`).

### External state declarations

External names default to occurrence. A `webhooks.<domain>` source may
set `state: [<name>, …]` and `subject_from: <dotted-payload-field>`. Names omit
the domain prefix and follow the ordinary event-name grammar. State names
require a nonempty subject field declaration. After verification, the field is
read from the document the event's data holds and must be a nonempty string or
number. Its UTF-8 percent-encoded value qualifies the source's ordinary
`inbound_source:<domain>:<kind>:<slug>` subject. A delivery with a missing or
invalid value is refused as malformed. Other names remain occurrences. The
reacting computer records `inbound_delivery: state` as producer metadata
independently of payload text. Pending-state replacement is owned by
procedure-event-delivery.

## Use cases

### UC-IF5: Use native and GitHub sources without a provider handshake

```gherkin
Given a developer has declared a native or GitHub endpoint
When a caller attempts a subscription verification handshake
Then no challenge is echoed and no event is relayed
```

### UC-IF8: Find a delivery whose content does not fit its source

```gherkin
Given a developer's sender correctly signs a delivery whose body does not fit the declared protocol
When the delivery is handled
Then no event is published
And the developer finds the address, the reason and the time among the refused deliveries
```

### UC-IF16: Expose a company's event source

```gherkin
Given a developer has declared a source in a company's home
When that company's producer sends a valid signed request to the source's derived path
Then an event is published whose origin is that company
And whose subject is that company's source
```

### UC-IF17: Expose only declared endpoints

```gherkin
Given a developer has not registered a project, has no home for the named company or has not declared the requested source
When a delivery is sent to its derived path
Then no event is published
And the sender's answer is the one a declared source gives
And the developer finds the address among the refused deliveries
```

### UC-IF18: Authenticate every request before processing it

```gherkin
Given a developer has a declared endpoint reachable even from loopback
When a request has a missing or invalid raw-body signature
Then no event is published and nothing in its body is interpreted
And the developer finds it among the refused deliveries as unauthenticated
```

### UC-IF19: Configure a valid signed source

```gherkin
Given a developer declares a webhook with missing or literal secret references, a missing or unsupported verification scheme or invalid domain, signature-header or name-source settings
When configuration is validated
Then it is refused identifying the declaration or unsupported scheme without exposing signing material
```

### UC-IF20: Add or remove a source without touching the ingress

```gherkin
Given a developer has a running ingress and a separate reacting computer
When they add, edit or remove a project domain source in valid configuration on the reacting computer
Then the next delivery is judged by that declaration without a restart
And nothing on the ingress changes
```

### UC-IF21: Publish a domain fact without teaching instrukt its business schema

```gherkin
Given a developer declares a native domain source and sends a valid signed native document with a new event name and opaque payload
When the delivery is handled
Then the relayed type is domain dot name and its data is exactly the supplied payload
```

### UC-IF22: Correct an invalid native event name

```gherkin
Given a developer sends a signed native document whose name has an invalid or empty segment
When the delivery is handled
Then no event is published and the developer finds it among the refused deliveries as malformed
```

### UC-IF23: Retry a delivery that could not be stored

```gherkin
Given a developer's source sends a delivery while it cannot be stored for the reacting computer
When ingress answers
Then the answer is a transient failure and does not claim successful acceptance
```

### UC-IF24: Recover deliveries after repairing a source's configuration

```gherkin
Given a developer's registered source configuration or declared secret cannot be read on the reacting computer
When a valid delivery for it arrives
Then diagnostics identify the home and unresolved reference without a secret value
And once the developer repairs it the waiting delivery is published as an event
```

### UC-IF25: Receive either GitHub content type

```gherkin
Given a developer sends the same GitHub document as JSON and as the sole form payload field with signatures over each original body
When the deliveries are handled
Then both relay the same document and GitHub event meaning
```

### UC-IF26: Reject an ambiguous GitHub form body

```gherkin
Given a developer sends a signed GitHub form with missing, repeated or additional payload fields or a nonobject document
When the delivery is handled
Then no event is published and the developer finds it among the refused deliveries as malformed
```

### UC-IF27: Rotate signing secrets without dropping valid deliveries

```gherkin
Given a developer has current and previous secret references during rotation
When either secret signs a valid request
Then its event is published without disclosing which secret matched
When the previous reference is removed
Then a request signed only by that old secret publishes no event
```

### UC-IF28: Resolve machine-local signing references without disclosure

```gherkin
Given two projects declare distinct signing references in the same machine-local protected secrets file
When a developer delivers to one source and inspects configuration or diagnostics
Then only that source's referenced value verifies and neither value is printed
And neither a project environment file nor process environment can supply or override the source secret
```

### UC-IF29: Receive a payload-only sender's event name

```gherkin
Given a developer declares a signed source with name_from naming a top-level payload field
When its JSON object supplies a string that normalizes to a valid event name
Then an event is published as domain dot normalized name and preserves the whole body as data
But when the field is absent, nonstring or normalizes to an invalid name
Then no event is published and the delivery is refused as malformed
```

### UC-IF30: Receive a sender's payload in any format

```gherkin
Given a developer declares a source with a fixed valid name and no field to read
When a verified body arrives that is not JSON
Then an event is published as domain dot configured name
And its data holds the body and its content type exactly as sent
```

### UC-IF31: Keep undeclared domains closed

```gherkin
Given a developer declares one domain source for a project
When a correctly signed request targets another undeclared domain
Then no event is published
```

### UC-IF32: Verify a generic HMAC sender

```gherkin
Given a developer declares hmac-sha256 with its signature header and current and previous secrets
When either secret signs the original bytes with a hex digest optionally prefixed by sha256=
Then the verified delivery's event is published
But when the signature is absent, malformed, duplicated or incorrect
Then no event is published
```

### UC-IF33: Isolate sources by their declared domains

```gherkin
Given a developer declares several domains with their own signing references in one project
When identical body bytes arrive at each source
Then each source verifies only its domain's secret and publishes its own domain-qualified type and subject
And source-scoped claims do not suppress another domain's delivery
```

### UC-IF34: Declare external state and its subject

```gherkin
Given a developer declares state names and a payload subject field on a signed webhook source
When verified requests concern different subjects
Then their state classification and distinct typed subjects reach the event stream
And other names remain occurrences
But a missing subject value publishes no event
```

### UC-IF35: Receive a single-event bearer-authenticated webhook

```gherkin
Given an operator configures an HTTPS-backed inbound webhook source for static bearer authentication bound to one fixed event type with its own dedicated token
When a sender posts a body carrying that bearer token, even if the body attempts to name another event
Then only the configured event type is published with the body as opaque data
And a request with a missing, malformed, wrong, or rotated-out bearer token publishes no event
And the bearer token cannot authenticate a signed webhook or another webhook source
```

## Known caveats

- A person home declares no source and has no address.
- WhatsApp handshakes and multi-message delivery (UC-IF3, UC-IF4, UC-IF12) are outside this port and their IDs are not repurposed.
- A sender is never told that its delivery was refused. After connecting a sender, the evidence that it works is the published event; `instrukt events status` shows a refusal.
- Producer registration, TLS and edge abuse protection are operator prerequisites.
- Retransmission is protected only within the cluster stream's duplicate window (`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`); consumers own business idempotency. Senders without a provider delivery ID must include a per-delivery unique value in the body so distinct runs are not suppressed as repeats within that duplicate window.
- On a `verify: bearer` source with `state` and `subject_from`, possession of the token allows choosing the payload subject only within that source's own `inbound_source:<domain>:<kind>:<slug>/…` prefix.

## See Also

- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](single-ingress-webhook-termination.md)
- [project/instrukt/spec/feature/runner/github-webhook-normalization](github-webhook-normalization.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/adr/0014-verify-webhooks-where-their-home-is](../../../adr/0014-verify-webhooks-where-their-home-is.md)
