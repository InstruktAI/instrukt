---
source_sha256: b47131ef9df5d8a3e469ac388301c43480d821158c15efc3c827b3b46f604bb9
model: gemini-4-neon
---
- Required reads = [company/procedure/onboarding/services/overview](overview.md).
- goal = Google Drive over MCP via `company/procedure/onboarding/service-connection`, each person own Google Workspace account matching canonical messaging email, `speaker_login: sign-in`.
- preconditions = service-connection preconditions (platform operator | verified company administrator DM), each user matching Workspace account, reachable Workspace admin for one-time approval.
## Steps
1. MUST follow `company/procedure/onboarding/service-connection` to resolve remote Streamable HTTP MCP URL, probe `instrukt mcp discover`, attach/register host OAuth client; guide platform operator creating/updating client in `Google Auth Platform > Clients` one action at a time to register shared return address from `instrukt mcp clients` and enable "Use this client for an AI-powered agent" per https://developers.google.com/workspace/drive/api/guides/configure-mcp-server (owns APIs, consent scopes, AI-agent requirement); done when saved with address and setting enabled.
2. MUST give Workspace admin non-secret OAuth Client ID from `instrukt mcp list` | `instrukt mcp clients`; guide one action at a time to mark Trusted in `Security > Access and data control > API controls` (App access control), per https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data; done when Admin Console lists Trusted.
3. MUST complete ingress, `speaker_login: sign-in` declaration, validation, company knowledge incl. document mapping conventions, per-person proof via `company/procedure/onboarding/service-connection`; visibility/write inherit account permissions/data governance per Drive guide.
- outputs = company `mcp` declaration with `speaker_login: sign-in` referencing verified host `client_ref`, validated/listed by `instrukt mcp list`; Trusted approval completed or reported open awaiting admin; usage recorded in company knowledge separate worktree.
## Recovery
- unverified-app/admin-blocked screen -> Client ID not Trusted; repeat step 2 with non-secret ID from `instrukt mcp clients`, retry sign-in.
- client/redirect error -> verify shared return address matches authorized redirect URI in `Google Auth Platform > Clients` and AI-agent setting enabled.
- wrong account -> end sign-in per `company/procedure/onboarding/service-connection` (`instrukt mcp sign-out`), re-sign-in matching canonical messaging email.
- signed in but folder unavailable -> route sharing adjustment to area owner recorded in company knowledge (per-account file/folder permissions).
