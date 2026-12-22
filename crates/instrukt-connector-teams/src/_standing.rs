//! Startup credential/mapping probes (`check_permissions`) and fresh
//! per-question Entra directory standing (`admit`).
//!
//! Security invariants:
//! - Missing required rights in `check_permissions` return a withholding `Err`
//!   (never `PermissionCheck::Degraded`).
//! - `admit` performs fresh Entra lookups on every question and NEVER caches
//!   positive standing across questions.
//! - Only an enabled full tenant `Member` whose exact `id` matches the sender
//!   object ID can be admitted; guests, disabled accounts, and missing users
//!   return `Admission::NotOwn`.
//! - Admin authority requires at least one positive designation (membership in
//!   a configured `securityEnabled` group via transitive `checkMemberGroups`,
//!   or an active directory role assignment at the configured scope — directly
//!   or via proven transitive membership of an assigned group).
//! - One positive designation suffices; a negative (`is_admin: false`) requires
//!   complete evidence across all configured mappings. Any unavailable required
//!   evidence, incomplete page, or lost grant returns `Admission::Undecided`.

use std::collections::HashSet;

use instrukt_connector::{Admission, ConnectorError, DeliveryAdmission, PermissionCheck, Sender};
use teams_protocol::{
    BotCredentials, GraphClient, MAX_CHECK_MEMBER_GROUPS_BATCH, MAX_CONTINUATION_PAGES,
    ProtocolError, SiteReaderCredentials, TokenAudience, TokenProvider, is_guid,
};

use crate::_outside::{
    PageLoopError, collect_bounded_pages, connector_error, take_call_wait, with_wait_scope,
};

/// Validated configuration needed for Teams startup probes and Entra standing.
#[derive(Clone)]
pub(crate) struct StandingConfig {
    pub tenant_id: String,
    pub bot_credentials: BotCredentials,
    pub admin_group_ids: Vec<String>,
    pub admin_role_ids: Vec<String>,
    pub admin_role_scope: String,
    pub site_reader: Option<SiteReaderConfig>,
}

/// Optional SharePoint site-reader configuration for channel file resolution.
#[derive(Clone)]
pub(crate) struct SiteReaderConfig {
    pub credentials: SiteReaderCredentials,
    pub sharepoint_host: String,
    pub allowed_site_ids: Vec<String>,
}

/// Exercise bot credentials, Graph credentials, optional SharePoint site-reader
/// credentials, and all configured admin mappings. Any missing grant or invalid
/// mapping returns a withholding `Err(ConnectorError)` (never `Degraded`).
pub(crate) async fn check_permissions(
    cfg: &StandingConfig,
    tokens: &TokenProvider,
    graph: &GraphClient,
) -> Result<PermissionCheck, ConnectorError> {
    with_wait_scope(async move {
        let _bot_token = tokens
            .bot_token(&cfg.bot_credentials, TokenAudience::BotFramework)
            .await
            .map_err(connector_error)?;

        let _graph_token = tokens
            .bot_token(&cfg.bot_credentials, TokenAudience::Graph)
            .await
            .map_err(connector_error)?;

        if let Some(reader) = &cfg.site_reader {
            if reader.allowed_site_ids.is_empty() {
                return Err(ConnectorError::new(
                    "SharePoint site reader configuration requires at least one pinned `allowed_site_ids` entry",
                ));
            }
            let _sp_token = tokens
                .sharepoint_token(&reader.credentials, &reader.sharepoint_host)
                .await
                .map_err(connector_error)?;
        }

        for group_id in &cfg.admin_group_ids {
            let group = graph
                .get_directory_group(&cfg.bot_credentials, group_id)
                .await
                .map_err(connector_error)?
                .ok_or_else(|| {
                    ConnectorError::new(format!(
                        "configured admin group `{group_id}` was not found in Entra tenant `{}`",
                        cfg.tenant_id
                    ))
                })?;
            if !group.id.eq_ignore_ascii_case(group_id) || group.security_enabled != Some(true) {
                return Err(ConnectorError::new(format!(
                    "configured admin group `{group_id}` is not a security-enabled Entra group"
                )));
            }
        }

        for role_id in &cfg.admin_role_ids {
            let _ = graph
                .list_role_assignments_page(&cfg.bot_credentials, role_id, &cfg.admin_role_scope, None)
                .await
                .map_err(connector_error)?;
        }

        Ok(PermissionCheck::Ready)
    })
    .await
}

/// Evaluate current tenant membership and administrator standing fresh for
/// `sender_oid`. Never caches positive standing across calls.
pub(crate) async fn admit_sender(
    cfg: &StandingConfig,
    graph: &GraphClient,
    sender_oid: &str,
) -> Admission {
    admit_sender_for_delivery(cfg, graph, sender_oid)
        .await
        .admission
}

/// Evaluate current tenant membership and administrator standing fresh for
/// `sender_oid`, also preserving the unaltered Entra `displayName` (without
/// trimming, email fallback, or GUID fallback) for voice transcript echoes.
pub(crate) async fn admit_sender_for_delivery(
    cfg: &StandingConfig,
    graph: &GraphClient,
    sender_oid: &str,
) -> DeliveryAdmission {
    with_wait_scope(async move {
        let sender_oid = sender_oid.trim();
        if !is_guid(sender_oid) {
            return DeliveryAdmission {
                admission: Admission::NotOwn,
                speaker_display_name: None,
            };
        }

        let user = match graph
            .get_directory_user(&cfg.bot_credentials, sender_oid)
            .await
        {
            Ok(Some(user)) => user,
            Ok(None) => {
                return DeliveryAdmission {
                    admission: Admission::NotOwn,
                    speaker_display_name: None,
                };
            }
            Err(err) => {
                return DeliveryAdmission {
                    admission: undecided(err),
                    speaker_display_name: None,
                };
            }
        };

        if !user.id.eq_ignore_ascii_case(sender_oid) || user.account_enabled != Some(true) {
            return DeliveryAdmission {
                admission: Admission::NotOwn,
                speaker_display_name: None,
            };
        }
        let is_member = user
            .user_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("Member"));
        if !is_member {
            return DeliveryAdmission {
                admission: Admission::NotOwn,
                speaker_display_name: None,
            };
        }

        let email = user
            .mail
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map(str::to_owned);
        let raw_display_name = user
            .display_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .map(str::to_owned);
        let name = raw_display_name
            .as_deref()
            .map(str::trim)
            .map(str::to_owned)
            .or_else(|| email.clone())
            .unwrap_or_else(|| user.id.clone());

        if cfg.admin_group_ids.is_empty() && cfg.admin_role_ids.is_empty() {
            return DeliveryAdmission {
                admission: Admission::Admitted(Sender {
                    name,
                    email,
                    is_admin: false,
                }),
                speaker_display_name: raw_display_name,
            };
        }

        let mut first_unavailable: Option<(String, Option<instrukt_outside::Wait>)> = None;

        if !cfg.admin_group_ids.is_empty() {
            match check_admin_groups(cfg, graph, sender_oid).await {
                MappingOutcome::Admin => {
                    return DeliveryAdmission {
                        admission: Admission::Admitted(Sender {
                            name,
                            email,
                            is_admin: true,
                        }),
                        speaker_display_name: raw_display_name,
                    };
                }
                MappingOutcome::NotAdmin => {}
                MappingOutcome::Unavailable { cause, wait } => {
                    first_unavailable.get_or_insert((cause, wait));
                }
            }
        }

        if !cfg.admin_role_ids.is_empty() {
            match check_admin_roles(cfg, graph, sender_oid).await {
                MappingOutcome::Admin => {
                    return DeliveryAdmission {
                        admission: Admission::Admitted(Sender {
                            name,
                            email,
                            is_admin: true,
                        }),
                        speaker_display_name: raw_display_name,
                    };
                }
                MappingOutcome::NotAdmin => {}
                MappingOutcome::Unavailable { cause, wait } => {
                    first_unavailable.get_or_insert((cause, wait));
                }
            }
        }

        if let Some((cause, wait)) = first_unavailable {
            return DeliveryAdmission {
                admission: Admission::Undecided { cause, wait },
                speaker_display_name: None,
            };
        }

        DeliveryAdmission {
            admission: Admission::Admitted(Sender {
                name,
                email,
                is_admin: false,
            }),
            speaker_display_name: raw_display_name,
        }
    })
    .await
}

enum MappingOutcome {
    Admin,
    NotAdmin,
    Unavailable {
        cause: String,
        wait: Option<instrukt_outside::Wait>,
    },
}

/// Validate each configured admin group as `securityEnabled` and check
/// transitive membership in bounded provider-sized batches.
async fn check_admin_groups(
    cfg: &StandingConfig,
    graph: &GraphClient,
    sender_oid: &str,
) -> MappingOutcome {
    let mut valid_groups = Vec::with_capacity(cfg.admin_group_ids.len());
    for group_id in &cfg.admin_group_ids {
        match graph
            .get_directory_group(&cfg.bot_credentials, group_id)
            .await
        {
            Ok(Some(group)) => {
                if group.id.eq_ignore_ascii_case(group_id) && group.security_enabled == Some(true) {
                    valid_groups.push(group.id);
                }
            }
            Ok(None) => {
                return MappingOutcome::Unavailable {
                    cause: format!("configured admin group `{group_id}` was not found in Entra"),
                    wait: take_call_wait(),
                };
            }
            Err(err) => {
                return MappingOutcome::Unavailable {
                    cause: err.to_string(),
                    wait: take_call_wait(),
                };
            }
        }
    }

    if valid_groups.is_empty() {
        return MappingOutcome::NotAdmin;
    }

    check_group_membership_batches(cfg, graph, sender_oid, &valid_groups).await
}

/// Check active Entra directory role assignments at `cfg.admin_role_scope`
/// (direct user assignment or proven transitive membership of an assigned
/// group). Excludes eligibility schedules, ownership, and consent.
async fn check_admin_roles(
    cfg: &StandingConfig,
    graph: &GraphClient,
    sender_oid: &str,
) -> MappingOutcome {
    let mut assigned_non_self_principals = Vec::new();
    let mut seen_principals = HashSet::new();

    for role_id in &cfg.admin_role_ids {
        let assignments = match collect_bounded_pages(|next| async move {
            let page = graph
                .list_role_assignments_page(
                    &cfg.bot_credentials,
                    role_id,
                    &cfg.admin_role_scope,
                    next.as_deref(),
                )
                .await?;
            Ok::<_, ProtocolError>((page.items, page.next_link))
        })
        .await
        {
            Ok(items) => items,
            Err(PageLoopError::BudgetExceeded) => {
                return MappingOutcome::Unavailable {
                    cause: format!(
                        "active role assignment pagination exceeded {MAX_CONTINUATION_PAGES} pages for role `{role_id}`"
                    ),
                    wait: take_call_wait(),
                };
            }
            Err(PageLoopError::Cycle) => {
                return MappingOutcome::Unavailable {
                    cause: format!(
                        "role assignment continuation cycle detected for role `{role_id}`"
                    ),
                    wait: take_call_wait(),
                };
            }
            Err(PageLoopError::Inner(err)) => {
                return MappingOutcome::Unavailable {
                    cause: err.to_string(),
                    wait: take_call_wait(),
                };
            }
        };

        for assignment in assignments {
            if !assignment.role_definition_id.eq_ignore_ascii_case(role_id)
                || assignment.directory_scope_id != cfg.admin_role_scope
            {
                continue;
            }
            if assignment.principal_id.eq_ignore_ascii_case(sender_oid) {
                return MappingOutcome::Admin;
            }
            let lower = assignment.principal_id.to_ascii_lowercase();
            if is_guid(&assignment.principal_id) && seen_principals.insert(lower) {
                assigned_non_self_principals.push(assignment.principal_id);
            }
        }
    }

    if assigned_non_self_principals.is_empty() {
        return MappingOutcome::NotAdmin;
    }

    check_group_membership_batches(cfg, graph, sender_oid, &assigned_non_self_principals).await
}

async fn check_group_membership_batches(
    cfg: &StandingConfig,
    graph: &GraphClient,
    sender_oid: &str,
    candidate_ids: &[String],
) -> MappingOutcome {
    let expected: HashSet<String> = candidate_ids
        .iter()
        .map(|id| id.to_ascii_lowercase())
        .collect();

    for chunk in candidate_ids.chunks(MAX_CHECK_MEMBER_GROUPS_BATCH) {
        match graph
            .check_member_groups_batch(&cfg.bot_credentials, sender_oid, chunk)
            .await
        {
            Ok(matched) => {
                if matched
                    .iter()
                    .any(|id| expected.contains(&id.to_ascii_lowercase()))
                {
                    return MappingOutcome::Admin;
                }
            }
            Err(err) => {
                return MappingOutcome::Unavailable {
                    cause: err.to_string(),
                    wait: take_call_wait(),
                };
            }
        }
    }
    MappingOutcome::NotAdmin
}

fn undecided(error: ProtocolError) -> Admission {
    Admission::Undecided {
        cause: error.to_string(),
        wait: take_call_wait(),
    }
}
