---
description: Connect a company's Google Workspace services over MCP — the company's own Internal Google OAuth client in its own Cloud project, the services the operator and company owner agreed enabled, screened and declared, Workspace admin settings, and per-person Google sign-in.
visibility: local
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
an annual security assessment, and an unverified External app has a 100-user
cap; an Internal app is exempt
([verification](https://support.google.com/cloud/answer/13461325),
[security assessment](https://support.google.com/cloud/answer/13465431),
[user cap](https://support.google.com/cloud/answer/13464323)). The company's
project also carries its own Google quota, so companies never draw on each
other's.

The agreement between the operator and the company owner is the record of what
gets turned on and declared. The client is **Trusted** in the company's Admin
Console (step 11), which opens every Workspace service to it, so what a person
can reach through the company's agent is bounded by what steps 3 and 9 enable
and declare. Within that, instrukt reaches Google's `/mcp/v1self` servers
(People's `/mcp/v1`, step 1), which offer the tools and results meant to run
without a person's approval; a specific call can still need approval,
depending on admin policy and the item it touches (step 11). The agreement can
cover no more than those servers offer.

Among the security measures Google's user data policy requires
([policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy)),
two fall to this setup: prompts and responses screened against prompt
injection, which step 4 sets up with Google's Model Armor in the company's
project, and OAuth access and refresh tokens encrypted at rest, which is
instrukt's to provide. Declaring a server (step 9) lets a person's first
request start a sign-in, so before step 9 confirm that the installed
instrukt's own documentation (`instrukt docs`) states that stored sign-ins are
encrypted at rest. Until it does, do steps 1 to 8 and 11, report the gap at
once as an unfinished requirement through the procedure's reporting route
(`general/policy/onboarding`), and leave steps 9, 10 and 12 until it is
confirmed. Google deletes an OAuth client that stays unused for six months, so
a longer wait ends with a new client (Recovery).

### Shared calendar publication

For `company/procedure/onboarding/calendars`, apply this section independently.
The MCP setup below applies only to agreed agent access.

- Use the authorized owner's inventory alongside Google's
  [Calendar tools](https://developers.google.com/workspace/guides/mcp-server-tools).
  The caller's calendar list covers owned and subscribed calendars. Verify
  the data owner separately from managers with the owner role. Use the
  [Calendar API](https://developers.google.com/workspace/calendar/api/v3/reference/calendars/insert)
  as the intended company data owner for creation. Check group permissions and
  individual subscription separately under Google's
  [sharing model](https://developers.google.com/workspace/calendar/api/concepts/sharing).
- Use the publisher's provisioning procedure for a separate company-controlled
  offline grant. Prepare the required destinations and minimum
  [scopes](https://developers.google.com/workspace/calendar/api/auth) for the
  account holder. Keep sharing administration separate from routine event writes.
  Have the holder complete the provider consent screen and resume on verified
  account, encrypted grant storage and a successful refresh after expiry.
- Prefer a separate company Cloud project for the publisher. Before replacing
  or revoking a grant, check other clients affected for that account under
  [Google's project-wide revocation rules](https://developers.google.com/identity/protocols/oauth2/web-server#tokenrevoke).
  Repeat consent on lost renewal, then prove a refreshed call and check
  independent connections still work.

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
- The company's Google Workspace administrators are reachable: the one holding
  the Service Settings administrator privilege and the one holding the Security
  administrator privilege, who may be the same person. So is someone who can
  create a Cloud project in the company's organization and administer service
  usage (`roles/serviceusage.serviceUsageAdmin`) and Model Armor floor settings
  (`roles/modelarmor.floorSettingsAdmin`) on it.
- The company's `ingress.url` is an HTTPS address on a domain name, not a raw
  IP address, whose top-level domain is on the public suffix list: Google
  refuses any other return address
  ([redirect rules](https://support.google.com/cloud/answer/15549257)).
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

   Compare the agreement with the tools the tool reference lists for
   `/mcp/v1self` (for People, `/mcp/v1`): a tool that always needs a person's
   approval, such as moving an item to the trash, is not offered there, and
   whatever the agreement asks beyond those tools is reported back to the
   company owner before you continue. Record the services and what each is
   used for in the company's knowledge through
   `company/procedure/onboarding/service-connection`.
2. **Have the project created.** Lead the person who can create Cloud projects
   in the company's organization to create a project with the company's
   organization as its parent, and to give you its project ID. Their part is
   done when the project exists under the organization and you hold its ID.
3. **Have the agreed services enabled.** Prepare for the person holding
   `roles/serviceusage.serviceUsageAdmin` on that project the one command that
   enables the agreed MCP services, their product APIs and Model Armor,
   `gcloud services enable <MCP services> <product APIs>
   modelarmor.googleapis.com --project=<PROJECT_ID>` ([Google's enable
   guide](https://docs.cloud.google.com/mcp/enable-disable-mcp-servers.md.txt)),
   and ask them to run it and then list what is enabled with `gcloud services
   list --enabled --project=<PROJECT_ID>` ([Google's listing
   guide](https://docs.cloud.google.com/service-usage/docs/list-services.md.txt),
   `roles/serviceusage.serviceUsageViewer`). Compare the listed MCP service
   names with the agreed list; People's MCP service and product API share one
   name, so it is listed once. A Workspace MCP service enabled beyond the
   agreed list is disabled by the same person with `gcloud services disable
   <MCP service> --project=<PROJECT_ID>`. Their part is done when the enabled
   MCP services equal the agreed list.
4. **Have the MCP traffic screened.** Prepare for the person holding
   `roles/modelarmor.floorSettingsAdmin` on the project the commands that
   point gcloud at Model Armor's global endpoint, which Google requires before
   gcloud manages floor settings, and have Model Armor inspect every call to
   and answer from Google's MCP servers in the project and block what matches
   its filters ([Google's MCP security
   guide](https://developers.google.com/workspace/guides/configure-mcp-security),
   [floor settings](https://docs.cloud.google.com/model-armor/configure-floor-settings)):

   ```
   gcloud config set api_endpoint_overrides/modelarmor "https://modelarmor.googleapis.com/"
   gcloud model-armor floorsettings update \
     --full-uri='projects/<PROJECT_ID>/locations/global/floorSetting' \
     --enable-floor-setting-enforcement=TRUE \
     --add-integrated-services=GOOGLE_MCP_SERVER \
     --google-mcp-server-enforcement-type=INSPECT_AND_BLOCK \
     --pi-and-jailbreak-filter-settings-enforcement=ENABLED \
     --pi-and-jailbreak-filter-settings-confidence-level=MEDIUM_AND_ABOVE \
     --malicious-uri-filter-settings-enforcement=ENABLED \
     --add-rai-settings-filters='[{"confidenceLevel": "MEDIUM_AND_ABOVE", "filterType": "DANGEROUS"}]'
   ```

   The prompt-injection filter is on because Workspace traffic carries
   people's own words: mail, documents and messages. Cloud Logging of the
   screened traffic stays off, since Model Armor would log every payload in
   full. Model Armor runs in certain regions only, and Google notes that MCP
   calls from elsewhere may be routed differently; where the company's data
   must stay in a region, raise it with the company owner before this step.
   Their part is done when `gcloud model-armor floorsettings describe
   --full-uri='projects/<PROJECT_ID>/locations/global/floorSetting'` shows
   `GOOGLE_MCP_SERVER` with `INSPECT_AND_BLOCK` and the filters above.
5. **Have the consent screen configured.** Lead the project's owner one action
   at a time through `Google Auth Platform`: complete `Branding`, adding the
   registrable domain of the company's `ingress.url` (`example.com` for
   `https://in.example.com`) under `Authorized domains`, since Google requires
   every domain the client's configuration uses to be registered there first
   ([branding](https://support.google.com/cloud/answer/15549049); not yet
   tried with a real project); set
   `Audience` to **Internal**; and add under `Data Access` the
   scopes that Google's tool reference lists for the agreed servers and the
   tools the agreement allows. When the agreement includes Chat write
   operations, such as sending messages, also configure the Chat app under `Google Chat API > Manage >
   Configuration` with interactive features off ([Google's Chat app
   step](https://developers.google.com/workspace/guides/configure-mcp-servers#configure-chat-app)).
   This procedure has no command that reads a consent screen back, so their
   part is done when they read the `Branding`, `Audience` and `Data Access` pages back
   to you and they match the agreement.
6. **Have the OAuth client created.** Lead the same person to create a **Web
   application** client in `Google Auth Platform > Clients` with *"Use this
   client for an AI-powered agent"* selected ([Google's client
   settings](https://support.google.com/cloud/answer/15549257)). That setting
   cannot be changed after the client is created, and Google shows the client
   secret once, at creation. The return addresses follow in step 10, so leave
   the authorized redirect URIs empty; if the Console will not save the client
   without one, enter the company's `ingress.url` as a placeholder, to be
   replaced in step 10. Have them give the platform operator the client ID and
   secret through the protected route the company and operator use for
   secrets, never in a conversation or a commit. Their part is done when the
   platform operator holds both values.
7. **Store the client.** The platform operator stores the id and the secret
   at their own terminal as `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` with
   `instrukt secrets --company <company> set <NAME>` (`instrukt secrets set
   -h`), each from redirected stdin or `--from-file`, as
   `company/procedure/onboarding/service-connection` step 7 directs.
8. **Probe each server.** Per `company/procedure/onboarding/service-connection`,
   probe each address from step 1 with `instrukt mcp discover <url> --json`:
   Google's authorization server offers no dynamic client registration, and
   requires a static client with PKCE S256.
9. **Declare each agreed server.** Once the encryption the Goal names is
   confirmed, declare each server with `speaker_login: sign-in`,
   `sign_in.client` whose `id` and `secret` reference the values stored in step
   7 (`${GOOGLE_CLIENT_ID}`, `${GOOGLE_CLIENT_SECRET}`), and `sign_in.scopes` set to that server's scopes from step
   5 plus `offline_access`. A Web application client gets a refresh token only
   when the sign-in asks for offline access, and without one each person is
   asked to sign in again when their access token ends, about every hour
   ([Google's hourly sign-in
   note](https://developers.google.com/workspace/guides/configure-mcp-servers#hourly-sign-in));
   `offline_access` is the way instrukt can ask for it, and it is not a `Data
   Access` scope. This use of `offline_access` comes from Google's guide and is
   not yet proven with instrukt; step 12 proves it. Apply any further
   requirement `discover` reports, run `instrukt mcp check-ingress`, and
   validate the home.

   **Work that runs with nobody asking.** Where the agreement includes such
   work for a service, also declare `sign_in.company_account` with the
   Workspace account the company owner designated for it. It is an account of
   the company's organization used for operations, so that the work depends on
   no colleague's account. The same client, scopes and return address serve
   it. Request its link per
   `company/procedure/onboarding/service-connection` once steps 10 and 11 are
   done, one per server.


10. **Have the return addresses registered.** Run `instrukt mcp clients
    --company <company>`, which gives one return address for each declared
    server. Give the person from step 6 each address and lead them to add all
    of them as authorized redirect URIs on the client, removing any
    placeholder. Their part is done when `Google Auth Platform > Clients`
    shows the client saved with every address.
11. **Have the admin settings set.** Give the client ID from step 6, which is
    not secret, to the company's Google Workspace administrators and lead them
    one action at a time:
    - The administrator with the Service Settings privilege opens `Security >
      Access and data control > API controls > Manage App Access`, chooses
      `Configure new app`, finds the client by its ID (not yet tried for a
      client no one has signed in with; report it if the search does not find
      it), and sets `Access to
      Google data` to **Trusted** for the organizational units whose people
      will use the agent ([Google's API
      controls](https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data)).
    - The administrator with the Security privilege opens `Agents > Agent
      access management > User review for external agents` and sets each
      activity category as the company owner chooses ([Google's admin
      policies](https://developers.google.com/workspace/guides/mcp-elicitation#admin-policies)).
      instrukt cannot show a person Google's approval prompt, so a category
      set to require approval stops the agent there just as **Block** does;
      only **Allow** lets it act. Tell the company owner this before they
      choose. Google's defaults require approval for internal collaboration,
      external collaboration and external data access, and allow internal
      data access, so with the defaults the agent can read what is shared
      inside the company but cannot share or send anything, even to a
      colleague. A person's approval never overrides an admin block.

    Their part is done when both administrators confirm their setting.
12. **Finish record and per-person proof.** Complete validation,
    company-knowledge recording, commit and report through
    `company/procedure/onboarding/service-connection`; for these servers its
    proof step proves nothing by a returned tool list, because Google answers
    a tool list without a sign-in. A person's first request to the company's
    agent for a server signs them in with their Google Workspace account; that request answered
    proves the enabled services, the client's AI-agent setting, the admin
    settings and the scopes for that server. A request from the same person to
    the same server more than an hour after their sign-in, answered without a
    new sign-in, proves offline access (step 9). What each person reaches
    inherits their account's permissions and the company's data governance.

## Outputs

- The company's own Internal OAuth client in its own Cloud project, with every
  declared server's return address registered, or reported open awaiting the
  person whose step is unfinished.
- The enabled MCP services equal to the agreed list, with Model Armor
  screening their traffic.
- Each agreed server declared in the company's `mcp` configuration with
  `speaker_login: sign-in`, `sign_in.client` and `offline_access`, validated
  and listed by `instrukt mcp list`, or waiting on the encryption the Goal
  names.
- The Workspace admin settings confirmed, or reported open awaiting the
  administrator.
- The services recorded in the company's knowledge documents in a separate
  worktree.
- Encryption at rest of stored sign-ins confirmed, or reported as an
  unfinished requirement with steps 9, 10 and 12 waiting for it.

## Recovery

- **A person is blocked or told the app is unverified during sign-in.** An
  Internal app admits accounts of the company's organization only: confirm the
  person signs in with their organization account, that `Audience` is
  **Internal** (step 5), and that the client is **Trusted** (step 11).
- **OAuth authorization fails with a client or redirect error.** Compare the
  addresses `instrukt mcp clients --company <company>` gives with the client's
  authorized redirect URIs (step 10), and their domain with `Authorized
  domains` (step 5). After `ingress.url` changes, or the client's id or secret
  changes, instrukt gives new return addresses: repeat step 10.
- **The client was created without the AI-agent setting.** Google rejects the
  calls with `invalid token` or a 403. The setting cannot be added later:
  repeat steps 6, 7 and 10 with a new client.
- **Google deleted the client.** Google deletes an OAuth client unused for
  six months and warns by email 30 days before
  ([client settings](https://support.google.com/cloud/answer/15549257)):
  repeat steps 6, 7, 10 and 11 with a new client.
- **The client secret is lost.** Google shows it only once: have a new secret
  made with the client's secret rotation, store it (step 7), repeat step 10
  for the new return addresses, and have the old secret disabled once sign-in
  works.
- **A call fails with error `-32021` (`MissingRequiredClientCapability`).** The
  call needs a person's approval, which instrukt cannot ask for. Either the
  tool is outside what `/mcp/v1self` (People's `/mcp/v1`) offers (step 1) or
  an admin category
  requires approval (step 11); the company owner decides whether that
  category becomes **Allow**.
- **A call returns `AdminPolicyBlock`.** An administrator policy blocks the
  action, such as a category set to **Block** in step 11; route it to the
  company owner and the administrator.
- **A call fails with 401 or 403 and `The caller does not have permission`.**
  Google names four causes ([Google's 401 and 403
  causes](https://developers.google.com/workspace/guides/configure-mcp-servers#tool-call-errors)):
  the person's sign-in did not complete, so end it and have them sign in
  again; the token lacks the tool's scopes, so compare the server's
  `sign_in.scopes` with `Data Access` and with the scopes Google's tool
  reference lists for that tool (steps 5 and 9), and have the person sign in
  again after a change; the MCP service or the product API is not enabled in
  the project (step 3), and a 403 whose body lists the server's tools means
  the MCP service; or the client lacks the AI-agent setting (step 6).
- **A person is asked to sign in again about every hour.** The sign-in did not
  ask for offline access or Google issued no refresh token. Confirm
  `offline_access` is in the server's `sign_in.scopes` (step 9). Google issues
  a refresh token only the first time a person grants offline access, so a
  person who signed in before the change removes the company's app under
  their Google Account's third-party connections and signs in again. If it
  persists, report it as an unfinished requirement through the procedure's
  reporting route (`general/policy/onboarding`).
- **Model Armor blocks ordinary work.** Read which filter matched with the
  person who saw it; a filter's confidence level is changed only with the
  company owner's agreement, and screening is never switched off (step 4).
- **Calls are refused for quota.** Google's quota is per project and product
  ([quota tiers](https://developers.google.com/workspace/guides/quota-usage-tiers));
  the company's project owner asks Google for more, and no other company is
  affected.
- **A person signed in with the wrong Google account.** End their sign-in per
  `company/procedure/onboarding/service-connection` (`instrukt mcp sign-out`)
  and have them sign in again with the account matching their canonical
  messaging workspace email.

- **The company's own login ended at Google.** Google can end every sign-in an
  account gave the company's Cloud project at once, for example when its holder
  removes the app from the account. Request the company's link again for each
  server that `instrukt mcp list` for that company shows as needing one.


- **A person can sign in but cannot view or change a file, event or space.**
  Google enforces per-account sharing permissions; route the adjustment to the
  area owner recorded in company knowledge.

<!-- planned:company-mail-arrival-events -->
### Shared-mailbox arrival events and safe PDF access

For push-triggered company procedures that react to incoming shared-mailbox
messages with PDF attachments
(`project/instrukt/spec/feature/company/mail-arrival-events`), keep this setup
separate from per-person MCP sign-in and from `email_responders`:

1. **Dedicated licensed mailbox.** Provision a dedicated licensed Google
   Workspace mailbox (for example `invoices@company.example`) — never a Google
   Group (no Gmail mailbox) and never a personal alias (exposes the person's
   whole mailbox).
2. **Pub/Sub topic and push subscription.** In the company's Google Cloud
   project, create a Pub/Sub topic and grant `roles/pubsub.publisher` to
   `gmail-api-push@system.gserviceaccount.com` (for organizations created after
   3 May 2024, add the domain-restricted sharing org-policy exception for
   `gmail-api-push@system.gserviceaccount.com` first). Create a dedicated push
   service account and an authenticated Push Subscription targeting
   `${ingress.url}/hooks/inbound/company/<company>/<domain>` with OIDC
   authentication enabled, exact endpoint URL as audience, 60-second ack
   deadline, and expiration `never`.
3. **Read-only inbox OAuth grant.** Create or configure a company OAuth client
   requesting only `https://www.googleapis.com/auth/gmail.readonly`, `openid`,
   and `email` with offline access (never send or modify scopes). Store its ID
   and secret in the company's `secrets.env`, declare `webhooks.<domain>`
   (`verify: google-pubsub`, `service_account`) and `inboxes.<key>`
   (`enabled: false`), run `instrukt company mail clients --company <company>`
   to register the redirect URI, and complete `instrukt company mail sign-in
   --company <company> <key>` as the dedicated mailbox account (no personal
   sign-in). The runner completes the sign-in return and stores the login while
   `enabled: false` without registering a Gmail watch or emitting arrival
   events; confirm `signed_in` with `instrukt company mail status --company
   <company>`.
4. **Independent restricted document storage.** Provision the company's
   restricted document storage (for example Google Drive `Management` folder
   under `company/policy/file-storage`) under a **separate** Workspace account
   from the inbox mailbox account so revoking the inbox grant never revokes
   storage access. Verify independently before cutover: (a) an authorized
   person opens the restricted folder with their own login, (b) an unauthorized
   person is refused, and (c) both still hold while the inbox grant is revoked.
5. **Go-live order and readiness gate.** Keep `inboxes.<key>.enabled: false`
   until every business readiness gate (such as approved prices, opening
   inventory, and verified storage) is authorized. At cutover, enable the
   subscribed `procedures.<key>` entry (with `identity: subject` and
   `subscriptions: [company.mail.received]`) first, then commit
   `inboxes.<key>.enabled: true`, run `instrukt company mail sync --company
   <company> <key>`, and confirm `watch_expiration` in `instrukt company mail
   status --company <company>` so the initial watch is active immediately
   without waiting for the next runner cycle. To pause intake without dropping
   events, commit `enabled: false` on the inbox entry rather than the
   procedure; switching `enabled: true` back on triggers catch-up for mail
   arrived during the pause automatically.
6. **Delivery verification and recovery.** Check watch expiry, last push, and
   login standing via `instrukt company mail status --company <company>`. If
   a password change or Google revocation invalidates the inbox token, run
   `instrukt company mail sign-in --company <company> <key>` — once the sign-in
   completes, the held cursor catches up missed mail automatically on the
   reacting computer (explicit `instrukt company mail sync --company <company>
   <key>` remains available for enabled inboxes). For a failed or transiently
   blocked message, re-trigger its procedure with `instrukt company mail retry
   <event-id> --company <company>`.
<!-- /planned:company-mail-arrival-events -->

## See Also

- [company/procedure/onboarding/service-connection](../service-connection.md)
- https://developers.google.com/workspace/guides/configure-mcp-servers
- https://developers.google.com/workspace/guides/mcp-server-tools
- https://developers.google.com/workspace/guides/mcp-elicitation
- https://developers.google.com/workspace/guides/configure-mcp-security
- https://developers.google.com/workspace/workspace-api-user-data-developer-policy
- https://developers.google.com/workspace/guides/quota-usage-tiers
- https://docs.cloud.google.com/mcp/enable-disable-mcp-servers.md.txt
- https://docs.cloud.google.com/service-usage/docs/list-services.md.txt
- https://docs.cloud.google.com/model-armor/configure-floor-settings
- https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data
- https://support.google.com/cloud/answer/13461325
- https://support.google.com/cloud/answer/13464323
- https://support.google.com/cloud/answer/13465431
- https://support.google.com/cloud/answer/15549049
- https://support.google.com/cloud/answer/15549257
