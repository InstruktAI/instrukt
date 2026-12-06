//! Shared deterministic Markdown renderer for the computed Company Capabilities
//! section (`project/instrukt/spec/feature/publication/company-plugin`, Company
//! Capabilities projection), shared by company root `AGENTS.md` and CI-published
//! `SKILL.md`.
//!
//! Wraps handles, service identifiers/endpoints, and email addresses in adaptive
//! inline code spans and collapses line breaks in free-text fields so rendered
//! output stays deterministic, single-line per bullet, and free of accidental
//! `@`-import interpretation.

use crate::config::CompanyCapabilities;

/// Renders `capabilities` as a `## Company Capabilities` Markdown section, or
/// `None` when all three capability groups are empty.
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

    if !capabilities.people.is_empty() {
        let mut lines = vec!["### Company People".to_owned(), String::new()];
        for person in &capabilities.people {
            let name = collapse_line(&person.name);
            let email = inline_code(&person.email);
            lines.push(format!("- {name} — {email}"));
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
    use crate::config::{ConnectorAdmit, ProjectedConnector, ProjectedPerson, ProjectedService};
    use crate::ids::{ProjectSlug, RoleName};

    #[test]
    fn empty_capabilities_renders_none() {
        assert_eq!(render(&CompanyCapabilities::default()), None);
    }

    #[test]
    fn renders_ordered_subsections_omits_empty_groups_and_fences_handles_and_emails() {
        let caps = CompanyCapabilities {
            connectors: vec![
                ProjectedConnector {
                    key: "agent".to_owned(),
                    handle: "@agent".to_owned(),
                    kind: "slack".to_owned(),
                    purpose: Some("General\nteam support".to_owned()),
                    role: RoleName::parse("company-agent").unwrap(),
                    admit: ConnectorAdmit::Members,
                },
                ProjectedConnector {
                    key: "coder".to_owned(),
                    handle: "`@coder`".to_owned(),
                    kind: "slack".to_owned(),
                    purpose: None,
                    role: RoleName::parse("company-agent").unwrap(),
                    admit: ConnectorAdmit::AdminsOnly,
                },
            ],
            services: Vec::new(),
            people: vec![ProjectedPerson {
                key: ProjectSlug::parse("alex").unwrap(),
                name: "Alex\r\nRivera".to_owned(),
                email: "alex@acme.test".to_owned(),
            }],
        };

        let rendered = render(&caps).expect("non-empty capabilities render");
        assert!(rendered.contains("## Company Capabilities"));
        assert!(rendered.contains("### Live Agents and Channels"));
        assert!(!rendered.contains("### Connected Services"));
        assert!(rendered.contains("### Company People"));
        assert!(rendered.contains(
            "- `@agent` (`slack`, role `company-agent`, admit `members`) — General team support"
        ));
        assert!(
            rendered
                .contains("- `` `@coder` `` (`slack`, role `company-agent`, admit `admins_only`)")
        );
        assert!(rendered.contains("- Alex Rivera — `alex@acme.test`"));
        assert!(
            crate::docs::visible_references(&rendered).is_empty(),
            "rendered capabilities must never produce visible @ references: {rendered}"
        );
    }

    #[test]
    fn renders_connected_services_with_url_and_description() {
        let caps = CompanyCapabilities {
            connectors: Vec::new(),
            services: vec![ProjectedService {
                name: ProjectSlug::parse("erp").unwrap(),
                url: "https://erp.acme.test/mcp".to_owned(),
                description: "ERPNext\nrecords".to_owned(),
            }],
            people: Vec::new(),
        };
        let rendered = render(&caps).unwrap();
        assert!(!rendered.contains("### Live Agents and Channels"));
        assert!(rendered.contains("### Connected Services"));
        assert!(!rendered.contains("### Company People"));
        assert!(rendered.contains("- `erp` (`https://erp.acme.test/mcp`) — ERPNext records"));
    }
}
