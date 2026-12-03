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

1. **Apply the Google Auth Platform AI-agent setting during client
   registration.** Follow
   `general/procedure/company-onboarding/service-connection` to resolve Google
   Drive's remote Streamable HTTP MCP URL, probe it with `instrukt mcp discover`,
   and attach or register the host OAuth client. When the platform operator
   creates or updates the Google OAuth client in `Google Auth Platform >
   Clients`, lead them one action at a time to register the host's shared return
   address from `instrukt mcp clients` and enable *"Use this client for an
   AI-powered agent"* per [Google's Drive MCP configuration
   guide](https://developers.google.com/workspace/drive/api/guides/configure-mcp-server)
   (which owns the required Google Cloud APIs, consent-screen scopes, and
   AI-agent client requirement). Their part is done when Google Auth Platform
   shows the client saved with the return address and AI-agent setting enabled.
2. **Complete one-time Google Workspace Admin Console trust approval.** Give the
   company's Google Workspace administrator the non-secret Google OAuth Client
   ID (from `instrukt mcp list` or `instrukt mcp clients`) and lead them one
   action at a time to mark that Client ID as **Trusted** under
   `Security > Access and data control > API controls` (`App access control`)
   per [Google Workspace's App access control
   guide](https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data).
   Their part is done when Admin Console lists the Client ID as **Trusted**.
3. **Finish declaration, company knowledge, and per-person proof.** Complete
   ingress checks, `speaker_login: sign-in` declaration, validation,
   company-knowledge recording (including any company document-mapping
   conventions), and proof through
   `general/procedure/company-onboarding/service-connection`. Each person's
   Drive visibility and write access inherit their Google Workspace account's
   permissions and data governance controls ([Google's Drive MCP configuration
   guide](https://developers.google.com/workspace/drive/api/guides/configure-mcp-server)).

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
  sign-in.** The Google OAuth Client ID is not yet marked **Trusted** in the
  company's Google Workspace Admin Console ([Google Workspace App access
  control](https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data)):
  repeat step 2 with the non-secret Client ID from `instrukt mcp clients` and
  have the person retry sign-in.
- **OAuth authorization fails with a client or redirect error.** Verify that the
  host client's shared return address from `instrukt mcp clients` matches the
  authorized redirect URI in `Google Auth Platform > Clients` and that *"Use
  this client for an AI-powered agent"* is enabled on that client ([Google's
  Drive MCP configuration
  guide](https://developers.google.com/workspace/drive/api/guides/configure-mcp-server)).
- **A person signed in with the wrong Google account.** End their sign-in per
  `general/procedure/company-onboarding/service-connection`
  (`instrukt mcp sign-out`) and have them sign in again with the Google
  Workspace account matching their canonical messaging workspace email.
- **A person can sign in but cannot view or write a folder.** Google Drive
  enforces per-account folder and file sharing permissions; route the sharing
  adjustment to the area owner recorded in company knowledge.

## See Also

- [general/procedure/company-onboarding/overview](../overview.md)
- [general/procedure/company-onboarding/service-connection](../service-connection.md)
- https://developers.google.com/workspace/drive/api/guides/configure-mcp-server
- https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data
