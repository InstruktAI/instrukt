---
description: Connect Google Drive / Google Workspace for a company over MCP — host OAuth client setup, Workspace Admin Console trusted-app approval, and per-person canonical-email sign-in.
visibility: public
---

# Google Drive Service Onboarding — Procedure

## Required reads

- [general/procedure/company-onboarding/services/overview](overview.md)

## Goal

Connect a company's Google Drive over MCP through
`general/procedure/company-onboarding/service-connection` so every person in the
company reaches Drive under their own Google Workspace account
(`speaker_login: sign-in`), matching the canonical email address their messaging
workspace shows for them.

## Preconditions

- The preconditions of
  `general/procedure/company-onboarding/service-connection` hold (platform
  operator session, or verified company administrator direct message).
- Each person who will use Google Drive through the company's agent holds a
  Google Workspace account under the canonical email address shown in their
  messaging workspace.
- A Google Workspace administrator for the company is reachable for the one-time
  trusted-app approval step.

## Steps

1. **Resolve and probe the remote MCP endpoint.** Find Google Drive's official
   remote Streamable HTTP MCP URL from current vendor documentation (using the
   Official MCP Registry only as a discovery lead,
   `general/principle/grounding`), then run `instrukt mcp discover` against it
   per `general/procedure/company-onboarding/service-connection`.
2. **Attach or register the shared host OAuth client.** Run
   `instrukt mcp clients` to check whether this host already declares a shared
   global `mcp_clients.<name>` entry whose pinned `issuer` matches the
   authorization server reported by `instrukt mcp discover`:
   - **Matching host client exists:** declare the company's Google Drive server
     with `speaker_login: sign-in` and `sign_in.client_ref` naming that host
     client per `general/procedure/company-onboarding/service-connection`.
   - **No matching host client exists (platform operator only):** declare the
     shared host OAuth client once in global `mcp_clients.<name>` (storing its
     secret through `instrukt secrets set`), read its single shared return
     address via `instrukt mcp clients`, and lead the operator one action at a
     time to configure the client in Google Auth Platform — registering that
     return address and enabling *"Use this client for an AI-powered agent"*.
     Their part is done when Google Auth Platform shows the client saved with
     the return address and AI-agent setting enabled. Reference the host client
     from the company's declaration via `sign_in.client_ref`. In a
     company-admin direct message, tell the administrator cleanly that the
     platform operator must register the host Google OAuth client once before
     Google Drive can be attached.
3. **Complete one-time Google Workspace Admin Console trust approval.** Give the
   company's Google Workspace administrator the non-secret Google OAuth Client
   ID (from `instrukt mcp list` or `instrukt mcp clients`) and lead them one
   action at a time to mark that Client ID as **Trusted** in Google Workspace
   Admin Console (`Security > Access and data control > API controls > App
   access control`). Their part is done when Admin Console shows the Client ID
   as Trusted, preventing unverified-app or third-party access policy blocks on
   each person's one-time sign-in.
4. **Record in company knowledge and prove per-person sign-in.** Record Google
   Drive and what the company uses it for (including any company folder or
   document-mapping conventions) in the company's knowledge documents per
   `general/procedure/company-onboarding/service-connection`, keeping endpoint
   URLs, Client IDs, and secrets out of the repository. Verify ingress with
   `instrukt mcp check-ingress`, validate with `instrukt config validate`,
   confirm the declaration with `instrukt mcp list`, and prove access under a
   person's own Google Workspace email login (`speaker_login: sign-in`). Each
   person's Drive visibility and write access follow Google Drive's own sharing
   permissions for their account.

## Outputs

- Google Drive declared in the company's `mcp` configuration with
  `speaker_login: sign-in` referencing the verified host `client_ref`, validated
  and listed by `instrukt mcp list`.
- One-time Google Workspace Admin Console Trusted Client ID approval completed,
  or reported as open awaiting the Workspace administrator.
- Google Drive usage recorded in the company's knowledge documents in a separate
  worktree.

## Recovery

- **People hit an unverified-app or admin-blocked consent screen during
  sign-in.** The Google OAuth Client ID is not yet marked Trusted in the
  company's Google Workspace Admin Console: repeat step 3 with the non-secret
  Client ID from `instrukt mcp clients` and have the person retry sign-in.
- **OAuth authorization fails with a client or redirect error.** Verify that the
  host client's shared return address from `instrukt mcp clients` matches the
  authorized redirect URI in Google Auth Platform and that *"Use this client for
  an AI-powered agent"* is enabled on that client.
- **A person signed in with the wrong Google account.** End their sign-in (via
  sign-out in conversation or `instrukt mcp sign-out` per
  `general/procedure/company-onboarding/service-connection`) and have them sign
  in again with the Google Workspace account matching their canonical messaging
  workspace email.
- **A person can sign in but cannot view or write a folder.** Google Drive
  enforces per-account folder and file sharing permissions; route the sharing
  adjustment to the area owner recorded in company knowledge.

## See Also

- [general/procedure/company-onboarding/overview](../overview.md)
- [general/procedure/company-onboarding/service-connection](../service-connection.md)
