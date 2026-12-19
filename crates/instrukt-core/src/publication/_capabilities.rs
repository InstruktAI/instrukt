//! Shared deterministic Markdown renderer for the computed Company Capabilities
//! section (`project/instrukt/spec/feature/publication/company-plugin`, Company
//! Capabilities projection), shared by company root `AGENTS.md` and CI-published
//! `SKILL.md`.
//!
//! Wraps handles and service identifiers/endpoints in adaptive inline code spans
//! and collapses line breaks in free-text fields so rendered output stays
//! deterministic, single-line per bullet, and free of accidental `@`-import
//! interpretation.

use crate::config::CompanyCapabilities;

/// Renders `capabilities` as a `## Company Capabilities` Markdown section, or
/// `None` when both capability groups (`Live Agents and Channels`, `Connected
/// Services`) are empty.
pub(super) fn render(capabilities: &CompanyCapabilities) -> Option<String> {
    if capabilities.is_empty() {
        return None;
    }
    let mut blocks = vec!["## Company Capabilities".to_owned()];

    if !capabilities.connectors.is_empty() {
        let mut lines = vec!["### Live Agents and Channels".to_owned(), String::new()];
        for connector in &capabilities.connectors {
            let handle = inline_code(&connector.handle);
            let kind = inline_code(&connector.kind);
            let role = inline_code(connector.role.as_str());
            let admit = inline_code(connector.admit.as_str());
            let line = match connector.purpose.as_deref().map(collapse_line) {
                Some(purpose) if !purpose.is_empty() => {
                    format!("- {handle} ({kind}, role {role}, admit {admit}) — {purpose}")
                }
                _ => format!("- {handle} ({kind}, role {role}, admit {admit})"),
            };
            lines.push(line);
        }
        blocks.push(lines.join("\n"));
    }

    if !capabilities.services.is_empty() {
        let mut lines = vec!["### Connected Services".to_owned(), String::new()];
        for service in &capabilities.services {
            let name = inline_code(service.name.as_str());
            let url = inline_code(&service.url);
            let description = collapse_line(&service.description);
            let line = if description.is_empty() {
                format!("- {name} ({url})")
            } else {
                format!("- {name} ({url}) — {description}")
            };
            lines.push(line);
        }
        blocks.push(lines.join("\n"));
    }

    if !capabilities.scheduled_procedures.is_empty() {
        let mut lines = vec!["### Scheduled Procedures".to_owned(), String::new()];
        if let Some(timezone) = &capabilities.timezone {
            lines.push(format!("Timezone: {}", inline_code(timezone)));
            lines.push(String::new());
        }
        for entry in &capabilities.scheduled_procedures {
            let key = inline_code(entry.key.as_str());
            let procedure = inline_code(entry.procedure.as_str());
            let schedule = inline_code(&entry.schedule);
            let catch_up = inline_code(entry.catch_up.as_str());
            let status = if entry.enabled { "enabled" } else { "paused" };
            lines.push(format!(
                "- {key} — {procedure} ({schedule}, catch_up {catch_up}, {status})"
            ));
        }
        blocks.push(lines.join("\n"));
    }

    Some(blocks.join("\n\n"))
}

/// Wraps `value` in a Markdown inline code span whose fence is strictly longer
/// than any backtick run inside `value`, space-padding when the content begins
/// or ends with a backtick or space.
fn inline_code(value: &str) -> String {
    let cleaned = collapse_line(value);
    let mut longest = 0usize;
    let mut run = 0usize;
    for byte in cleaned.bytes() {
        if byte == b'`' {
            run += 1;
            if run > longest {
                longest = run;
            }
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(longest + 1);
    if cleaned.starts_with('`')
        || cleaned.ends_with('`')
        || cleaned.starts_with(' ')
        || cleaned.ends_with(' ')
    {
        format!("{fence} {cleaned} {fence}")
    } else {
        format!("{fence}{cleaned}{fence}")
    }
}

/// Collapses CR/LF line breaks into single spaces so bullet items stay single-line.
fn collapse_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConnectorAdmit, ProjectedConnector, ProjectedService};
    use crate::ids::{ProjectSlug, RoleName};

    #[test]
    fn empty_capabilities_renders_none() {
        assert_eq!(render(&CompanyCapabilities::default()), None);
    }

    #[test]
    fn renders_ordered_subsections_omits_empty_groups_and_fences_handles() {
        let caps = CompanyCapabilities {
            timezone: None,
            connectors: vec![
                ProjectedConnector {
                    key: "agent".to_owned(),
                    handle: "@office".to_owned(),
                    kind: "slack".to_owned(),
                    purpose: Some("General\nteam support".to_owned()),
                    role: RoleName::parse("company-agent").unwrap(),
                    admit: ConnectorAdmit::Members,
                },
                ProjectedConnector {
                    key: "tech".to_owned(),
                    handle: "`@tech`".to_owned(),
                    kind: "slack".to_owned(),
                    purpose: None,
                    role: RoleName::parse("company-agent").unwrap(),
                    admit: ConnectorAdmit::AdminsOnly,
                },
            ],
            services: Vec::new(),
            scheduled_procedures: Vec::new(),
        };

        let rendered = render(&caps).expect("non-empty capabilities render");
        insta::assert_snapshot!(rendered, @r"
        ## Company Capabilities

        ### Live Agents and Channels

        - `@office` (`slack`, role `company-agent`, admit `members`) — General team support
        - `` `@tech` `` (`slack`, role `company-agent`, admit `admins_only`)
        ");
        assert!(
            crate::docs::visible_references(&rendered).is_empty(),
            "rendered capabilities must never produce visible @ references: {rendered}"
        );
    }

    #[test]
    fn renders_connected_services_with_url_and_description() {
        let caps = CompanyCapabilities {
            timezone: None,
            connectors: Vec::new(),
            services: vec![ProjectedService {
                name: ProjectSlug::parse("erp").unwrap(),
                url: "https://erp.acme.test/mcp".to_owned(),
                description: "ERPNext\nrecords".to_owned(),
            }],
            scheduled_procedures: Vec::new(),
        };
        let rendered = render(&caps).unwrap();
        insta::assert_snapshot!(rendered, @r"
        ## Company Capabilities

        ### Connected Services

        - `erp` (`https://erp.acme.test/mcp`) — ERPNext records
        ");
    }

    #[test]
    fn renders_scheduled_procedures_with_timezone_and_status() {
        let caps = CompanyCapabilities {
            timezone: Some("Europe/Lisbon".to_owned()),
            connectors: Vec::new(),
            services: Vec::new(),
            scheduled_procedures: vec![
                crate::config::ProjectedScheduledProcedure {
                    key: ProjectSlug::parse("overdue").unwrap(),
                    procedure: crate::ids::SnippetId::parse("erpnext/procedure/overdue-digest")
                        .unwrap(),
                    schedule: "0 9 * * 1".to_owned(),
                    catch_up: crate::cron::CatchUp::Once,
                    enabled: true,
                },
                crate::config::ProjectedScheduledProcedure {
                    key: ProjectSlug::parse("timesheet").unwrap(),
                    procedure: crate::ids::SnippetId::parse(
                        "project/company-acme/procedure/timesheet-nudge",
                    )
                    .unwrap(),
                    schedule: "0 14 * * 5".to_owned(),
                    catch_up: crate::cron::CatchUp::Skip,
                    enabled: false,
                },
            ],
        };
        let rendered = render(&caps).unwrap();
        insta::assert_snapshot!(rendered, @r"
        ## Company Capabilities

        ### Scheduled Procedures

        Timezone: `Europe/Lisbon`

        - `overdue` — `erpnext/procedure/overdue-digest` (`0 9 * * 1`, catch_up `once`, enabled)
        - `timesheet` — `project/company-acme/procedure/timesheet-nudge` (`0 14 * * 5`, catch_up `skip`, paused)
        ");
    }
}
