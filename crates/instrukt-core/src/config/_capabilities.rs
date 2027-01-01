//! Offline non-secret projection of a committed `company.yaml` for publication
//! (`project/instrukt/spec/feature/publication/company-plugin`, Company
//! Capabilities projection).
//!
//! Reads only the committed bytes supplied by the caller — never `Home`,
//! global `instrukt.yaml`, host `agents.yaml`, or `secrets.env` — and exposes
//! only the whitelisted non-secret capability types so secret references,
//! transport/session internals, OAuth plumbing, credentials, webhooks, and
//! profiles cannot cross the configuration-to-publication boundary.

use std::path::Path;

use serde_yaml_ng::{Mapping, Value};

use super::_company_document::COMPANY_DOCUMENT;
use super::_connectors::ConnectorAdmit;
use super::_layer::validate_company_structure;
use super::_migrate::upcycle;
use super::_schema::LayerKind;
use crate::cron::CatchUp;
use crate::ids::{ProjectSlug, RoleName, SnippetId};

/// One live company agent / channel projected from `connectors.<key>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedConnector {
    pub key: String,
    pub handle: String,
    pub kind: String,
    pub purpose: Option<String>,
    pub role: RoleName,
    pub admit: ConnectorAdmit,
}

/// One connected company service projected from `mcp.<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedService {
    pub name: ProjectSlug,
    pub url: String,
    pub description: String,
}

/// One configured company procedure projected from `procedures.<key>`
/// (omitting internal `role` overrides and runtime plumbing).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedCompanyProcedure {
    pub key: ProjectSlug,
    pub procedure: SnippetId,
    pub schedule: Option<String>,
    pub catch_up: Option<CatchUp>,
    pub subscriptions: Vec<String>,
    pub enabled: bool,
}

/// Strictly non-secret capability projection of a committed `company.yaml`,
/// with every group deterministically sorted by key/name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanyCapabilities {
    pub timezone: Option<String>,
    pub connectors: Vec<ProjectedConnector>,
    pub services: Vec<ProjectedService>,
    pub procedures: Vec<ProjectedCompanyProcedure>,
}

impl CompanyCapabilities {
    /// Whether all projected capability groups are empty.
    pub fn is_empty(&self) -> bool {
        self.connectors.is_empty() && self.services.is_empty() && self.procedures.is_empty()
    }
}

/// Why committed `company.yaml` bytes cannot be projected into capabilities.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompanyCapabilitiesFinding {
    #[error("missing; every company repository commits a valid `{COMPANY_DOCUMENT}`")]
    Absent,
    #[error("not valid UTF-8: {0}")]
    NotUtf8(String),
    #[error("not valid YAML: {0}")]
    InvalidYaml(String),
    #[error("expected a YAML mapping")]
    NotAMapping,
    #[error("`schema_version` is missing or not a positive integer")]
    UnknownSchema,
    #[error(
        "has schema_version {found}, newer than this instrukt supports ({current}); upgrade with `{}`",
        crate::INSTALLER_COMMAND
    )]
    NewerSchema { found: u64, current: u64 },
    #[error(
        "has schema_version {found}, older than the {baseline} this instrukt can bring forward"
    )]
    UnsupportedSchema { found: u64, baseline: u64 },
    #[error("{0}")]
    Invalid(String),
}

/// Decodes committed `company.yaml` `document` bytes offline without reading
/// any local machine configuration, `agents.yaml`, or `secrets.env`, and
/// projects only the authorized non-secret capability fields.
///
/// Fails closed on absent bytes, non-UTF-8 or invalid YAML, unsupported or
/// newer `schema_version`, schema findings (including missing connector
/// `handle`), company identity mismatch against `expected_company`, or
/// structurally invalid `profiles`.
pub fn committed_company_capabilities(
    document: Option<&[u8]>,
    expected_company: Option<&ProjectSlug>,
) -> Result<CompanyCapabilities, CompanyCapabilitiesFinding> {
    let bytes = document.ok_or(CompanyCapabilitiesFinding::Absent)?;
    std::str::from_utf8(bytes)
        .map_err(|error| CompanyCapabilitiesFinding::NotUtf8(error.to_string()))?;
    let raw: Value = serde_yaml_ng::from_slice(bytes)
        .map_err(|error| CompanyCapabilitiesFinding::InvalidYaml(error.to_string()))?;
    let raw = match raw {
        Value::Null => Value::Mapping(Mapping::new()),
        Value::Mapping(_) => raw,
        _ => return Err(CompanyCapabilitiesFinding::NotAMapping),
    };

    let current = LayerKind::Company.current_schema_version();
    let baseline = LayerKind::Company.baseline_schema_version();
    let value = match raw.get("schema_version").and_then(Value::as_u64) {
        Some(v) if v == current => raw,
        Some(v) if (1..baseline).contains(&v) => {
            return Err(CompanyCapabilitiesFinding::UnsupportedSchema { found: v, baseline });
        }
        Some(v) if (baseline..current).contains(&v) => upcycle(raw, LayerKind::Company, None),
        Some(v) if v > current => {
            return Err(CompanyCapabilitiesFinding::NewerSchema { found: v, current });
        }
        _ => return Err(CompanyCapabilitiesFinding::UnknownSchema),
    };

    let findings =
        validate_company_structure(Path::new(COMPANY_DOCUMENT), &value, expected_company);
    if !findings.is_empty() {
        let joined = findings
            .into_iter()
            .map(|finding| format!("{}: {}", finding.key, finding.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(CompanyCapabilitiesFinding::Invalid(joined));
    }

    let mut connectors: Vec<ProjectedConnector> =
        super::_company::connectors(value.get("connectors"))
            .map_err(|error| CompanyCapabilitiesFinding::Invalid(error.to_string()))?
            .into_iter()
            .map(|connector| ProjectedConnector {
                key: connector.key,
                handle: connector.handle,
                kind: connector.kind,
                purpose: connector.purpose,
                role: connector.role,
                admit: connector.admit,
            })
            .collect();
    connectors.sort_by(|a, b| a.key.cmp(&b.key));

    let services: Vec<ProjectedService> =
        super::_mcp::servers(value.get("mcp"), LayerKind::Company)
            .map_err(|error| CompanyCapabilitiesFinding::Invalid(error.to_string()))?
            .into_values()
            .map(|server| ProjectedService {
                name: server.name,
                url: server.url,
                description: server.description,
            })
            .collect();

    let timezone = super::_company::timezone(value.get("timezone"))
        .map_err(|error| CompanyCapabilitiesFinding::Invalid(error.to_string()))?;

    let resolved_company = expected_company.cloned().or_else(|| {
        value
            .get("company")
            .and_then(Value::as_str)
            .and_then(|s| ProjectSlug::parse(s).ok())
    });
    let procedures: Vec<ProjectedCompanyProcedure> =
        super::_company::procedures(value.get("procedures"), resolved_company.as_ref())
            .map_err(|error| CompanyCapabilitiesFinding::Invalid(error.to_string()))?
            .into_iter()
            .map(|entry| ProjectedCompanyProcedure {
                key: entry.key,
                procedure: entry.procedure,
                schedule: entry.schedule,
                catch_up: entry.catch_up,
                subscriptions: entry.subscriptions,
                enabled: entry.enabled,
            })
            .collect();

    Ok(CompanyCapabilities {
        timezone,
        connectors,
        services,
        procedures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::COMPANY_SCHEMA_VERSION;

    fn slug(text: &str) -> ProjectSlug {
        ProjectSlug::parse(text).unwrap()
    }

    #[test]
    fn full_document_projects_sorted_non_secret_capabilities_offline() {
        crate::config::_connectors::install_fixture();
        let doc = format!(
            r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
profiles: [some-host-profile]
webhooks:
  erp:
    verify: native
    secret: '${{ERP_WEBHOOK_SECRET}}'
connectors:
  z-tech:
    kind: slack
    handle: '@tech'
    purpose: Engineering and PRs
    role: company-agent
    admit: admins_only
    session_scope: company
    context_messages: 50
    app_token: '${{CODER_APP}}'
    bot_token: '${{CODER_BOT}}'
  a-frontdesk:
    kind: slack
    handle: '@office'
    app_token: '${{AGENT_APP}}'
    bot_token: '${{AGENT_BOT}}'
mcp:
  z-erp:
    url: https://erp.acme.test/mcp
    description: ERP records
    speaker_login: sign-in
    sign_in:
      client_ref: host-client
      scopes: [openid]
  a-crm:
    url: https://crm.acme.test/mcp
    description: Customer accounts
    credential: crm
    login: '${{CRM_TOKEN}}'
members:
  zoe:
    email: zoe@acme.test
    credentials:
      erp: '${{ZOE_ERP}}'
  alex:
    name: Alex Rivera
    email: alex@acme.test
"#
        );

        let caps = committed_company_capabilities(Some(doc.as_bytes()), Some(&slug("acme")))
            .expect("valid committed company.yaml projects offline");
        assert!(!caps.is_empty());
        insta::assert_debug_snapshot!(caps, @r#"
        CompanyCapabilities {
            timezone: None,
            connectors: [
                ProjectedConnector {
                    key: "a-frontdesk",
                    handle: "@office",
                    kind: "slack",
                    purpose: None,
                    role: RoleName(
                        "company-agent",
                    ),
                    admit: Members,
                },
                ProjectedConnector {
                    key: "z-tech",
                    handle: "@tech",
                    kind: "slack",
                    purpose: Some(
                        "Engineering and PRs",
                    ),
                    role: RoleName(
                        "company-agent",
                    ),
                    admit: AdminsOnly,
                },
            ],
            services: [
                ProjectedService {
                    name: ProjectSlug(
                        "a-crm",
                    ),
                    url: "https://crm.acme.test/mcp",
                    description: "Customer accounts",
                },
                ProjectedService {
                    name: ProjectSlug(
                        "z-erp",
                    ),
                    url: "https://erp.acme.test/mcp",
                    description: "ERP records",
                },
            ],
            procedures: [],
        }
        "#);
    }

    #[test]
    fn minimal_v8_and_members_only_v7_project_empty_capabilities() {
        let v8 = format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\n");
        let caps =
            committed_company_capabilities(Some(v8.as_bytes()), Some(&slug("acme"))).unwrap();
        assert!(caps.is_empty());

        let v7 = "schema_version: 7\ncompany: acme\nmembers:\n  sam:\n    email: sam@acme.test\n";
        let caps =
            committed_company_capabilities(Some(v7.as_bytes()), Some(&slug("acme"))).unwrap();
        assert!(caps.is_empty());
        insta::assert_debug_snapshot!(caps, @r#"
        CompanyCapabilities {
            timezone: None,
            connectors: [],
            services: [],
            procedures: [],
        }
        "#);
    }

    #[test]
    fn fails_closed_on_absent_malformed_mismatched_invalid_profiles_and_v7_missing_handle() {
        crate::config::_connectors::install_fixture();
        assert_eq!(
            committed_company_capabilities(None, Some(&slug("acme"))),
            Err(CompanyCapabilitiesFinding::Absent)
        );
        assert!(matches!(
            committed_company_capabilities(Some(&[0xff, 0xfe]), Some(&slug("acme"))),
            Err(CompanyCapabilitiesFinding::NotUtf8(_))
        ));
        assert!(matches!(
            committed_company_capabilities(Some(b"schema_version: [\n"), Some(&slug("acme"))),
            Err(CompanyCapabilitiesFinding::InvalidYaml(_))
        ));
        assert_eq!(
            committed_company_capabilities(Some(b"- a\n"), Some(&slug("acme"))),
            Err(CompanyCapabilitiesFinding::NotAMapping)
        );
        assert_eq!(
            committed_company_capabilities(Some(b"company: acme\n"), Some(&slug("acme"))),
            Err(CompanyCapabilitiesFinding::UnknownSchema)
        );
        assert_eq!(
            committed_company_capabilities(
                Some(b"schema_version: 6\ncompany: acme\n"),
                Some(&slug("acme"))
            ),
            Err(CompanyCapabilitiesFinding::UnsupportedSchema {
                found: 6,
                baseline: 7
            })
        );
        assert_eq!(
            committed_company_capabilities(
                Some(
                    format!(
                        "schema_version: {}\ncompany: acme\n",
                        COMPANY_SCHEMA_VERSION + 1
                    )
                    .as_bytes()
                ),
                Some(&slug("acme"))
            ),
            Err(CompanyCapabilitiesFinding::NewerSchema {
                found: COMPANY_SCHEMA_VERSION + 1,
                current: COMPANY_SCHEMA_VERSION
            })
        );
        // Company identity mismatch.
        assert!(matches!(
            committed_company_capabilities(
                Some(
                    format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: other\n")
                        .as_bytes()
                ),
                Some(&slug("acme"))
            ),
            Err(CompanyCapabilitiesFinding::Invalid(_))
        ));
        // Empty profiles list or invalid profile name fails offline structural check.
        assert!(matches!(
            committed_company_capabilities(
                Some(
                    format!(
                        "schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nprofiles: []\n"
                    )
                    .as_bytes()
                ),
                Some(&slug("acme"))
            ),
            Err(CompanyCapabilitiesFinding::Invalid(_))
        ));
        assert!(matches!(
            committed_company_capabilities(
                Some(format!("schema_version: {COMPANY_SCHEMA_VERSION}\ncompany: acme\nprofiles: ['   ']\n").as_bytes()),
                Some(&slug("acme"))
            ),
            Err(CompanyCapabilitiesFinding::Invalid(_))
        ));
        // v7 with connector lacking handle fails closed.
        let v7_connector = "schema_version: 7\ncompany: acme\nconnectors:\n  slack:\n    app_token: '${A}'\n    bot_token: '${B}'\n";
        let Err(CompanyCapabilitiesFinding::Invalid(msg)) =
            committed_company_capabilities(Some(v7_connector.as_bytes()), Some(&slug("acme")))
        else {
            panic!("expected Invalid finding for v7 connector lacking handle");
        };
        insta::assert_snapshot!(msg, @"connectors.slack.handle: missing; the channel handle people address for this connector (for example `@office`)");
    }
}
