---
visibility: internal
number: 11
date: 2026-12-16
description: Resolve SharePoint group grants for Teams channel files through a selected-site membership read.
---
# Resolve Channel Site Groups — ADR

## Context

A file in a standard channel can grant access through a SharePoint group.
Graph's [siteGroup identifier](https://learn.microsoft.com/en-us/graph/api/resources/sharepointidentityset)
is local to a site. The group can contain the
[Microsoft 365 group principal](https://learn.microsoft.com/en-us/sharepoint/dev/transform/modernize-connect-to-office365-group-permissions)
that represents the team's members. A connector given tenant file access
needs evidence that the file's actual grant covers the audience.

## Decision

Resolve these principals with a read-only
[SharePoint group users request](https://learn.microsoft.com/en-us/previous-versions/office/sharepoint-visio/jj246607(v=office.15))
through the injected transport of `project/instrukt/adr/0010-use-narrow-teams-rest-clients`.
Use [selected-site access](https://learn.microsoft.com/en-us/sharepoint/dev/sp-add-ins-modernize/understanding-rsc-for-msgraph-and-sharepoint-online)
and a separate certificate credential. Keep the directory comparison and
file reads on Graph.

## Alternatives Considered

- Graph's [SharePoint group members operation](https://learn.microsoft.com/en-us/graph/api/sharepointgroup-list-members)
  addresses SharePoint Embedded containers. An ordinary Teams document
  library has no such container grant. Matching a group title or assuming
  every item inherits the folder's access would miss a restricted file.
- [Oxipoint](https://docs.rs/crate/oxipoint/0.0.1-beta9/source/src/sharepoint/principals/mod.rs)
  models the group lookup. Its [transport](https://docs.rs/crate/oxipoint/0.0.1-beta9/source/src/http/transport.rs)
  allows a supplied HTTP client and disabling retries, but buffers error
  bodies before returning even with retries disabled. The caller cannot
  cap that read through the group operation. The
  [async-sharepoint client](https://docs.rs/crate/async-sharepoint/0.1.9/source/src/client.rs)
  also consumes response bodies internally. Replacing the transport for a
  single collection read would leave only the request path and decoding.
- [Azure Identity's certificate credential](https://docs.rs/crate/azure_identity/1.0.0/source/Cargo.toml)
  requires OpenSSL. The existing OAuth client accepts assertion parameters
  and the existing JWT library supports the
  [Entra certificate profile](https://learn.microsoft.com/en-us/entra/identity-platform/certificate-credentials).
  They keep signing on the existing crypto stack and token requests on the
  same bounded transport.

## Consequences

The adapter can recognize a channel's ordinary group grant without changing
file access. It incurs additional membership reads and owns the mapping
from SharePoint claims to directory principals. Operators must provision
and rotate a certificate and authorize each channel site. That grant allows
reading site content beyond group membership. A site that hides its group
membership can leave access unprovable.
