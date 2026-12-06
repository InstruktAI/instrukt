---
source_sha256: 46d0705497bbcad75b922c13c4a431da38573b55d28520f8d59b353e4fb6fda9
model: gemini-4-neon
---
- Required reads = [general/procedure/company/onboarding/services/overview](overview.md).
- goal = Google Drive over MCP via `general/procedure/company/onboarding/service-connection`, each person own Google Workspace account matching canonical messaging email, `speaker_login: sign-in`.
- preconditions = service-connection preconditions (platform operator | verified company administrator DM), each user matching Workspace account, reachable Workspace admin for one-time approval.
## Steps
1. MUST follow `general/procedure/company/onboarding/service-connection` to resolve remote Streamable HTTP MCP URL, probe `instrukt mcp discover`, attach/register host OAuth client; guide platform operator creating/updating client in `Google Auth Platform > Clients` one action at a time to register shared return address from `instrukt mcp clients` and enable "Use this client for an AI-powered agent" per https://developers.google.com/workspace/drive/api/guides/configure-mcp-server (owns APIs, consent scopes, AI-agent requirement); done when saved with address and setting enabled.
2. MUST give Workspace admin non-secret OAuth Client ID from `instrukt mcp list` | `instrukt mcp clients`; guide one action at a time to mark Trusted in `Security > Access and data control > API controls` (App access control), per https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data; done when Admin Console lists Trusted.
3. MUST complete ingress, `speaker_login: sign-in` declaration, validation, company knowledge incl. document mapping conventions, per-person proof via `general/procedure/company/onboarding/service-connection`; visibility/write inherit account permissions/data governance per Drive guide.
- outputs = company `mcp` declaration with `speaker_login: sign-in` referencing verified host `client_ref`, validated/listed by `instrukt mcp list`; Trusted approval completed or reported open awaiting admin; usage recorded in company knowledge separate worktree.
## Recovery
- unverified-app/admin-blocked screen -> Client ID not Trusted; repeat step 2 with non-secret ID from `instrukt mcp clients`, retry sign-in.
- client/redirect error -> verify shared return address matches authorized redirect URI in `Google Auth Platform > Clients` and AI-agent setting enabled.
- wrong account -> end sign-in per `general/procedure/company/onboarding/service-connection` (`instrukt mcp sign-out`), re-sign-in matching canonical messaging email.
- signed in but folder unavailable -> route sharing adjustment to area owner recorded in company knowledge (per-account file/folder permissions).
