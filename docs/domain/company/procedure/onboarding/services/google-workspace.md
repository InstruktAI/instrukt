---
description: Connect a company's Google Workspace services over MCP — the company's own Internal Google OAuth client in its own Cloud project, the services the operator and company owner agreed enabled and declared, Workspace admin settings, and per-person Google sign-in.
visibility: internal
---

# Google Workspace Service Onboarding — Procedure

## Required reads

- [company/procedure/onboarding/services/overview](overview.md)

## Goal

Connect the Google Workspace services the platform operator and the company
owner agreed on over Google's hosted MCP servers, through
`company/procedure/onboarding/service-connection`, so every person in the
company reaches them under their own Google Workspace account
(`speaker_login: sign-in`), matching the canonical email address their
messaging workspace shows for them.

Each company has its own Google OAuth client, created in the company's own
Google Cloud project with the consent screen audience **Internal**, wherever the
company's machine runs, a company guest on Instrukt AI's host included. A
company declares that client with `sign_in.client`, never a host-level
`sign_in.client_ref` shared across companies, even where a host client with
Google's issuer exists. An External app that requests restricted scopes (Gmail,
`drive.readonly`, `chat.messages.readonly`) needs Google's app verification and
a yearly CASA security assessment, and an unverified External app is capped at
100 new users across everyone; an Internal app is exempt
([verification](https://support.google.com/cloud/answer/13461325),
[user cap](https://support.google.com/cloud/answer/13464323)). The company's
project also carries its own Google quota, so companies never draw on each
other's.

The agreement between the operator and the company owner is the record of what
gets turned on and declared. Google's Admin Console **Trusted** status opens
every Workspace service to a client, so what a person can reach through the
company's agent is bounded by what steps 3 and 7 enable and declare, never by
Google.

The setup relies on instrukt to screen prompts and responses against prompt
injection, which Google's MCP security guide requires, and to keep stored
credentials encrypted at rest, which Google's policy requires; this procedure
establishes neither.

## Preconditions

- The preconditions of
  `company/procedure/onboarding/service-connection` hold, with the platform
  operator running this procedure: the company's own client (`sign_in.client`)
  and its secrets are operator-only there.
- The company has a Google Workspace or Cloud Identity organization; an
  Internal audience requires one.
- The operator and the company owner have agreed which Workspace services are
  allowed, and the agreement is on record. Services Google lists as Developer
  Preview (Classroom, Universal Search) are not offered.
- The company's Google Workspace administrator is reachable, and so is
  someone who can create a Cloud project in the company's organization and
  administer service usage on it (`roles/serviceusage.serviceUsageAdmin`).
- Each person who will use these services through the company's agent holds a
  Google Workspace account in the company's organization under the canonical
  email address shown in their messaging workspace.

## Steps

1. **Resolve the agreed services.** Read the agreed list from the record and
   resolve each service from [Google's MCP server
   guide](https://developers.google.com/workspace/guides/configure-mcp-servers)
   and [tool
   reference](https://developers.google.com/workspace/guides/mcp-server-tools),
   which own endpoints, scopes and each tool's status. A server's MCP service
   name is its host; its address is `https://<MCP service>/mcp/v1self`, the
   variant for clients without MCP elicitation, which instrukt's MCP client
   announces no support for. People has no such variant; its address is
   `https://people.googleapis.com/mcp/v1`.

   | Service | MCP service | Product API |
   | --- | --- | --- |
   | Gmail | `gmailmcp.googleapis.com` | `gmail.googleapis.com` |
   | Drive | `drivemcp.googleapis.com` | `drive.googleapis.com` |
   | Docs | `docsmcp.googleapis.com` | `docs.googleapis.com` |
   | Sheets | `sheetsmcp.googleapis.com` | `sheets.googleapis.com` |
   | Slides | `slidesmcp.googleapis.com` | `slides.googleapis.com` |
   | Calendar | `calendarmcp.googleapis.com` | `calendar-json.googleapis.com` |
   | Chat | `chatmcp.googleapis.com` | `chat.googleapis.com` |
   | Tasks | `tasksmcp.googleapis.com` | none |
   | People | `people.googleapis.com` | `people.googleapis.com` |

   Record the services and what each is used for in the company's knowledge
   through `company/procedure/onboarding/service-connection`.
2. **Have the project created.** Lead the person who can create Cloud projects
   in the company's organization to create a project with the company's
   organization as its parent, and to give you its project ID. Their part is
   done when the project exists under the organization and you hold its ID.
3. **Have the agreed services enabled.** Prepare for the person holding
   `roles/serviceusage.serviceUsageAdmin` on that project the one command that
   enables the agreed MCP services and their product APIs, `gcloud services
   enable <MCP services> <product APIs> --project=<PROJECT_ID>` ([Google's
   enable guide](https://docs.cloud.google.com/mcp/enable-disable-mcp-servers.md.txt)),
   and ask them to run it and then list what is enabled with `gcloud services
   list --enabled --project=<PROJECT_ID>` ([Google's listing
   guide](https://docs.cloud.google.com/service-usage/docs/list-services.md.txt),
   `roles/serviceusage.serviceUsageViewer`). Compare the listed MCP service
   names with the agreed list; a Workspace MCP service enabled beyond it is
   disabled by the same person. Their part is done when the enabled MCP
   services equal the agreed list.
4. **Have the consent screen configured.** Lead the project's owner one action
   at a time through `Google Auth Platform`: complete `Branding`, set
   `Audience` to **Internal**, and add under `Data Access` the scopes that
   Google's tool reference lists for the agreed servers and the tools the
   agreement allows. No Google API reads a consent screen's scopes, so their
   part is done when they read the `Audience` and `Data Access` pages back to
   you and they match the agreement.
5. **Have the OAuth client created.** Lead the same person to create a **Web
   application** client in `Google Auth Platform > Clients` with *"Use this
   client for an AI-powered agent"* enabled ([Google's AI-agent client
   setting](https://support.google.com/cloud/answer/15549257)), and to give the
   platform operator the client ID and secret through the protected route the
   company and operator use for secrets, never in a conversation or a commit.
   The client's return addresses follow in step 8. Their part is done when the
   platform operator holds both values.
6. **Store the client.** The platform operator stores the id and the secret
   at their own terminal with `instrukt secrets --company <company> set
   <NAME>` (`instrukt secrets set -h`), each from redirected stdin or
   `--from-file`, as `company/procedure/onboarding/service-connection` step 7
   directs.
7. **Declare each agreed server.** Per
   `company/procedure/onboarding/service-connection`, probe each address
   from step 1 with `instrukt mcp discover <url> --json`: Google's
   authorization server offers no dynamic client registration, and requires a
   static client with PKCE S256. Declare each server with `speaker_login:
   sign-in`, `sign_in.client` whose `id` and `secret` reference the values
   stored in step 6, and `sign_in.scopes` set to that server's scopes from step
   4, so a sign-in asks for no more than the consent screen carries. Apply any
   further requirement `discover` reports, run `instrukt mcp check-ingress`,
   and validate the home.
8. **Have the return addresses registered.** Run `instrukt mcp clients
   --company <company>`, which gives one return address for each declared
   server. Give the person from step 5 each address and lead them to add all of
   them as authorized redirect URIs on the client. Their part is done when
   `Google Auth Platform > Clients` shows the client saved with every address.
9. **Have the admin settings set.** Give the company's Google Workspace
   administrator the agreed services and lead them one action at a time through
   the settings Google names for external agents ([Google's elicitation
   and admin guide](https://developers.google.com/workspace/guides/mcp-elicitation.md.txt)):
   `Security > Access and data control > API controls`, so the company's client
   and the agreed services are not blocked, and `Agents > Agent access
   management > User review for external agents`, set as the company owner
   chooses. A person's approval never overrides an admin block. Their part is
   done when they confirm both settings.
10. **Finish record and per-person proof.** Complete validation, proof,
    company-knowledge recording, commit and report through
    `company/procedure/onboarding/service-connection`. Each person's first
    request to the company's agent for a server signs them in once with their
    Google Workspace account, and what they reach inherits that account's
    permissions and the company's data governance.

## Outputs

- The company's own Internal OAuth client in its own Cloud project, with every
  declared server's return address registered, or reported open awaiting the
  person whose step is unfinished.
- The enabled MCP services equal to the agreed list.
- Each agreed server declared in the company's `mcp` configuration with
  `speaker_login: sign-in` and `sign_in.client`, validated and listed by
  `instrukt mcp list`.
- The Workspace admin settings confirmed, or reported open awaiting the
  administrator.
- The services recorded in the company's knowledge documents in a separate
  worktree.

## Recovery

- **A person is blocked or told the app is unverified during sign-in.** An
  Internal app admits accounts of the company's organization only: confirm the
  person signs in with their organization account, that `Audience` is
  **Internal** (step 4), and that no admin block applies (step 9).
- **OAuth authorization fails with a client or redirect error.** Compare the
  addresses `instrukt mcp clients --company <company>` gives with the client's
  authorized redirect URIs (step 8) and confirm the AI-agent setting (step 5);
  after `ingress.url` changes, repeat step 8.
- **A call is refused for a missing permission.** Compare the server's
  `sign_in.scopes` with `Data Access` on the consent screen and with the scopes
  Google's tool reference lists for that tool (steps 4 and 7); the person ends
  their sign-in and signs in again after a change.
- **A person is asked to sign in again once their access token ends.** The login
  holds no refresh token and cannot be renewed; Google issues one only when the
  sign-in asks for offline access. Report it as an unfinished requirement
  through the procedure's reporting route (`general/policy/onboarding`).
- **Calls are refused for quota.** Google's quota is per project and product
  ([quota tiers](https://developers.google.com/workspace/guides/quota-usage-tiers));
  the company's project owner asks Google for more, and no other company is
  affected.
- **A person signed in with the wrong Google account.** End their sign-in per
  `company/procedure/onboarding/service-connection` (`instrukt mcp sign-out`)
  and have them sign in again with the account matching their canonical
  messaging workspace email.
- **A person can sign in but cannot view or change a file, event or space.**
  Google enforces per-account sharing permissions; route the adjustment to the
  area owner recorded in company knowledge.

## See Also

- [company/procedure/onboarding/overview](../overview.md)
- [company/procedure/onboarding/service-connection](../service-connection.md)
- https://developers.google.com/workspace/guides/configure-mcp-servers
- https://developers.google.com/workspace/guides/mcp-server-tools
- https://developers.google.com/workspace/guides/mcp-elicitation.md.txt
- https://developers.google.com/workspace/guides/configure-mcp-security
- https://developers.google.com/workspace/guides/quota-usage-tiers
- https://docs.cloud.google.com/mcp/enable-disable-mcp-servers.md.txt
- https://docs.cloud.google.com/service-usage/docs/list-services.md.txt
- https://support.google.com/cloud/answer/13461325
- https://support.google.com/cloud/answer/13464323
- https://support.google.com/cloud/answer/15549257
