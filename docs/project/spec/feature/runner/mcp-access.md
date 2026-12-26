---
description: MCP access — agents reach declared MCP servers through `instrukt mcp list|list-tools|call`; a server is declared machine-wide or in a company home, its tools load only when listed, and a call carries the speaker's login, stored or signed in once in the person's own browser, or the company's own when nobody is asking.
binding_reservations:
  UC-MA16: remove-mcp-on-behalf-of-access
---
# MCP Access — Spec

## What it is

An agent reaches an MCP server through `instrukt mcp`, never through its
agent program's own settings. A server is declared once, for the machine or
for one company. Listing servers costs one line each; a server's tools enter
the agent's context only when it lists them. A call carries the right login by
code: the person being answered, the company itself when nobody is asking, or
the machine operator's own login on a machine-wide server. A signed-in login is
obtained once in the person's or operator's own browser when a call first needs
it; instrukt keeps that login encrypted at rest and renews it itself for as
long as the server lets it.

<!-- planned:company-mcp-oauth -->

A company's own login is a stored value or a signed-in login. For a signed-in
one an administrator requests a link once, the company's designated account
signs in through it, and work that runs with nobody asking uses that login and
keeps it renewed.

<!-- /planned:company-mcp-oauth -->

## Canonical fields

### Declaration

```yaml
mcp:
  erpnext:
    url: https://erp.example.com/api/v2/mcp
    description: Operate the company's ERPNext records
    credential: erpnext
    login: ${ERPNEXT_AGENT_LOGIN}
  books:
    url: https://books.example.com/mcp
    description: Read and keep the company's books
    speaker_login: sign-in
    login: ${BOOKS_AGENT_LOGIN}
    sign_in:
      scopes: [all]
      identity:
        url: https://books.example.com/api/method/frappe.auth.get_logged_user
        email_field: message
```

<!-- planned-change:company-mcp-oauth -->

| Field | Contract |
| --- | --- |
| `mcp.<name>` | The server's name, following the grammar of a project slug. Declared in the global layer for the computer, or in a company home for work done for that company. |
| `url` | The server's network address. Required. It is an `https` address, or an `http` address on this computer's loopback; any other address is a validation finding, because a login would cross the network unprotected. |
| `description` | One line saying what the server is for; `list` shows it. Required. A description that spans lines is a validation finding. |
| `allow_in_jail` | Company home only, optional, `true` or `false` (the default): explicit opt-in permitting jailed stranger-facing procedures to invoke tools on this server through the guest command proxy (`project/instrukt/spec/feature/runner/procedure-isolation`). Servers omitting `allow_in_jail` or setting `false` are refused in jailed turns. Setting `allow_in_jail: true` requires a company `login` or an open server (never `credential` or `speaker_login: sign-in` without `login`). |
| `speaker_login` | Company home only: how a speaker's login is obtained. `stored`, the default: the value stored for the speaker's member entry under `credential`. `sign-in`: the speaker signs in to the server once, and instrukt keeps that login (see Sign-in). |
| `credential` | Company home only, with `speaker_login: stored`: the name under `members.<member>.credentials` whose value a speaker's call carries (`project/instrukt/spec/feature/configuration/company-homes`). |
| `login` | A `${NAME}` reference, never a literal value. In a company home it is the company's own service login, references that home's secrets file, may stand alone for host-side company capabilities (such as `email_responders` or `helpdesk.customer_lookup`) without setting `credential`, `speaker_login: sign-in`, or `allow_in_jail: true`, and is carried only by a call with no speaker (or by an admitted jailed turn when `allow_in_jail: true`); it is a stored value whatever `speaker_login` says. In the global layer it is the machine's own static login, references the machine's secrets file, and is mutually exclusive with `sign_in`. |
| `sign_in` | In a company home with `speaker_login: sign-in`, or directly in the global layer (mutually exclusive with `login`): enables and configures interactive OAuth browser sign-in (see Sign-in). Declaring `sign_in` on a global server marks it authenticated (not open), so it is never offered to company sessions. |
| `sign_in.mode` | Under `sign_in`, optional: `authorization-code`, the default and only mode: interactive browser sign-in. |
| `sign_in.scopes` | Under `sign_in`, optional: the scopes a sign-in asks for. Without it the scopes follow the MCP authorization specification's scope selection: those the server names when it refuses a call without a login, otherwise those its resource metadata lists, otherwise none. |
| `sign_in.client_ref` | Required for global `sign_in`, optional for company sign-in: the key name of a reusable host-level OAuth client declared under global `mcp_clients.<name>` (`~/.instrukt/instrukt.yaml`). Mutually exclusive with `sign_in.client`. Shares one host-level registration and return address across the host and every company that references it, without exposing the host's secrets to any company home. |
| `sign_in.client.id`, `sign_in.client.secret` | Company home only, with `speaker_login: sign-in`, optional: references into the company home's secrets file to a client registered with the authorization server beforehand. `id` is required when `client` is declared; `secret` only for a client that has one. Mutually exclusive with `sign_in.client_ref`. Without `client_ref` or `client`, instrukt registers its own client dynamically where the server offers registration (see Registrations). |
| `sign_in.client.signed_return` | With `sign_in.client`, optional, `true` or `false` (the default): the operator's statement that the declared client is registered with the authorization server for the `code id_token` response type, so that its registration permits the signed return (see The signed return). instrukt cannot read a client's registration at the authorization server; it relies on this statement. |
| `sign_in.accept_return_without_issuer` | Under `sign_in`, optional, `true` or `false` (the default): the operator's acceptance of a return that does not name its issuer, for a server whose authorization server does not announce that it names itself on the return (see The return path and the issuer). |
| `sign_in.identity.url`, `sign_in.identity.email_field` | Company home only, with `speaker_login: sign-in`, optional, together: a request that answers who signed in, for a server whose authorization server is no OpenID Provider. `url` is an absolute `https` address without credentials or fragment, which the operator trusts to receive this server's tokens; instrukt sends a `GET` to it with the new access token and reads the email address from `email_field`, a dot-separated path into the JSON answer. |

<!-- change:company-mcp-oauth -->

| Field | Contract |
| --- | --- |
| `mcp.<name>` | The server's name, following the grammar of a project slug. Declared in the global layer for the computer, or in a company home for work done for that company. |
| `url` | The server's network address. Required. It is an `https` address, or an `http` address on this computer's loopback; any other address is a validation finding, because a login would cross the network unprotected. |
| `description` | One line saying what the server is for; `list` shows it. Required. A description that spans lines is a validation finding. |
| `allow_in_jail` | Company home only, optional, `true` or `false` (the default): explicit opt-in permitting jailed stranger-facing procedures to invoke tools on this server through the guest command proxy (`project/instrukt/spec/feature/runner/procedure-isolation`). Servers omitting `allow_in_jail` or setting `false` are refused in jailed turns. Setting `allow_in_jail: true` requires a company `login` or an open server (never `credential`, `speaker_login: sign-in` or `sign_in.company_account` without `login`). |
| `speaker_login` | Company home only: how a speaker's login is obtained. `stored`, the default: the value stored for the speaker's member entry under `credential`. `sign-in`: the speaker signs in to the server once, and instrukt keeps that login (see Sign-in). |
| `credential` | Company home only, with `speaker_login: stored`: the name under `members.<member>.credentials` whose value a speaker's call carries (`project/instrukt/spec/feature/configuration/company-homes`). |
| `login` | A `${NAME}` reference, never a literal value. In a company home it is the company's own service login, references that home's secrets file, may stand alone for host-side company capabilities (such as `email_responders` or `helpdesk.customer_lookup`) without setting `credential`, `speaker_login: sign-in`, or `allow_in_jail: true`, and is carried only by a call with no speaker (or by an admitted jailed turn when `allow_in_jail: true`); it is a stored value whatever `speaker_login` says, and is mutually exclusive with `sign_in.company_account`. In the global layer it is the machine's own static login, references the machine's secrets file, and is mutually exclusive with `sign_in`. |
| `sign_in` | In a company home with `speaker_login: sign-in`, `sign_in.company_account` or both, or directly in the global layer (mutually exclusive with `login`): enables and configures interactive OAuth browser sign-in (see Sign-in). Declaring `sign_in` on a global server marks it authenticated (not open), so it is never offered to company sessions. |
| `sign_in.mode` | Under `sign_in`, optional: `authorization-code`, the default and only mode: interactive browser sign-in. |
| `sign_in.company_account` | Company home only, optional: the email address of the account that signs in for the company itself. Declaring it makes the company's own login a signed-in one (see A company's own sign-in). It stands with or without `speaker_login: sign-in`, which decides how members sign in. |
| `sign_in.scopes` | Under `sign_in`, optional: the scopes a sign-in asks for. Without it the scopes follow the MCP authorization specification's scope selection: those the server names when it refuses a call without a login, otherwise those its resource metadata lists, otherwise none. |
| `sign_in.client_ref` | Required for global `sign_in`, optional for company sign-in: the key name of a reusable host-level OAuth client declared under global `mcp_clients.<name>` (`~/.instrukt/instrukt.yaml`). Mutually exclusive with `sign_in.client`. Shares one host-level registration and return address across the host and every company that references it, without exposing the host's secrets to any company home. |
| `sign_in.client.id`, `sign_in.client.secret` | Company home only, optional: references into the company home's secrets file to a client registered with the authorization server beforehand. `id` is required when `client` is declared; `secret` only for a client that has one. Mutually exclusive with `sign_in.client_ref`. Without `client_ref` or `client`, instrukt registers its own client dynamically where the server offers registration (see Registrations). |
| `sign_in.client.signed_return` | With `sign_in.client`, optional, `true` or `false` (the default): the operator's statement that the declared client is registered with the authorization server for the `code id_token` response type, so that its registration permits the signed return (see The signed return). instrukt cannot read a client's registration at the authorization server; it relies on this statement. |
| `sign_in.accept_return_without_issuer` | Under `sign_in`, optional, `true` or `false` (the default): the operator's acceptance of a return that does not name its issuer, for a server whose authorization server does not announce that it names itself on the return (see The return path and the issuer). |
| `sign_in.identity.url`, `sign_in.identity.email_field` | Company home only, optional, together: a request that answers who signed in, for a server whose authorization server is no OpenID Provider. `url` is an absolute `https` address without credentials or fragment, which the operator trusts to receive this server's tokens; instrukt sends a `GET` to it with the new access token and reads the email address from `email_field`, a dot-separated path into the JSON answer. |

<!-- /planned-change:company-mcp-oauth -->

Global `mcp_clients.<name>` (declared only in `~/.instrukt/instrukt.yaml`) holds
reusable host-level OAuth clients whose `issuer` (required authorization server
issuer URL), `id` (required `${NAME}` reference into `~/.instrukt/secrets.env`),
`secret` (optional `${NAME}` reference), and optional one-line `description`
pin the shared client to one authorization server. Before sending the host
client's secret to any authorization server endpoint, sign-in verifies that the
server's discovered authorization server issuer matches `mcp_clients.<name>.issuer`;
any mismatch is refused so a company declaration can never redirect a host client
secret to another server. The discovered issuer is the one the authorization
server's own metadata names, compared character for character; `instrukt mcp
discover` reports it as `issuer`.

A global `mcp_clients.<name>` may also carry `signed_return`, `true` or `false`
(the default), with the meaning `sign_in.client.signed_return` has for a
company's declared client: the operator's statement that the host client is
registered with its authorization server for the `code id_token` response
type. It holds for every company that references the host client.

`instrukt config schema --company <name> mcp` shows these fields with their
contracts for a company home, and `instrukt config schema --global mcp` (and
`mcp_clients`) for the computer
(`project/instrukt/spec/feature/configuration/configuration-editing`).

A declaration that carries none of `credential`, `login`, `speaker_login:
sign-in` and `sign_in` is an open server: its calls carry no login. A company
home's declaration takes the place of a machine-wide declaration of the same
name for that company's work.

A shared company API key impersonating arbitrary users is not supported;
`speaker_login` takes only `stored` or `sign-in`.

<!-- planned-change:company-mcp-oauth -->

These are validation findings naming the server and the field: an unknown
field; a literal `login`, `mcp_clients` or client value; `allow_in_jail`,
`speaker_login`, `credential`, `sign_in.client` or `sign_in.identity` outside
a company home; a non-boolean `allow_in_jail`; `allow_in_jail: true` combined
with `credential` or `speaker_login: sign-in` without a company `login`;
global `sign_in` without `client_ref`;
`login` and `sign_in` set together in the global layer; `mcp_clients` outside
the global layer; `speaker_login: stored` without `credential`;
`speaker_login: sign-in` together with `credential`; `sign_in` without
`speaker_login: sign-in` in a company home; both `sign_in.client` and
`sign_in.client_ref` set together; `sign_in.client_ref` naming no declared
global `mcp_clients.<name>` key (in either a company home or the global layer);
`sign_in.mode` other than `authorization-code`; `sign_in.client` without `id`;
an `accept_return_without_issuer`, a client's `signed_return` or a
`mcp_clients.<name>.signed_return` that is not `true` or `false`; one of
the two `sign_in.identity` fields without the other; an identity `url` that is
not an absolute `https` address or carries credentials or a fragment; and a
missing `url` or `description`.

<!-- change:company-mcp-oauth -->

These are validation findings naming the server and the field: an unknown
field; a literal `login`, `mcp_clients` or client value; `allow_in_jail`,
`speaker_login`, `credential`, `sign_in.client`, `sign_in.identity` or
`sign_in.company_account` outside a company home; a non-boolean `allow_in_jail`; `allow_in_jail: true` combined
with `credential`, `speaker_login: sign-in` or `sign_in.company_account`
without a company `login`; `sign_in.company_account` together with `login`; a
`sign_in.company_account` that is not one email address;
global `sign_in` without `client_ref`;
`login` and `sign_in` set together in the global layer; `mcp_clients` outside
the global layer; `speaker_login: stored` without `credential`;
`speaker_login: sign-in` together with `credential`; `sign_in` with neither
`speaker_login: sign-in` nor `sign_in.company_account` in a company home; both `sign_in.client` and
`sign_in.client_ref` set together; `sign_in.client_ref` naming no declared
global `mcp_clients.<name>` key (in either a company home or the global layer);
`sign_in.mode` other than `authorization-code`; `sign_in.client` without `id`;
an `accept_return_without_issuer`, a client's `signed_return` or a
`mcp_clients.<name>.signed_return` that is not `true` or `false`; one of
the two `sign_in.identity` fields without the other; an identity `url` that is
not an absolute `https` address or carries credentials or a fragment; and a
missing `url` or `description`.

<!-- /planned-change:company-mcp-oauth -->

### Whose declarations a call sees

The command takes its caller from the selected runtime's caller identity
(`project/instrukt/spec/feature/runtime/adapter`), and reads the runner's
recorded assignment for that session.

| Caller | Declarations |
| --- | --- |
| A session whose recorded assignment names a company home | That company's, and the machine-wide open servers it does not replace. An authenticated machine-wide server (carrying either static `login` or interactive `sign_in`) is offered there only when the company home declares that server itself. `--company` naming another company is refused. |
| The local operator, outside any session, with `--company <name>` | The same as that company's sessions see. |
| Any other caller | Every machine-wide declaration. |

A session without a recorded company assignment is served as any other caller
regardless of its working directory; the working directory neither withholds
access nor gives a session a company, a role or a login
(`project/instrukt/policy/standing-agent-freedom`). An in-flight company
conversation whose runtime binding is already recorded before its conversation
record settles still fails closed through the company speaker lookup before
any secret is read or any server contacted (`project/instrukt/spec/domain/company`).

<!-- planned:company-mcp-oauth -->

Three commands also take `--company` from a session without a company
assignment: `list`, and the request and the removal of a company's own login
(see A company's own sign-in). They show or settle that company's connection
and carry no login to a server.

<!-- /planned:company-mcp-oauth -->

### The login a call carries

The speaker is obtained at point of use from the company context's published
fail-closed active-speaker lookup (`project/instrukt/spec/domain/company`,
`project/instrukt/spec/feature/company/conversations`):

- When the lookup returns a verified active member speaker, the call carries
  that speaker's login per the table below.
- When the lookup refuses or errors, the call is refused and never falls
  through to the company's service-account `login`.
- When the lookup confirms no addressed member speaker, or the calling session
  has no company conversation binding, the call has no speaker and is served
  per the table below without inheriting any prior member's identity or
  credentials.

The active speaker determines whose member login `list-tools` and `call`
use, including when a workspace administrator asks. Neither command accepts
a member selector. An invocation that supplies one fails before credential
lookup or server contact, so it cannot run under a different login. Tool
arguments are data for the service and never select the connection.

A speaker's stored logins are those of the one member entry of that company
(`project/instrukt/spec/feature/configuration/company-homes`) whose email
address equals the address recorded for the speaker with that message,
compared without regard to case. The match never compares names and never
consults another company. A speaker recorded without an address, or with an
address no member lists, has no member entry. A speaker's signed-in login is
kept for the company, the speaker's address and the server; no member entry is
needed for it.

<!-- planned-change:company-mcp-oauth -->

| Declaration | Speaker | Login |
| --- | --- | --- |
| Open, machine-wide or a company's | Any, or none | None. |
| A company's, `stored` with `credential` | A speaker whose member entry holds that credential | That member's credential. |
| A company's, `stored` with `credential` | A speaker with no member entry, or whose entry lacks it | The call is refused naming the speaker and the missing credential. |
| A company's, with `login` only (no `credential`, no `sign-in`) | Any speaker | The call is refused naming the server because it carries no speaker login. |
| A company's, `sign-in` | A speaker with a usable login for the server | That login, renewed first when it runs out. |
| A company's, `sign-in` | A speaker with no usable login for the server | A sign-in starts, and the call waits for it. |
| A company's, `sign-in` | A speaker recorded without an email address | The call is refused naming the speaker and the missing address. |
| A company's, with `login` | None | The company's `login`. |
| A company's, without `login` | None | The call is refused naming the server and the missing company login. |
| Machine-wide, with `login` | None: it is offered to no session that has a speaker | The machine's `login`. |
| Machine-wide, with `sign_in` | None: it is offered to no session that has a speaker | The machine operator's signed-in login, renewed first when it runs out; when none is usable, a sign-in starts and its link is presented directly on the command surface. |

<!-- change:company-mcp-oauth -->

| Declaration | Speaker | Login |
| --- | --- | --- |
| Open, machine-wide or a company's | Any, or none | None. |
| A company's, `stored` with `credential` | A speaker whose member entry holds that credential | That member's credential. |
| A company's, `stored` with `credential` | A speaker with no member entry, or whose entry lacks it | The call is refused naming the speaker and the missing credential. |
| A company's, with only a login of the company's own (no `credential`, no `speaker_login: sign-in`) | Any speaker | The call is refused naming the server because it carries no speaker login. |
| A company's, `sign-in` | A speaker with a usable login for the server | That login, renewed first when it runs out. |
| A company's, `sign-in` | A speaker with no usable login for the server | A sign-in starts, and the call waits for it. |
| A company's, `sign-in` | A speaker recorded without an email address | The call is refused naming the speaker and the missing address. |
| A company's, with `login` | None | The company's `login`. |
| A company's, with `sign_in.company_account` and a usable company login | None | That login, renewed first when it runs out. |
| A company's, with `sign_in.company_account` and no usable company login | None | The call is refused naming the company, the server and the command that requests a sign-in. No sign-in starts. |
| A company's, with neither `login` nor `sign_in.company_account` | None | The call is refused naming the server and the missing company login. |
| Machine-wide, with `login` | None: it is offered to no session that has a speaker | The machine's `login`. |
| Machine-wide, with `sign_in` | None: it is offered to no session that has a speaker | The machine operator's signed-in login, renewed first when it runs out; when none is usable, a sign-in starts and its link is presented directly on the command surface. |

<!-- /planned-change:company-mcp-oauth -->

A call that has a speaker never carries a company's or the machine's login. A
stored value is sent as the request's `Authorization` header; a signed-in login
is sent as `Authorization: Bearer <access token>`.

A call under a speaker's signed-in login may do whatever that server permits
that person. instrukt adds no restriction of its own, by tool, by kind of call
or by where the message came from: what the person may do is decided by the
server's own permissions for the login they signed in with. The server's
answer, a refusal included, reaches the caller as it does for any call.

### Sign-in

A sign-in follows the MCP authorization specification: the authorization code
flow with a code challenge (PKCE, `S256`), resource indicators, and discovery
through the server's protected resource metadata and its authorization
server's metadata. Logins, registrations and pending sign-ins are kept in the
state database of the computer whose call started the sign-in; they are never
shared with another computer.

#### Destinations

instrukt sends a code, a token or a client secret only to an `https` address:
the declared `sign_in.identity.url`, and the authorization, token,
registration, revocation, UserInfo and key-set endpoints named in the metadata
of the authorization server it selected for the server. It follows no
redirect of a request that carries one of them; such a redirect fails the
request. It derives no other destination from what a server returns. A
declared or discovered address may be a private one.

#### Registrations

A registration is the client instrukt signs in with for a company home, a
server and an authorization server, together with its own return path:
`/hooks/inbound/sign-in/<return id>`, where `<return id>` is 32 lowercase
hexadecimal characters from 128 random bits. instrukt makes the return id when
it registers a client dynamically, and when it first reads a declared client
for that company home and server. The return address is `ingress.url`
followed by that path. Each registration is kept in the state database with its
issuer, client identifier, return id and return address, and for a declared
client the SHA-256 digest of its secret.

A machine-wide sign-in always uses the host client named by `sign_in.client_ref`.
A company can reference a host client, declare its own `sign_in.client` or use
dynamic registration where offered. A
global `mcp_clients.<name>` registration is host-scoped: instrukt creates one
stable `<return id>` and return address for that host client and reuses it
across the machine home and every company home referencing it, so the host
operator registers the redirect URI with the vendor (such as Google Cloud or
Microsoft Entra) once rather than per server or per company. State binding and
`iss` verification keep machine-wide and per-company, per-speaker sign-ins
isolated. The client authenticates at the token and revocation endpoints with
its secret by HTTP Basic authentication, or in the request body when the
authorization server lists only `client_secret_post`; a client declared without
a secret sends only its identifier. The operator registers a declared client's
return address with the authorization server. `instrukt mcp clients` initializes
registrations. For declared and referenced clients, `instrukt mcp list` reports
an uninitialized registration until one exists. Once initialized it shows the
non-secret client identifier and, when ingress is configured, the return
address. When `ingress.url` changes, the operator updates the registered
address. When a declared client's
identifier or secret no longer matches its registration, that registration is
retired and a new one, with a new return id, is made for the declared client as
it now is. The logins and open sign-ins of the retired registration become
unusable: they are removed and cancelled without a revocation request, and the
next call starts a sign-in. A code or refresh token issued to one client is
never sent with another client's credentials.

Without a declared client instrukt registers one where the authorization
server offers registration: a public client (`token_endpoint_auth_method:
none`) whose one redirect address is the return address, for the authorization
code and refresh token grants, named `instrukt <company>`, including `"scope"`
set to the space-joined configured `sign_in.scopes` whenever `sign_in.scopes`
is non-empty (and omitting `"scope"` when `sign_in.scopes` is empty); for a
server that may take a signed return (see The signed return), it also asks for
the `code id_token` response type and the `implicit` grant that OpenID Connect
Dynamic Client Registration pairs with it, and the registration permits the
signed return only when its answer grants both. The registration is
refused when the authorization server's answer states something that
contradicts what was asked: another redirect address, grant types without the
authorization code grant, or a client authentication method that needs a
secret while none was issued. What the answer leaves out is no refusal. A
refused registration refuses the call naming the server and the declared
client it needs; a server that offers no registration and has no declared
client refuses the call the same way. A server that issues no refresh token
gives logins that cannot be renewed (see Keeping and renewing a login). A
dynamic registration is retired and made again when the return address changes,
when `sign_in.scopes` changes, when the authorization server no longer knows
the client, or when a registration made without asking for the signed return is
needed for a sign-in that takes one; a new registration has a new return id,
and retiring the previous registration removes its logins and cancels its open
sign-ins. A login and a pending sign-in keep the registration they began with.

#### Discovery

Before its first sign-in to a server, instrukt finds the server's
authorization server: from the `resource_metadata` the server names when it
refuses a call without a login, otherwise from the server's protected resource
metadata at its well-known addresses. Resource metadata whose `resource`
differs from the server's `url` is not used. When it lists several
authorization servers, the first is selected and recorded with the
registration. The authorization server's metadata is read at its well-known
addresses, OAuth's first and OpenID Connect's next; metadata whose `issuer`
differs from the issuer identifier its address was built from is not used, a
trailing slash on an issuer without a path being no difference. An
authorization server whose metadata does not list `S256` among its code
challenge methods is not used; a call that needs it is refused naming the
server and the missing `S256`.

In a company home, who signed in is learned in one of two ways (see Exchange
and who signed in). Without `sign_in.identity`, the authorization server must
be an OpenID Provider: its OpenID Connect discovery document names a UserInfo
endpoint and a key set. When it is not, the call is refused naming the server
and the missing `sign_in.identity`. A machine-wide sign-in serves the single
machine operator with no speaker address to match against, so it does not
require an OpenID Provider UserInfo endpoint or `sign_in.identity` (while still
enforcing PKCE `S256`, `resource`, host-client issuer pinning, and issuer proof
as below).

#### Live OAuth discovery and ingress reachability check

- **`instrukt mcp discover <url> [--json]`** probes a remote MCP server's HTTPS
  endpoint, follows RFC 9728 protected resource metadata and RFC 8414 / OpenID
  Connect authorization server metadata, and reports: `resource`,
  `authorization_servers`, `issuer` (the issuer the authorization server's
  metadata names, which a declared client's pin is held to; it can differ from
  the `authorization_servers` entry in that trailing slash),
  `scopes_supported`, `registration_supported` (whether
  dynamic client registration is offered — Bucket A vs. pre-registered client
  Bucket B), `pkce_s256_supported`, `iss_parameter_supported` (RFC 9207),
  `openid_provider` (whether UserInfo and JWKS are published),
  `signed_return_offered` (whether the provider offers the signed return: see
  The signed return), and `ema_jwt_bearer_supported` (whether
  `urn:ietf:params:oauth:grant-type:jwt-bearer` is advertised). It writes no
  configuration or state.
- **`instrukt mcp check-ingress [--json]`** verifies local-boundary callback
  reachability without inspecting any other computer's configuration: it checks
  that `ingress.url` is configured locally and the cluster NATS endpoint is
  reachable locally, sends one external HTTPS `GET` to
  `<ingress.url>/hooks/inbound/sign-in/<probe_return_id>?state=<probe_state>&code=probe`
  using a fresh random 256-bit `probe_state`, confirms that the matching
  `SHA-256(probe_state)` entry arrives on the cluster endpoint through the real edge
  and ingress receiver, and claims and deletes the entry immediately.

#### When a sign-in starts

A `call` or `list-tools` with a speaker to a server declared with
`speaker_login: sign-in`, for which the speaker has no usable login, starts a
sign-in. `list-tools` waits and ends as a call does: what this section says of
a call holds for both. The call finds the authorization server and the
registration (see Discovery and Registrations), makes the link, and in one
transaction records a pending sign-in in the state database (keeping only the
state digest, encrypted PKCE verifier, nonce, and issuer-proof metadata — never
the authorization link itself) and itself as waiting on it. A company, person
and server have at most one pending sign-in, open or being exchanged. A call
that finds one waits on it, and no second link is made. Only an open sign-in
older than ten minutes is replaced, because the person may have lost its link:
unless its return has already arrived, the call closes it as `expired` and
starts a new one.

The call delivers the link directly to the speaker as a private direct message
through the connector the turn came from
(`Connector::direct_message`, outside any database lock or local outbox table;
`project/instrukt/spec/feature/company/conversations`,
`sdlc/policy/state-storage`); the link is never posted in a channel, never
persisted in SQLite, and never passes through the agent. If direct delivery
fails (including when a push connector such as Teams has no verified personal
conversation under the current registration), the call immediately closes the
sign-in as `undelivered` (clearing verifier and nonce) and fails naming the
cause.

`instrukt mcp sign-in <server>` sends a link before any call needs it: to the
speaker, or with `--to <email>` to the member with that address, found through
the conversation's own connector. The link goes to that member's direct
messages and signs in only the account with their address (Exchange and who
signed in), whoever asked for it to be sent. The command says that the link was
sent, never what it is, and does not wait for the sign-in. Each request sends a
fresh link in place of one still open. No link is sent to a member who is
signed in already, or whose return has arrived and is being completed.

Every waiting call waits until the sign-in closes or its own 90 seconds have
passed, whichever comes first:

| The sign-in, when the call stops waiting | The call |
| --- | --- |
| `completed` | Proceeds with the new login; the same turn answers. |
| Still open | Fails saying that a sign-in to the server is pending and that a link was sent to the speaker by direct message. |
| Being exchanged | Fails saying that the sign-in to the server is being completed and that the person can ask again shortly; how it ends is decided as for a sign-in that completes while no call waits. |
| `undelivered` | Fails saying that the sign-in link could not be delivered, with the provider's cause. |
| `declined` | Fails saying that the authorization server did not complete the sign-in, with its error code. |
| `refused` | Fails saying that the sign-in was not for the speaker's address and was not kept. |
| `failed` | Fails saying that the sign-in failed, with its cause. |
| `expired` | Fails saying that the sign-in expired. |
| `cancelled` | Fails saying that the sign-in was cancelled by a sign-out. |

No result carries a link, code, state, verifier or token.

A sign-in is completed in one transaction that stores the login and decides
who learns of it: every call still waiting on it proceeds, and when no call is
waiting at that moment (including when a late browser return is completed by
the runner's periodic maintenance pass after the calling turn stopped waiting)
instrukt sends a best-effort direct message through `Connector::direct_message`
telling the person that they are signed in and can go on (or why a refused
or failed sign-in was not kept). No turn is started for it and no persistent
delivery-outbox queue is kept. A company sign-in that is not used within a day
of its making expires, and the next call starts a new one. A machine-wide
sign-in expires after ten minutes. A return being exchanged has ten minutes to
finish.

#### Machine-wide sign-in

A `call` or `list-tools` to a machine-wide server declared with `sign_in`
follows the same MCP authorization discovery, PKCE (`S256`), `resource`
indicator, host-client issuer pinning, issuer-proof checks (`iss`, signed
return, or operator acceptance), cluster return claim, and encrypted storage
under `INSTRUKT_STATE_KEY`, scoped strictly to the single-operator machine home
and isolated from every company home (never colliding with any company name and
never read or messaged by any company connector worker):

- **Direct link surface** — When a sign-in needs browser approval, instrukt
  promptly presents its single-use link on the invoking terminal or thread
  without a company connector. The caller gets a bounded outcome and can
  continue under the operator's login once the operator completes sign-in
  within the pending lifetime. No code, verifier, client secret or token is
  printed or logged.
- **Single-operator exchange and renewal:** Because the machine home has one
  operator and no speaker email address to match against, exchange and renewal
  perform no speaker-email matching (when a signed return is taken, full
  signed-return ID token validation still runs before and after code exchange).
  The local operator and platform sessions authorized to use that server
  share the stored login. Instrukt renews it proactively before expiry and
  once on HTTP `401`, with one renewal at a time across concurrent callers.
  When renewal is needed but no refresh token was issued or the provider
  returns `invalid_grant`, instrukt removes the login and starts a fresh sign-in.
  If the state key is unavailable or cannot decrypt the login, access
  fails closed. The operator can clear the affected server's login even when
  unreadable and sign in again with a working key.

<!-- planned:company-mcp-oauth -->

#### A company's own sign-in

A server that declares `sign_in.company_account` has a login that belongs to
the company itself. It is kept for the company and the server, apart from the
machine operator's login and from every member's, that of a member with the
same address included. Only a call with no speaker carries it. What this
document says of a company's sign-ins and logins holds for it, with the
company in the place of the person, except as follows. Installation counts the
server as one declared with sign-in
(`project/instrukt/spec/feature/runner/module-installation`).

**Requesting.** `instrukt mcp sign-in <name> --company <company>
--company-login` presents a single-use link where the command was given and
returns. With `--connector <connector> --to <email>` the link goes to that
member's direct messages instead, and the command says only that it was sent.
Whoever requests the link, receives it or opens it, the account that signs in
decides whether the login is kept. The link works for one day, and a new
request replaces one still open. When the company is signed in, or a return is
being completed, the command says so and makes no link.

**Who requests, ends and inspects it.** The administrator of the environment
that holds the company home: outside any session, in a session without a
company assignment, or in a session of that company while it serves no speaker.
While a member is being served, the request and the removal are refused,
workspace administrators included, naming this door; a failed speaker lookup
refuses them too. `list` then shows the member's servers without the state of
the company's own login. A session of another company is refused.

**The account.** At an OpenID Provider the link names the declared account
(`login_hint`) and asks for consent (`prompt=consent`), so that the right
account is offered and signing in again yields a renewable login. The login is
kept only when the address established under Exchange and who signed in equals
the declared account, without regard to case. Another account closes the
sign-in as `refused` and nothing of it is kept. An answer that limits the
access token's life and carries no refresh token closes it as `failed`, naming
the missing offline access: such a login could not serve unattended work. A
link answers to the account it was made for. When another account is declared
before its return is exchanged, the sign-in closes as `cancelled` and its code
is never exchanged.

**Completion.** No call waits for this sign-in. The computer's runner
completes it after the command has returned; a later command that needs the
login completes a return it finds waiting.

**Use and renewal.** Where a member's call starts a sign-in because a login is
missing, was removed or can no longer be renewed, a call for the company is
refused. It uses no other credential and makes no link. A login accepted for
another account than the one now declared is unusable, as one issued for
another `url` is.

**Asking for consent.** When a session's call is refused because the company
has no usable login, the runner asks for operator attention once
(`project/instrukt/spec/feature/runner/anomaly-notification`), naming the
company, the server and the command. One need lasts from the last completed
sign-in until the next one: further refused calls, new links and links that
were given up ask nothing more. A renewal that fails while the login is kept
asks for nothing.

**Status.** For such a server `instrukt mcp list` shows one of: signed in, with
the account, when it signed in and when it was last renewed; a sign-in
pending, with when its link expires; or a sign-in needed, with the command. It
also shows how the latest sign-in ended when that one did not complete.

**Ending.** `instrukt mcp sign-out --company <company> --company-login
[<name>]` removes the company's own login and open sign-in for one server, or
for all, whether or not the server is still declared. Members' logins stay.

A sign-in sent with `--to` is told to its recipient, `<account>` being the
declared account:

| When | Text |
| --- | --- |
| The sign-in starts | `Connect <company> to <name> here. Sign in with <account>. The link works for one day: <link>` |
| It completes | `<company> is now connected to <name>.` |
| Another account signed in | `That sign-in to <name> was not with <account> and was not kept.` |
| It closed as `declined` or `failed` | `Connecting <company> to <name> did not complete: <error code>.` |

Jailed turns, `email_responders` and `helpdesk.customer_lookup` take a stored
company `login` or, where their own contract admits one, an open server. They
never use this login.

<!-- /planned:company-mcp-oauth -->

#### The link

The link is the authorization server's authorization endpoint with:
`response_type=code`, or `code id_token` for a sign-in that takes a signed
return (see The signed return), the client, the registration's return
address, the scopes, with `openid` among them whenever the sign-in takes a
signed return, a state, a code challenge with
`code_challenge_method=S256`, `resource` (the server's `url`), and a nonce
whenever the sign-in takes a signed return or has no `sign_in.identity`. The
state, the nonce and the code verifier are each the base64url form of 256
random bits, made for this one sign-in; the code challenge is the base64url
form of the SHA-256 digest of the verifier. The state is bound to the company,
the address of the person signing in, the server, the registration and, unless
the sign-in was sent with `--to`, the message whose call started it. The database keeps the SHA-256 digest of the state,
never the state or authorization link itself. A state is
usable once, before the sign-in expires.

#### The return

The authorization server sends the person's browser to the registration's
return address, with the return in the address's query, or, for a sign-in
that takes a signed return, in the address's fragment, which the browser does
not send. The ingress computer's receiver
(`project/instrukt/spec/feature/runner/single-ingress-webhook-termination`)
takes it without a signature and knows no company or pending sign-in. It
checks only the request:

- The method is `GET` or `POST`; another method is answered `405`.
- The path is the sign-in path followed by one return id in its form;
  another path is not found.
- A `POST` is taken only from the return page itself: its origin is the
  return address's own origin and its body is a form. Another `POST` is
  answered `403`.
- A return without a `state` belongs to no pending sign-in: it is received
  and discarded, nothing is written, and the browser is shown the return page.
  The pending sign-in it may have come from ends by its own lifetime, and the
  person is told nothing that the return did not establish.
- Otherwise the query of a `GET`, or the form of a `POST`, is decoded once
  and carries one nonempty `state`, and exactly one of `code` and `error`,
  each once; `iss` at most once, and `id_token` at most once and only with
  `code`. Other parameters are ignored. A repeated, missing or undecodable
  parameter, or a request larger than the receiver takes, is answered `400`.

It then writes one entry to the cluster NATS endpoint, keyed by the SHA-256
digest of the state and carrying the return id, whether the return came in
the query or in the fragment, the code or the error code, `iss` when present,
and the ID token when present. The entry is written only when no entry holds
that key, and expires after ten minutes unclaimed. At most 1,000 sign-in
entries exist at once; beyond that a return is answered `503` and nothing is
written. The entry is no event: nothing is published to the event stream and
nothing can subscribe to it.

The browser is shown the return page: a plain page saying that the return was
received and that the person can go back to the conversation. When the
browser's address carries a fragment, the page sends the fragment's fields
once to the same address as a form `POST`, removes the fragment from the
address, and says instead whether the receiver took the return. It does not
say that a login was accepted, loads nothing from elsewhere, runs no script
but the receiver's own, and is sent with `Cache-Control: no-store` and
`Referrer-Policy: no-referrer`. The receiver, the runner and their logs,
status and recorded causes never hold a return's query, fragment, form, code,
state, ID token, verifier or token. The operator's edge filters abuse of the
sign-in path as it does for sources.

#### Claiming a return

The runner of the computer that issued a state reads only the entries of its
own open sign-ins. It claims an entry by reading and removing it in one
operation, and then, in one transaction, moves the sign-in from `open` to
`exchanging`, only when it is still open and unexpired; a sign-in that is no
longer open is never exchanged, and an entry made again for it expires
unread. A return whose return id is not the sign-in's registration's, or that
came otherwise than its sign-in's response mode allows, is not accepted: the
sign-in closes as `failed`. A sign-in that takes a signed return allows a
return only in the fragment, and any other sign-in only in the query. A return
that passes these checks and carries an error closes the sign-in as
`declined`; it carries no code, and nothing is exchanged. Otherwise a return
whose `iss` differs from the issuer is not accepted: the sign-in closes as
`failed`. Where the authorization server's metadata says it sends `iss`, a
return without it is not accepted either. A return of a sign-in that takes a
signed return is accepted only as The signed return says.

#### The return path and the issuer

A return path of its own shows only which registration a return claims to
belong to. It does not show which authorization server sent the return: an
authorization server that knows its own return path can register that path
for a client of its own at another authorization server. Only `iss` on the
return, or the issuer of an ID token signed for the returned code (see The
signed return), names the authorization server that issued the code.

Whether a return must name its issuer, and how, is decided when the sign-in
starts, in this order:

1. A server whose authorization server announces in its metadata that it
   names itself on the return
   (`authorization_response_iss_parameter_supported: true`) is always checked
   by that: a return without `iss`, or with another one, is not accepted.
2. Otherwise, a server whose declaration has
   `sign_in.accept_return_without_issuer: true` is signed in to with a return
   that does not name its issuer, as the operator accepted.
3. Otherwise, where the authorization server and the client's registration
   offer it, the sign-in takes a signed return (see The signed return).
4. Otherwise a call that needs a sign-in is refused naming the server, the
   missing acceptance and the missing signed return, and once the server's
   metadata is known to the computer, `instrukt config validate --company
   <company>` reports the same.

Declaring `sign_in.accept_return_without_issuer: true` means that the operator
trusts that authorization server not to misuse the return path and state it
learns. A compromised one can register that return path for a client of its
own at any other authorization server that accepts such a registration and
names no issuer on its return, whether or not that server belongs to the
company home or is declared in instrukt at all; it can then send a person
there to sign in, receive the code and the verifier at its own token
endpoint, and use the person's login at that server.

#### The signed return

A server's authorization server and the client's registration offer the
signed return when, at the sign-in's start, both hold:

- The authorization server is an OpenID Provider whose discovery document
  lists `code id_token` among its response types, names a key set, and lists
  the algorithms it signs ID tokens with, at least one of them a supported
  one: `RS256`, `RS384`, `RS512`, `PS256`, `PS384`, `PS512`, `ES256` or
  `ES384`. No other algorithm is used for a signed return: not a symmetric
  `HS*` one, nor `EdDSA` or `ES512`.
- The client's registration permits `code id_token`: the answer to a dynamic
  registration states it, or, for a declared client, the operator's
  declaration of that client states it (see Registrations).

A sign-in that takes a signed return records with its pending sign-in that
it does, together with the issuer, the client, that its return comes in the
fragment, the address of the key set the issuer's metadata names, and the
supported algorithms the provider lists for ID tokens.
Nothing a return carries changes these, and such a sign-in never accepts a
return checked less strictly.

Its return is accepted only when, before its code is exchanged, all of these
hold:

- It came in the fragment, and carries a code and an ID token.
- An `iss` on the return, when it carries one, equals the issuer.
- The ID token is signed, with one of the recorded algorithms, by a key in
  the key set at the recorded address, as that key set stands when the return
  is claimed.
- Its `iss` is the issuer and its `aud` contains the client; when `aud`
  names others besides the client it carries `azp`, and an `azp` it carries
  is the client.
- It has not expired and was issued no earlier than the sign-in's start, each
  within the small clock-skew allowance OpenID Connect Core §3.1.3.7 permits,
  and its `nonce` is the sign-in's.
- Its `c_hash` is the hash of the returned code that OpenID Connect requires
  for this response type, and it names a subject.

Any other return of such a sign-in closes it as `failed`, naming the check it
failed: its code is never exchanged, and no weaker check is tried. A return
carrying an error is decided as Claiming a return says.

After the exchange, who signed in is asked as Exchange and who signed in
says; an ID token in the token answer names the same issuer and subject as
the returned one, or the login is discarded and revoked where the authorization
server offers revocation and the sign-in closes as `failed`. The returned ID
token is used for these checks only: it is kept in no state, log, status or
recorded cause.

#### Exchange and who signed in

The runner exchanges the code at the token endpoint with the code verifier,
the return address, the client and `resource`. The answer is used only when it
carries an access token of type `Bearer`; an `expires_in` gives its lifetime,
and without one the lifetime is unknown. A refused exchange or an unusable
answer closes the sign-in as `failed`.

It then asks who signed in:

| Declaration | Asked | The address |
| --- | --- | --- |
| With `sign_in.identity` | A `GET` to the declared `url` with the new access token. | The string at `email_field` in the JSON answer. |
| Without it | The OpenID Connect ID token from the token answer, validated as OpenID Connect Core §3.1.3.7 requires (its signature by the provider's key set, `iss`, `aud`, expiry and the nonce), then the provider's UserInfo endpoint. | UserInfo's `email`, accepted only when its `sub` equals the ID token's and `email_verified` is `true`. A sign-in for such a server asks for the scopes `openid` and `email` as well. |

Declaring `sign_in.identity` is the operator's statement that the named field
holds the account's login identifier at that server, unique there at any
moment, as the server reports it for the token presented, and that it is an
email address. A person who changes their login identifier is recognised at
the login's next renewal; until then the stored login acts under the address
it was accepted for. Nothing stronger than what the server reports is
proven.

The login is kept only when that address equals the address stored with the
speaker's message, exactly and without regard to case. The comparison proves
only that the server reports that address for the account that signed in: two
accounts with the same address at the server, or an address reassigned there
to another account, are each accepted as the speaker. A login for another
address, for no address, or without the required identity evidence is
discarded and revoked at the authorization server where it offers revocation;
the sign-in closes as `refused`, and the speaker is told. A failed identity
request closes it as `failed`.

#### Keeping and renewing a login

A login is kept in the state database for the company, the person's address
and the server, with the resource it was issued for (the server's `url` at
sign-in), its registration, the access token and when it runs out, the refresh
token and the scopes. Access tokens, refresh tokens, confidential dynamic
client secrets, and active sign-in PKCE verifiers are encrypted at rest under
the machine-local `INSTRUKT_STATE_KEY`
(`project/instrukt/spec/feature/work/state-database`,
`project/instrukt/spec/feature/configuration/owned-files`); neither the tokens
nor their encryption key are ever written to the company home. A call whose
stored login cannot be decrypted fails closed naming `INSTRUKT_STATE_KEY` and
recovery (`instrukt mcp sign-out`) without disclosing ciphertext or key bytes;
`instrukt mcp sign-out` still deletes an undecryptable login and skips
best-effort revocation so the person or operator can recover and sign in again.
No value of it is shown to the agent: the output rule below removes it from
everything a server returns.

A login is used only for the resource it was issued for, and renewed only at
its own authorization server with its own client.
When the server's declared `url` differs from that resource, the login is
unusable: it is removed, revoked at its own authorization server where it
offers revocation, and the call starts a sign-in.

Before a call, instrukt renews a login whose access token runs out within a
minute; it also renews once when the server answers a call's access token with
`401`. A `403` is the server's refusal and is not renewed. A call renews a
login at most once. The renewal is a refresh token request with the refresh
token, `resource` and the client. One renewal of a login runs at a time; a
call that finds one under way waits for its result, within its own wait.

| Renewal | Outcome |
| --- | --- |
| Succeeds | The new access token and lifetime are stored in one transaction, the access token marked unchecked. A new refresh token replaces the previous one, which is discarded and not revoked; an answer without one keeps the current refresh token. Who the login identifies as is then asked again. |
| Refused with `invalid_grant` | The login is removed and the call starts a sign-in. |
| Fails otherwise | The call fails naming the server; the login is kept. |
| Not possible: the login has no refresh token | The login is unusable: it is removed and the call starts a sign-in. |

A lifetime the server did not give is unknown, not unlimited: such a login is
used until the server answers `401`.

Each time a login is renewed, who it identifies as is asked again with the new
access token, by the same identity source as at sign-in: the declared identity
request, or the UserInfo endpoint, whose `sub` must equal the one recorded at
sign-in and whose `email` must be verified. Until that check succeeds the new
access token is unchecked: no call uses it, after a restart as well, and every
call waiting on the renewal shares its outcome. At some servers a person can
change their own login address, so a login is kept only while that answer
equals the address it is stored under. When it no longer does, the login is
removed and revoked where the authorization server offers revocation, and the
call starts a sign-in. When the identity request fails, the call fails naming
the server; the login and its newest refresh token are kept, the access token
stays unchecked, and a later call repeats the check, within its own wait,
before it uses the login.

#### Revocation

A revocation request names the kind of token it carries (`token_type_hint`:
`refresh_token` or `access_token`). A revocation request is best effort: a
successful answer is not taken as proof that the token no longer works, and a
failed one does not keep a removed login.

<!-- planned:company-mcp-oauth -->

An authorization server can answer one revocation by ending everything the
same account granted, for other clients of the same provider project too. No
client identifier shows which clients share a project. So two logins on this
computer count as sharing a grant when they have the same authorization server
and the same account, whatever their clients are. An unknown account counts as
the same, as the machine operator's is. A sign-in whose return is being
exchanged counts as a login. What was obtained for a company's own login, kept
or rejected, is discarded without a revocation request while it shares a grant
with any other login kept here, and so is any other login while it shares one
with a company's own. A rejected token is judged by the account it was found to
belong to, not by the account expected. When the other logins cannot be read,
no request is sent. A command that ends a login this way says that the
authorization server was not asked and that the account's holder can end the
access there.

<!-- /planned:company-mcp-oauth -->

#### Ending a login

| Who | Does |
| --- | --- |
| A company speaker | Asks the company agent to be signed out of a server, or of all; the agent runs `instrukt mcp sign-out [<name>]`, which acts for the speaker of its turn: their company, their address and the named server or every server. |
| The local operator (machine-wide) | Directly or through a session acting for the operator in machine scope, clears the named machine server's login even if unreadable and cancels its pending sign-in. Other servers and company logins are unaffected. Remote revocation is best effort when the token is readable. |
| The local operator (for a company) | Removes a person's logins for a company with `instrukt mcp sign-out --company <company> --email <address> [<name>]`, outside any session; inside a session this form is refused, and no caller selects another person that way. |
| The authorization server | Refuses a renewal with `invalid_grant`. |

A removal covers the login and every sign-in of that company, person and
server, or of every server, that is open or being exchanged: they close as
`cancelled`, and their waiting calls learn so. It applies also when there is no
login, only a sign-in. Each company, person and server has a generation number
that a removal raises, and every operation captures it when it begins: the
start of a sign-in before its discovery, a claim, an exchange, a renewal and
its identity check, and a call before it sends a login to the server. An
operation whose generation is no longer current when it would act stores
nothing and touches no later login: a sign-in start records no pending
sign-in and its call learns that it was cancelled, an exchange or renewal
revokes the tokens it received where the authorization server offers
revocation, an identity check's outcome changes nothing, and a call does not
send the login and fails saying that it was removed. Network requests run
outside the database's writer section; the generation is compared in the
transaction that records each outcome. Removing a login revokes its refresh
token, or its access token when it has none, at its own authorization server
where it offers revocation, and removes it from the state
database whether or not revocation succeeds. A call already carried out at the
server is not undone. The next call of that person to that server starts a new
sign-in.

#### Direct messages

These go to the person whose sign-in it is, `<name>` being the server's name. Each
is posted for that person alone and accompanies no later message
(`project/instrukt/spec/feature/company/slack-connector`).

| When | Text |
| --- | --- |
| A sign-in starts | `Sign in to <name> here. The link works for one day: <link>` |
| A sign-in completes while no call waits | `You're signed in to <name>. Say "done" and I'll carry on.` |
| The login was not for the speaker's address | `That sign-in to <name> was not for your address and was not kept.` |
| The sign-in closed as `declined` or `failed` | `The sign-in to <name> did not complete: <error code>.` |

`<error code>` is the error code the authorization server returned when it
consists of up to 64 of the characters OAuth allows in one, and `unknown`
otherwise; it is sent as plain text.

### What the caller identity establishes

<!-- planned-change:company-mcp-oauth -->

The caller identity is the runtime's statement of which session a process
belongs to, and instrukt does not authenticate a caller beyond it. Every
process of the same operating-system user is trusted: a caller presenting
another session's identity is served as that session, and that user can read a
company home's files, its secrets file among them. On a shared host, companies
share one OS user with folder separation only; hard OS and filesystem
confinement between companies is provided by hosting each company in its own
isolated Linux guest holding no other company's home, logins, or sessions
(`project/instrukt/design/architecture/company-hosting`). Inside one
company's environment, every process is trusted alike. The `--company` path is
the local operator's.

<!-- change:company-mcp-oauth -->

The caller identity is the runtime's statement of which session a process
belongs to, and instrukt does not authenticate a caller beyond it. Every
process of the same operating-system user is trusted: a caller presenting
another session's identity is served as that session, and that user can read a
company home's files, its secrets file among them. On a shared host, companies
share one OS user with folder separation only; hard OS and filesystem
confinement between companies is provided by hosting each company in its own
isolated Linux guest holding no other company's home, logins, or sessions
(`project/instrukt/design/architecture/company-hosting`). Inside one
company's environment, every process is trusted alike. The `--company` path is
the local operator's, and for a company's own login that of the environment's
administrative sessions too (see A company's own sign-in).

<!-- /planned-change:company-mcp-oauth -->

### Commands

| Command | Does |
| --- | --- |
| `instrukt mcp list` | Names each visible server with its description and origin. Shows available registration details for declared and host-referenced clients as described in Registrations. Contacts no server, initializes no registration and reads no secret. |
| `instrukt mcp clients [--company <name>] [--json]` | Without `--company`, lists global `mcp_clients.<name>` entries declared on this host with their pinned issuers, non-secret client identifiers, descriptions and stable shared return addresses; with `--company <name>`, lists company-declared `mcp.<server>.sign_in.client` entries with their client identifiers and return addresses. Materializes or refreshes those registrations so the return address can be registered at the vendor before first sign-in, never disclosing secrets, with no standing-session or admin-DM refusal (`project/instrukt/policy/standing-agent-freedom`). |
| `instrukt mcp discover <url> [--json]` | Probes a remote MCP server's OAuth/OIDC/EMA metadata live (Bucket A DCR vs. Bucket B pre-registered client vs. EMA `jwt-bearer`, PKCE `S256`, RFC 9207 `iss`, OpenID Provider, signed return). Writes nothing, with no standing-session or admin-DM refusal (`project/instrukt/policy/standing-agent-freedom`). |
| `instrukt mcp check-ingress [--json]` | Verifies local `ingress.url` and cluster NATS endpoint reachability via an end-to-end probe through the real sign-in return path without inspecting any other computer's configuration, with no standing-session or admin-DM refusal (`project/instrukt/policy/standing-agent-freedom`). |
| `instrukt mcp list-tools <name>` | Returns that server's tool catalog with each tool's name, description and input shape. |
| `instrukt mcp call <name> <tool> --json '<arguments>'` | Calls the tool with the given JSON object and prints the tool's result as JSON. |
| `instrukt mcp sign-in <name> [--to <email>]` in a company session | Sends the speaker, or the member with that address, a direct message with their own link to sign in to that server, and does not wait (see When a sign-in starts). The local operator, outside any session, names whom to reach and how with `--company <company> --connector <connector> --to <email>`. |
| `instrukt mcp sign-out [<name>]` in a company session | Removes the speaker's signed-in login for that server, or for every server of the company. Refused when the company session has no speaker. |
| `instrukt mcp sign-out <name>` in machine scope, without company or email selectors | Clears the operator's login and pending sign-in for that machine-wide server, whether invoked directly or through a session. A server name is required. |
| `instrukt mcp sign-out --company <company> --email <address> [<name>]` | The local operator's, outside any session: removes that person's signed-in logins and open sign-ins for the company, for one server or all. |

<!-- planned:company-mcp-oauth -->

For a company's own login (see A company's own sign-in):

| Command | Does |
| --- | --- |
| `instrukt mcp list --company <company>` | Also shows the state of each signed-in company login and the command that settles it. |
| `instrukt mcp sign-in <name> --company <company> --company-login [--connector <connector> --to <email>]` | Requests a link for the company's designated account and presents it, or sends it to that member. |
| `instrukt mcp sign-out --company <company> --company-login [<name>]` | Removes the company's own signed-in login and open sign-in, for one server or all. |

<!-- /planned:company-mcp-oauth -->

- `list` and `list-tools` accept `--json`.
- `list-tools` carries the login a call to that server would carry and is
  refused as that call would be; it has no identity of its own.
- `list-tools` and `call` each open their own connection, perform the request
  and close it. instrukt speaks the Streamable HTTP transport of the MCP
  versions its client lists (`crates/instrukt-runner/src/mcp/_client.rs`): it
  offers the newest, continues with any listed version the server answers and
  sends that version on every later request of the connection; a version it does
  not speak ends the call naming both. A reply that is not a well-formed answer to the request it was
  sent, or that lacks what the method requires, is a failure, never an empty
  result. An answer that arrives as an event completes the request without
  waiting for the stream to end.
- Opening a connection, each request, the size of a reply and the number of
  pages of a catalog each have a limit; the limits are the client's own, in
  `crates/instrukt-runner/src/mcp/_client.rs`. A request that outlasts its
  limit, a reply that exceeds its size and a catalog that repeats a cursor or
  exceeds its pages each end as a failure.
- No connection outlives the command. When the server opened a session,
  instrukt asks it once to end that session on every path, a failed one
  included; a server that does not end it, or answers that it cannot, is logged
  and changes no outcome.
- An unknown server name is refused naming the servers the caller sees. An
  unreachable server fails naming the server and its address. A failure the
  server reports reaches the caller with the server's cause and a non-zero
  exit.
- Before anything a server returned is printed or logged, a result, a catalog,
  a failure or a part of the server's reply that the transport reports, every
  occurrence of a resolved credential value and of a value of a signed-in
  login is removed from it, in text and in JSON strings and keys, also where
  JSON escaped it. The command's own output, logs and diagnostics name
  references and servers, never values.
- The command writes no agent program's settings.

## Use cases

### UC-MA1: An agent uses a tool as the person who asked

```gherkin
Given a company member asks the company's agent for work that needs a server the company declares with stored logins
When the agent lists the server's tools and calls one of them
Then both requests reach the server under that member's own login, including when the member is a workspace administrator
And the agent supplied no credential
But when that member has no stored login for the server
Then the call is refused naming the member and the missing login
And no other login is used
But when the agent requests either operation under another member's login
Then the request fails without contacting the server
```

### UC-MA2: Run a company's unattended work under the company's own login

```gherkin
Given a developer has a company's work started by events, with nobody asking
When that work needs a server the company declares as needing a login
Then the server is reached under the company's own login
But when the company has declared no login of its own for that server
Then the call is refused naming the server and the missing login
```

### UC-MA3: An agent learns a server's tools only when it needs them

```gherkin
Given a developer has declared servers for the machine and for a company
When an agent working for that company lists the servers
Then it sees each server's name and purpose, with no tool definitions and without contacting a server
When it lists one server's tools
Then it receives that server's tool catalog
```

### UC-MA4: Each company reaches its own server under one name

```gherkin
Given a developer has two companies that each declare a server under the same name at their own address
When each company's agent calls a tool of that server
Then each call reaches its own company's address
```

### UC-MA5: Sign in once while the agent waits and be answered in the same turn

```gherkin
Given a company member asks the agent in a direct message for work that needs a server the company declares with sign-in
And the member has never signed in to that server
When the agent calls a tool of that server
Then the member receives a sign-in link in a direct message, and nowhere else
And the link reaches the agent neither then nor with a later message
When the member signs in with their own address while the call waits
Then the call reaches the server under the member's own login
And the same turn answers
But when the member signs in with an account the server reports under another address
Then that login is not kept, the member is told so, and the agent's call learns that the sign-in was not kept
```

### UC-MA6: Finish a late sign-in and ask again

```gherkin
Given a member has received a sign-in link and has not used it
When the agent's call stops waiting
Then the agent learns that a sign-in is pending and that a link was sent, and nothing secret
When the member then signs in
Then the member is told in a direct message that they are signed in and how to go on
And no turn starts until they do
```

### UC-MA7

### UC-MA8: Keep working without signing in again

```gherkin
Given a member has signed in to a server
When their login runs out and the agent calls a tool for them
Then instrukt renews the login and the call reaches the server
But when the authorization server no longer accepts the login's renewal
Then the login is removed and a new sign-in starts
But when, at a renewal, the server reports the login under another address than the member's
Then the login is removed and a new sign-in starts
```

### UC-MA9: Sign out of a server

```gherkin
Given a member has signed in to a server
When they ask the agent to sign them out of it
Then their login is removed from the computer
And a request to revoke it is sent where the server offers revocation, whether or not that ends it at the server
And the agent's next call for them starts a new sign-in
```

### UC-MA10: Remove a person's logins as an operator

```gherkin
Given a person has signed in to a company's servers
When the operator removes that person's logins for the company
Then none of them is kept on the computer
And a sign-in that person had started keeps nothing when they complete it
And a call for that person starts a new sign-in
```

### UC-MA11: An agent acting for a member uses a server that answers an earlier protocol version

```gherkin
Given a company member's request needs a tool of the company's declared server
And that server answers an earlier protocol version instrukt also speaks
When the agent calls the tool for the member
Then the call returns the tool's result
And every request to the server after the first names the version the server answered
But when the server answers a version instrukt does not speak
Then the call fails naming both versions
```

### UC-MA12: Inherit a host-level shared OAuth client across multiple companies

```gherkin
Given the host operator declared a reusable OAuth client under global `mcp_clients` and registered its single return address with the vendor once
When two different companies declare MCP servers referencing that client via `sign_in.client_ref`
Then each company validates and signs its own speakers in using that host client's shared return address
And neither company's settings or secrets file holds the host client's secret
And speakers' tokens remain isolated by company and email address
```

### UC-MA13: Discover a remote MCP server's auth mode and verify ingress reachability locally

```gherkin
Given an operator or admin is connecting a remote MCP server URL
When they run `instrukt mcp discover <url>`
Then instrukt reports whether the server supports dynamic registration, PKCE S256, RFC 9207 `iss`, OpenID Provider metadata, the signed return and EMA `jwt-bearer`
When they run `instrukt mcp check-ingress`
Then instrukt verifies local `ingress.url` and the cluster endpoint end-to-end through the real external sign-in return path without reading any other computer's configuration
```

### UC-MA14: Company administrator connects or updates an MCP service in a direct message

```gherkin
Given a company member whose connector record marks them as a workspace administrator sends a direct message to the company's agent asking to connect a service
When the company agent inspects `mcp` config and patches `mcp.<name>` for its own company
Then the patch is accepted and validated
```

### UC-MA15

### UC-MA16

### UC-MA17: Sign in to a server whose provider proves its return by signature

```gherkin
Given a company declares a server with sign-in whose authorization server does not name itself on the return but signs its returns as an OpenID Provider for the company's client
And the operator has not accepted returns without an issuer for that server
And a company member who has never signed in to it asks the agent for work that needs it
When the member signs in with their own address from the link they receive
Then the call reaches the server under the member's own login
And the same turn answers
But when the return of that sign-in carries no signed proof, or a proof that is not for that sign-in, that code or that authorization server
Then the code is not exchanged, no login is kept, and the agent's call learns that the sign-in failed
```

### UC-MA18: Stored MCP sign-in credentials are encrypted at rest and fail closed without their key

```gherkin
Given a company member signs in to an MCP server (including renewal and confidential dynamic client registration)
When instrukt persists the resulting access token, refresh token, dynamic client secret, or active PKCE verifier in `state/instrukt.db`
Then the raw SQLite rows and database bytes hold authenticated ciphertext under `INSTRUKT_STATE_KEY` in machine-local `secrets.env` and never plaintext tokens or secrets
And neither the tokens nor `INSTRUKT_STATE_KEY` is written to the company home
And subsequent calls and token renewals decrypt and use the login transparently
But when `INSTRUKT_STATE_KEY` is missing, malformed, or replaced, or a stored ciphertext is tampered with or unencrypted
Then a call using that login fails closed naming `INSTRUKT_STATE_KEY` without disclosing ciphertext or key material
And `instrukt mcp sign-out` still removes the unusable login so the member can sign in again
```

### UC-MA19: Operator signs in once to a machine-wide MCP server and platform sessions reuse the login

```gherkin
Given the machine operator has declared a machine-wide MCP server configured for interactive OAuth sign-in
And the operator has never signed in to that server
When the operator or a platform session lists that server's tools or calls one of its tools
Then instrukt initiates OAuth sign-in through the ingress return path without requiring a company chat connector
And presents the single-use sign-in link directly on the command surface without disclosing codes, verifiers, client secrets, or tokens
When the operator completes sign-in in their browser through that link
Then the operator or platform session can complete the requested operation under the signed-in login
And the credentials are stored encrypted at rest under the machine-local state key
And subsequent platform sessions reuse that login without prompting the operator to sign in again
```

### UC-MA20: Renew an expired or rejected machine-wide MCP login automatically

```gherkin
Given the machine operator has signed in to a machine-wide MCP server
When the stored access token nears expiry or the server rejects it as unauthorized during a tool listing or tool call
Then instrukt renews the login automatically using its refresh token and completes the call without prompting the operator again
But when the authorization server refuses the renewal or no refresh token was issued
Then the unusable login is removed and a new interactive sign-in starts with a fresh link on the command surface
```

### UC-MA21: Keep authenticated machine-wide MCP servers invisible to company sessions

```gherkin
Given the machine operator has declared an authenticated machine-wide MCP server (with interactive sign-in or a static machine login) and an open machine-wide MCP server
When a company-scoped session lists visible MCP servers
Then it sees the open machine-wide server (unless replaced by that company) and never sees the authenticated machine-wide server
When that company-scoped session attempts to list tools or call the authenticated machine-wide server by name
Then the call is refused without exposing the server or the machine operator's login
```

### UC-MA22: Pass configured scopes on dynamic client registration and re-register when they change

```gherkin
Given a company declares an MCP server with `speaker_login: sign-in`, dynamic client registration, and configured `sign_in.scopes`
When a company member signs in for the first time
Then dynamic client registration sends `"scope"` with the space-joined configured scopes
When `sign_in.scopes` is later changed on that server declaration and a member calls a tool
Then instrukt retires the previous dynamic registration and its logins, registers a new dynamic client with the updated `"scope"`, and starts a fresh sign-in
```

### UC-MA23: Send a member their sign-in link before they need it

```gherkin
Given a company declares a server with sign-in and a member has never signed in to it
When a colleague asks the agent to welcome that member and the agent sends them their link
Then the member receives the link in a direct message, and neither the colleague nor the agent sees it
When the member signs in with their own address later that day
Then the member is told that they are signed in and how to go on
And the agent's next call for them reaches the server under their own login
But when the member lost the link and it is sent again
Then a fresh link arrives and the earlier one no longer signs them in
```

<!-- planned:company-mcp-oauth -->

### UC-MA24: Connect a company to a service for work nobody asks for

```gherkin
Given an administrator has declared the account that signs in to a service for a company
When the administrator requests the company's sign-in link for that service
Then a single-use link is presented to them, or reaches the member they name in a direct message
When someone signs in through it with the declared account after the command has ended
Then the service shows as signed in for the company, with that account
And the company's unattended work reaches the service under that login
But when another account signs in through the link
Then nothing is kept, and the status says that the account was not the declared one
And the account's own sign-in to the company's services keeps working
```

### UC-MA25: Keep a company's unattended work connected

```gherkin
Given a company's designated account has signed in to a service
When the login runs out and unattended work calls a tool of that service
Then instrukt renews the login and the call reaches the service with nobody involved
But when the login can no longer be renewed
Then the call is refused and no other login is used
And the operator is asked for attention once, with the command that requests a new link
When the designated account signs in through the new link
Then unattended work reaches the service again
```

### UC-MA26: End a company's own login and leave the others

```gherkin
Given a company's designated account has signed in to two services
And a member with that same address has signed in to them personally
When the administrator ends the company's own login for one service
Then the company's unattended work is refused at that service
And the company's other login and the member's logins keep working
And no other company's login is touched
```

<!-- /planned:company-mcp-oauth -->

## Known caveats

- Only servers reached over the network are supported. A server that runs as a
  local program, or that keeps state between calls, is not.
- A credential value a server returns changed, encoded or in pieces is not
  recognised and is not removed.
- A speaker's login is a stored value or a sign-in (interactive OAuth). A
  shared company API key impersonating arbitrary users is not supported.
- A sign-in needs the person to open the link in a browser that reaches the
  authorization server. A server may ask the person to approve every sign-in.
- A call that waits on a sign-in holds the agent's turn for up to 90 seconds.
- A sign-in's return reaches the issuing computer only through the cluster
  NATS endpoint: a computer that cannot reach it completes no sign-in, and a
  return arriving while it cannot be reached is lost; the person signs in
  again. A writer to the cluster endpoint can disturb returns; the cluster
  endpoint is trusted for that.
- Clients are registered beforehand or dynamically. A client identified by a
  metadata document of its own is not supported, nor is an authorization
  server without `S256`, a public client the authorization server registers
  differently than asked, or, without `sign_in.identity`, an authorization
  server that is no OpenID Provider. Each is refused with its reason.
- A server whose authorization server does not announce that it names itself
  on the return is signed in to only on the operator's acceptance or by a
  signed return. On the operator's acceptance a compromised authorization
  server could capture a person's sign-in at any other authorization server
  that accepts a registration of its return path and names no issuer on its
  return, inside the company home or outside it, declared in instrukt or not.
- The address comparison relies on what the server reports: with OpenID
  Connect a verified address, with a declared identity request what the
  operator's declaration asserts. It does not prove that one person holds the
  account.
- An authorization server that keeps a replaced refresh token valid, as
  instrukt discards it rather than revoking it, leaves a copy of that token
  usable at the server after renewal and after sign-out, possibly without
  end; one that offers no revocation keeps every token it issued valid after
  sign-out until it expires there.
- A server may keep honouring a login's renewal for an account it has
  disabled while refusing the renewed access token. The stored login is then
  paused, not ended: calls fail naming the server until the account is
  enabled again or the login is removed.
- A server may send a refusal back without a `state`. Such a return belongs
  to no sign-in: the person sees the neutral page, the agent's call learns
  that the sign-in is still pending, and the sign-in ends when it expires.
- A person who can no longer reach the agent keeps their logins in the state
  database until they sign out, the operator removes them, or the
  authorization server refuses a renewal.
- Stored logins, dynamic client secrets, and active PKCE verifiers are
  encrypted at rest in `state/instrukt.db` under `INSTRUKT_STATE_KEY` in
  machine-local `secrets.env` (`project/instrukt/spec/feature/work/state-database`);
  any process of the same operating-system user that can read both files shares
  that OS-user trust boundary, while an isolated company guest holds no other
  company's logins or key
  (`project/instrukt/design/architecture/company-hosting`). With a person's own
  login the agent holds that person's rights at the server, and in a channel
  text of other people accompanies the speaker's message and can steer what
  happens under the speaker's name.
- The agent program's own MCP settings are untouched and unknown to instrukt:
  a server configured there is reached by that program, without these rules.
- A speaker's logins are found by the email address the connector's provider
  holds for them. Two accounts the provider gives one address reach the same
  member entry.


- A signed return carries an ID token through the person's browser and the
  cluster endpoint until it is claimed, with the subject and whatever other
  claims the provider puts in it; it is checked and then dropped.
- An authorization server that lists the signed return but cannot produce it
  for the client fails each sign-in that takes one; the operator's acceptance
  of returns without an issuer, or an authorization server that names itself
  on the return, is then the way to sign in.
- An authorization server that signs ID tokens only with algorithms outside
  the supported ones, such as `EdDSA` or `ES512`, does not offer the signed
  return: its sign-ins are refused unless it names itself on the return or
  the operator accepts returns without an issuer.
- A machine-wide sign-in grants no additional MCP access. Platform and
  unbound sessions already permitted to call the server under
  `project/instrukt/spec/feature/configuration/roles-and-capabilities`
  use the operator's scopes until sign-out or revocation. The machine home
  has one operator, so there is no speaker email to match.

<!-- planned:company-mcp-oauth -->

- instrukt knows only the logins kept on its own computer. Where an
  authorization server ends all of an account's grants at once, ending a
  company's own login can end one the same account gave the same client, or
  another client of the same provider project, elsewhere. An operational
  account and client used by one environment avoid it.
- A company's own login discarded without a revocation request stays valid at
  the authorization server until it lapses there or the account's holder ends
  it.

<!-- /planned:company-mcp-oauth -->

## See Also

- [project/instrukt/spec/domain/company](../../domain/company.md)
- [project/instrukt/spec/domain/runner](../../domain/runner.md)
- [project/instrukt/spec/feature/configuration/company-homes](../configuration/company-homes.md)
- [project/instrukt/spec/feature/configuration/layered-configuration](../configuration/layered-configuration.md)
- [project/instrukt/spec/feature/runner/session-continuity](session-continuity.md)
- [project/instrukt/spec/feature/company/conversations](../company/conversations.md)
- [project/instrukt/spec/feature/runner/single-ingress-webhook-termination](single-ingress-webhook-termination.md) — the receiver that serves the sign-in return.
- [project/instrukt/spec/feature/work/state-database](../work/state-database.md) — where logins, clients and pending sign-ins are kept.

- [project/instrukt/adr/0008-signed-return-on-jsonwebtoken-and-direct-dynamic-registration](../../../adr/0008-signed-return-on-jsonwebtoken-and-direct-dynamic-registration.md) — why the signed return is verified on `jsonwebtoken` and registered by a direct RFC 7591 request rather than through `openidconnect`.

- [project/instrukt/adr/0009-application-level-aead-for-state-db-credentials](../../../adr/0009-application-level-aead-for-state-db-credentials.md) — why stored state-database credentials use application-level `ring` AES-256-GCM AEAD with `INSTRUKT_STATE_KEY` in `secrets.env` rather than SQLCipher or per-column `age`.
- https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization — MCP authorization: protected resource metadata, authorization server discovery order, client registration, PKCE with `S256` required, `resource` in authorization and token requests, scope selection, the bearer header.
- https://www.rfc-editor.org/rfc/rfc6749 — OAuth 2.0: the authorization code grant, `state`, optional refresh tokens, the refresh token grant and replacing a refresh token, `invalid_grant`; a code lifetime of at most ten minutes is recommended. The ten minutes of a pending sign-in are instrukt's own.
- https://www.rfc-editor.org/rfc/rfc7636 — PKCE: a verifier of 43 to 128 unreserved characters with at least 256 bits of entropy, and `S256`, the base64url form of the verifier's SHA-256 digest.
- https://www.rfc-editor.org/rfc/rfc8707 — resource indicators: the `resource` parameter, an absolute identifier without a fragment, in authorization and token requests.
- https://www.rfc-editor.org/rfc/rfc9728 — protected resource metadata: `resource`, `authorization_servers`, `scopes_supported`; `resource` must equal the protected resource's identifier the metadata address was built from.
- https://www.rfc-editor.org/rfc/rfc8414 — authorization server metadata: `issuer`, `registration_endpoint`, `revocation_endpoint`, `code_challenge_methods_supported`; `issuer` must equal the issuer identifier the metadata address was built from.
- https://www.rfc-editor.org/rfc/rfc7591 — dynamic client registration: `redirect_uris`, `token_endpoint_auth_method: none` for a public client; a server may protect registration or register other values than asked, which its answer shows.
- https://www.rfc-editor.org/rfc/rfc7009 — token revocation: `token` and `token_type_hint`; revoking one token may revoke others of the same grant; success also for an unknown token.
- https://www.rfc-editor.org/rfc/rfc9207 — the `iss` authorization response parameter, compared exactly, and refused when missing from a server that says it sends it.
- https://www.rfc-editor.org/rfc/rfc9700 — OAuth security best current practice: mix-up attacks between authorization servers and their defenses, among them a distinct return address per authorization server.
- https://openid.net/specs/openid-connect-core-1_0.html — the ID token and its validation (§3.1.3.7), the UserInfo endpoint and its `sub` agreeing with the ID token's (§5.3.2), the `openid` and `email` scopes, `email` and `email_verified`.

- https://openid.net/specs/openid-connect-core-1_0.html#HybridFlowAuth — the hybrid flow: `code id_token`, its ID token's `c_hash` and `nonce` checked before the code is used, and the token endpoint's ID token naming the same issuer and subject.
- https://openid.net/specs/oauth-v2-multiple-response-types-1_0.html — `code id_token` and its default encoding in the fragment.
