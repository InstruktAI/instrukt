//! Microsoft Entra directory reads via Microsoft Graph: user lookup, security
//! group validation, transitive `checkMemberGroups` batches, active directory
//! role assignments, and group member/owner paging.

use serde::Deserialize;
use serde_json::json;
use url::Url;

use crate::_auth::BotCredentials;
use crate::_graph::{GRAPH_BASE_URL, GraphClient, GraphPage, RawGraphList};
use crate::_http::{
    ProtocolError, RequestKind, encode_segment, validate_graph_next_link, validate_id,
};

/// Microsoft Graph maximum group IDs per `checkMemberGroups` request.
pub const MAX_CHECK_MEMBER_GROUPS_BATCH: usize = 20;

/// Entra user facts returned by `GET /v1.0/users/{id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryUser {
    pub id: String,
    pub user_type: Option<String>,
    pub account_enabled: Option<bool>,
    pub display_name: Option<String>,
    pub mail: Option<String>,
}

/// Entra group facts returned by `GET /v1.0/groups/{id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryGroup {
    pub id: String,
    pub display_name: Option<String>,
    pub security_enabled: Option<bool>,
}

/// Active Entra directory role assignment returned by
/// `GET /v1.0/roleManagement/directory/roleAssignments`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleAssignment {
    pub id: String,
    pub principal_id: String,
    pub role_definition_id: String,
    pub directory_scope_id: String,
}

/// Typed Microsoft Graph directory object type (`@odata.type`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectoryObjectType {
    User,
    Group,
    Other(String),
}

impl DirectoryObjectType {
    fn from_wire(raw: String) -> Self {
        if raw.eq_ignore_ascii_case("#microsoft.graph.user") {
            Self::User
        } else if raw.eq_ignore_ascii_case("#microsoft.graph.group") {
            Self::Group
        } else {
            Self::Other(raw)
        }
    }
}

/// Member or owner reference returned from Entra group membership listings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryMemberRef {
    pub id: String,
    pub object_type: Option<DirectoryObjectType>,
    pub user_type: Option<String>,
}

#[derive(Deserialize)]
struct RawUser {
    id: Option<String>,
    #[serde(rename = "userType")]
    user_type: Option<String>,
    #[serde(rename = "accountEnabled")]
    account_enabled: Option<bool>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    mail: Option<String>,
}

#[derive(Deserialize)]
struct RawGroup {
    id: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "securityEnabled")]
    security_enabled: Option<bool>,
}

#[derive(Deserialize)]
struct RawCheckMemberGroups {
    #[serde(default)]
    value: Vec<String>,
}

#[derive(Deserialize)]
struct RawRoleAssignment {
    id: Option<String>,
    #[serde(rename = "principalId")]
    principal_id: Option<String>,
    #[serde(rename = "roleDefinitionId")]
    role_definition_id: Option<String>,
    #[serde(rename = "directoryScopeId")]
    directory_scope_id: Option<String>,
}

#[derive(Deserialize)]
struct RawMemberRef {
    id: Option<String>,
    #[serde(rename = "@odata.type")]
    odata_type: Option<String>,
    #[serde(rename = "userType")]
    user_type: Option<String>,
}

impl GraphClient {
    /// Look up one Entra user by exact object ID (`Ok(None)` on HTTP 404).
    pub async fn get_directory_user(
        &self,
        creds: &BotCredentials,
        user_id: &str,
    ) -> Result<Option<DirectoryUser>, ProtocolError> {
        let uid = encode_segment(validate_id(user_id, "user id")?)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/users/{uid}?$select=id,userType,accountEnabled,displayName,mail"
        ))
        .map_err(|_| ProtocolError::InvalidInput("user lookup URL"))?;
        let Some(raw) = self
            .get_json_optional::<RawUser>(creds, RequestKind::GraphDirectoryUser, url)
            .await?
        else {
            return Ok(None);
        };
        parse_user(raw).map(Some).ok_or(ProtocolError::Decode {
            operation: RequestKind::GraphDirectoryUser.as_str(),
        })
    }

    /// List one page of the tenant's enabled member accounts
    /// (`GET /v1.0/users`).
    pub async fn list_member_users_page(
        &self,
        creds: &BotCredentials,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryUser>, ProtocolError> {
        self.list_users_page(
            creds,
            "accountEnabled eq true and userType eq 'Member'",
            next_link,
        )
        .await
    }

    /// The accounts whose primary mail address is `mail`, guests and disabled
    /// accounts included. Follows bounded continuation pages so email uniqueness
    /// is never inferred from a truncated page.
    pub async fn find_users_by_mail(
        &self,
        creds: &BotCredentials,
        mail: &str,
    ) -> Result<Vec<DirectoryUser>, ProtocolError> {
        let filter = format!("mail eq '{}'", mail.replace('\'', "''"));
        let mut items = Vec::new();
        let mut next_link: Option<String> = None;
        for _ in 0..crate::_http::MAX_CONTINUATION_PAGES {
            let page = self
                .list_users_page(creds, &filter, next_link.as_deref())
                .await?;
            items.extend(page.items);
            next_link = page.next_link;
            if next_link.is_none() {
                return Ok(items);
            }
        }
        Err(ProtocolError::Decode {
            operation: RequestKind::GraphDirectoryUsers.as_str(),
        })
    }

    async fn list_users_page(
        &self,
        creds: &BotCredentials,
        filter: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryUser>, ProtocolError> {
        let expected_prefix = "/v1.0/users";
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, expected_prefix)?,
            None => {
                let mut url = Url::parse(&format!("{GRAPH_BASE_URL}/users"))
                    .map_err(|_| ProtocolError::InvalidInput("users URL"))?;
                url.query_pairs_mut()
                    .append_pair("$filter", filter)
                    .append_pair("$select", "id,userType,accountEnabled,displayName,mail")
                    .append_pair("$top", "999");
                url
            }
        };
        let raw: RawGraphList<RawUser> = self
            .get_json(creds, RequestKind::GraphDirectoryUsers, url)
            .await?;
        let next_link = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw.value.into_iter().filter_map(parse_user).collect(),
            next_link,
        })
    }

    /// Look up one Entra group by exact object ID (`Ok(None)` on HTTP 404).
    pub async fn get_directory_group(
        &self,
        creds: &BotCredentials,
        group_id: &str,
    ) -> Result<Option<DirectoryGroup>, ProtocolError> {
        let gid = encode_segment(validate_id(group_id, "group id")?)?;
        let url = Url::parse(&format!(
            "{GRAPH_BASE_URL}/groups/{gid}?$select=id,displayName,securityEnabled"
        ))
        .map_err(|_| ProtocolError::InvalidInput("group lookup URL"))?;
        let Some(raw) = self
            .get_json_optional::<RawGroup>(creds, RequestKind::GraphDirectoryGroup, url)
            .await?
        else {
            return Ok(None);
        };
        let id = raw.id.ok_or(ProtocolError::Decode {
            operation: RequestKind::GraphDirectoryGroup.as_str(),
        })?;
        Ok(Some(DirectoryGroup {
            id,
            display_name: raw.display_name,
            security_enabled: raw.security_enabled,
        }))
    }

    /// Check transitive membership of `user_id` across up to
    /// [`MAX_CHECK_MEMBER_GROUPS_BATCH`] security group IDs in one Graph request.
    pub async fn check_member_groups_batch(
        &self,
        creds: &BotCredentials,
        user_id: &str,
        group_ids: &[String],
    ) -> Result<Vec<String>, ProtocolError> {
        if group_ids.is_empty() || group_ids.len() > MAX_CHECK_MEMBER_GROUPS_BATCH {
            return Err(ProtocolError::InvalidInput(
                "checkMemberGroups batch must contain 1..=20 group IDs",
            ));
        }
        let uid = encode_segment(validate_id(user_id, "user id")?)?;
        for gid in group_ids {
            validate_id(gid, "group id")?;
        }
        let url = Url::parse(&format!("{GRAPH_BASE_URL}/users/{uid}/checkMemberGroups"))
            .map_err(|_| ProtocolError::InvalidInput("checkMemberGroups URL"))?;
        let raw: RawCheckMemberGroups = self
            .post_json(
                creds,
                RequestKind::GraphCheckMemberGroups,
                url,
                &json!({ "groupIds": group_ids }),
            )
            .await?;
        Ok(raw.value)
    }

    /// List one page of active Entra directory role assignments filtered by
    /// `role_definition_id` and `directory_scope_id`.
    pub async fn list_role_assignments_page(
        &self,
        creds: &BotCredentials,
        role_definition_id: &str,
        directory_scope_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<RoleAssignment>, ProtocolError> {
        let expected_prefix = "/v1.0/roleManagement/directory/roleAssignments";
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, expected_prefix)?,
            None => {
                let role_id = validate_id(role_definition_id, "roleDefinitionId")?;
                let scope = validate_directory_scope(directory_scope_id)?;
                let mut url = Url::parse(&format!(
                    "{GRAPH_BASE_URL}/roleManagement/directory/roleAssignments"
                ))
                .map_err(|_| ProtocolError::InvalidInput("roleAssignments URL"))?;
                let filter =
                    format!("roleDefinitionId eq '{role_id}' and directoryScopeId eq '{scope}'");
                url.query_pairs_mut()
                    .append_pair("$filter", &filter)
                    .append_pair(
                        "$select",
                        "id,principalId,roleDefinitionId,directoryScopeId",
                    );
                url
            }
        };
        let raw: RawGraphList<RawRoleAssignment> = self
            .get_json(creds, RequestKind::GraphRoleAssignments, url)
            .await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, expected_prefix).map(|u| u.into()))
            .transpose()?;
        let items = raw
            .value
            .into_iter()
            .filter_map(|r| {
                Some(RoleAssignment {
                    id: r.id?,
                    principal_id: r.principal_id?,
                    role_definition_id: r.role_definition_id?,
                    directory_scope_id: r.directory_scope_id?,
                })
            })
            .collect();
        Ok(GraphPage {
            items,
            next_link: next,
        })
    }

    /// List one page of Entra group members (`GET /v1.0/groups/{id}/members`).
    pub async fn list_group_members_page(
        &self,
        creds: &BotCredentials,
        group_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryMemberRef>, ProtocolError> {
        self.list_group_refs_page(
            creds,
            RequestKind::GraphGroupMembers,
            group_id,
            "members",
            next_link,
        )
        .await
    }

    /// List one page of everyone in an Entra group, members of nested groups
    /// included (`GET /v1.0/groups/{id}/transitiveMembers`).
    pub async fn list_group_transitive_members_page(
        &self,
        creds: &BotCredentials,
        group_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryMemberRef>, ProtocolError> {
        self.list_group_refs_page(
            creds,
            RequestKind::GraphGroupMembers,
            group_id,
            "transitiveMembers",
            next_link,
        )
        .await
    }

    /// List one page of Entra group owners (`GET /v1.0/groups/{id}/owners`).
    pub async fn list_group_owners_page(
        &self,
        creds: &BotCredentials,
        group_id: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryMemberRef>, ProtocolError> {
        self.list_group_refs_page(
            creds,
            RequestKind::GraphGroupOwners,
            group_id,
            "owners",
            next_link,
        )
        .await
    }

    async fn list_group_refs_page(
        &self,
        creds: &BotCredentials,
        kind: RequestKind,
        group_id: &str,
        relation: &str,
        next_link: Option<&str>,
    ) -> Result<GraphPage<DirectoryMemberRef>, ProtocolError> {
        let gid = encode_segment(validate_id(group_id, "group id")?)?;
        let expected_prefix = format!("/v1.0/groups/{gid}/{relation}");
        let url = match next_link {
            Some(link) => validate_graph_next_link(link, &expected_prefix)?,
            None => Url::parse(&format!(
                "{GRAPH_BASE_URL}/groups/{gid}/{relation}?$select=id,userType"
            ))
            .map_err(|_| ProtocolError::InvalidInput("group members URL"))?,
        };
        let raw: RawGraphList<RawMemberRef> = self.get_json(creds, kind, url).await?;
        let next = raw
            .next_link
            .map(|link| validate_graph_next_link(&link, &expected_prefix).map(|u| u.into()))
            .transpose()?;
        Ok(GraphPage {
            items: raw
                .value
                .into_iter()
                .filter_map(|m| {
                    Some(DirectoryMemberRef {
                        id: m.id?,
                        object_type: m.odata_type.map(DirectoryObjectType::from_wire),
                        user_type: m.user_type,
                    })
                })
                .collect(),
            next_link: next,
        })
    }
}

fn parse_user(raw: RawUser) -> Option<DirectoryUser> {
    Some(DirectoryUser {
        id: raw.id?,
        user_type: raw.user_type,
        account_enabled: raw.account_enabled,
        display_name: raw.display_name,
        mail: raw.mail,
    })
}

fn validate_directory_scope(scope: &str) -> Result<&str, ProtocolError> {
    let trimmed = scope.trim();
    if trimmed == "/" {
        return Ok("/");
    }
    if let Some(rest) = trimmed.strip_prefix('/')
        && !rest.is_empty()
        && !rest.contains(['\'', ' ', '\t', '\r', '\n', '?', '#'])
    {
        return Ok(trimmed);
    }
    Err(ProtocolError::InvalidInput("invalid directoryScopeId"))
}
