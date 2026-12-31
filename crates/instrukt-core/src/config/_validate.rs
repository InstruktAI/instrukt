//! Validation of one layer document as a whole: its structure, the
//! cross-key rules and its references, judged against the configuration it
//! takes part in.

use std::path::Path;

use serde_yaml_ng::Value;

use super::_effective::effective_value;
use super::_error::{ConfigError, Finding, FindingKind};
use super::_features::{Feature, availability};
use super::_interpolate::{Interpolator, Mode, join, key_text};
use super::_layer::{Layer, read_usable};
use super::_module::Module;
use super::_runtime::{RuntimeDeclaration, resolve_runtime};
use super::_schema::{self, DEFAULT_GITHUB_API_URL, KeyFinding, LayerKind};
use crate::home::Home;

/// The findings of `layer` as stored at `path` with content `value`.
pub(crate) fn findings_for(
    home: &Home,
    layer: &Layer,
    path: &Path,
    value: &Value,
) -> Result<Vec<Finding>, ConfigError> {
    findings_in_scope(home, layer, path, value, true, Given::default())
}

/// What a judgement reads besides the layer itself, given when it was read
/// already: admission judges and admits the same values. What is not given
/// is read from its file.
#[derive(Default, Clone, Copy)]
pub(crate) struct Given<'a> {
    /// The global layer as admitted (`Some(None)`: there is none).
    pub global: Option<Option<&'a Value>>,
    pub agents: Option<&'a super::Agents>,
    /// Each published project's checkout and layer.
    pub projects: Option<&'a [(std::path::PathBuf, Option<Value>)]>,
    /// The judged company's secrets file, read once.
    pub secrets: Option<&'a super::_secrets::SecretSnapshot>,
    /// When true (`Admitted::load`), local conversation-route binding and
    /// secret resolution run once after company admission rather than twice.
    pub admit_routes_separately: bool,
    /// When true (`Admitted::load`), skip checking that `procedures.<key>.procedure`
    /// is currently present in the local publication index so an unpublished or
    /// pending-only procedure records a visible runtime activation failure rather
    /// than refusing admission of the entire company home.
    pub skip_procedure_publication_check: bool,
}

/// [`findings_for`], with what was read already.
pub(crate) fn findings_given(
    home: &Home,
    layer: &Layer,
    path: &Path,
    value: &Value,
    given: Given<'_>,
) -> Result<Vec<Finding>, ConfigError> {
    findings_in_scope(home, layer, path, value, true, given)
}

fn findings_in_scope(
    home: &Home,
    layer: &Layer,
    path: &Path,
    value: &Value,
    other_projects: bool,
    given: Given<'_>,
) -> Result<Vec<Finding>, ConfigError> {
    let global = match (layer.kind(), given.global) {
        (LayerKind::Global, _) => None,
        (_, Some(global)) => global.cloned(),
        (LayerKind::Project | LayerKind::Company, None) => read_usable(home, &Layer::Global)?,
    };
    let this = crate::machine::existing_machine_id(home).ok().flatten();
    let mut found = judge(value, layer.kind(), global.as_ref(), this.as_ref());
    if layer.kind() == LayerKind::Global {
        found.extend(build_computer_owner(home, value));
    }
    if let Layer::Company { name, .. } = layer {
        found.extend(company_identity(name, value));
        if let Some(profiles) = value.get("profiles") {
            // A missing agents.yaml reads as the shipped defaults; one that
            // cannot be read or is invalid leaves the names unchecked, which
            // is this company's finding.
            let declared = match given.agents {
                Some(agents) => Ok(agents.clone()),
                None => super::Agents::load(home),
            };
            super::_company::check_profiles(name, profiles, &declared, &mut found);
        }
        if value.get("connectors").is_some() {
            let declared = match given.agents {
                Some(agents) => Ok(agents.clone()),
                None => super::Agents::load(home),
            };
            found.extend(connector_roles(home, name, value, declared.as_ref().ok()));
        }
        if value.get("procedures").is_some() {
            super::_company::check_procedures_reach(name, value, &mut found);
            if !given.skip_procedure_publication_check {
                found.extend(company_procedure_publications(home, name, value));
            }
        }
        let read;
        let secrets = match given.secrets {
            Some(secrets) => secrets,
            None => {
                read = super::_secrets::SecretSnapshot::read(
                    home,
                    &super::SecretSource::Company(name.clone()),
                );
                &read
            }
        };
        found.extend(connector_secrets(secrets, name, value));
        found.extend(connector_ports(value, global.as_ref()));
        if let Some(email) = value.get(super::_email::EMAIL_KEY).filter(|v| !v.is_null()) {
            super::_email::check_secrets(email, secrets, &mut found);
        }
        found.extend(super::_jailed::check_jailed_secrets(secrets, name, value));
        super::_helpdesk::check_helpdesk_references(name, value, &mut found);
        super::_email_responder::check_email_responders_references(name, value, &mut found);
        found.extend(public_visitor_prerequisites(
            home,
            name,
            value,
            &found,
            given.skip_procedure_publication_check,
        ));
        let effective = effective_value(global.as_ref(), None)?;
        found.extend(ingress_signing(
            home,
            &effective,
            value,
            &super::SecretSource::Company(name.clone()),
            Some(super::WebhookHome::Company(name.clone())),
        ));
    }
    if let Layer::Project(root) = layer {
        found.extend(code_on_github(root, value, global.as_ref())?);
        if todos_on(value, global.as_ref())?
            && super::_llm::serves_list(home, global.as_ref(), Some(value))
        {
            found.extend(super::_llm::todos_screening_finding(home, global.as_ref()));
        }
        found.extend(super::_review::findings(
            home,
            root,
            value,
            global.as_ref(),
        )?);
    }
    if let Layer::Project(_) = layer {
        let effective = effective_value(global.as_ref(), Some(value))?;
        let current_home = value
            .get("project")
            .and_then(Value::as_str)
            .and_then(|slug| crate::ids::ProjectSlug::parse(slug).ok())
            .map(super::WebhookHome::Project);
        found.extend(ingress_signing(
            home,
            &effective,
            value,
            &super::SecretSource::Machine,
            current_home,
        ));
    }
    if layer.kind() == LayerKind::Global {
        let backup = value
            .get(super::_backup::BACKUP_KEY)
            .filter(|v| !v.is_null());
        let llm = value
            .get(super::_llm::LLM_KEY)
            .filter(|v| !v.is_null() && super::_llm::needs_secret_snapshot(v));
        let fb_secrets = value
            .get(super::_feedback::FEEDBACK_KEY)
            .is_some_and(super::_feedback::needs_secret_snapshot);
        let tunnel_secrets = super::_tunnel::needs_secret_snapshot(value);
        let machine_secrets = (backup.is_some() || llm.is_some() || fb_secrets || tunnel_secrets)
            .then(|| super::_secrets::SecretSnapshot::read(home, &super::SecretSource::Machine));
        if let Some(secrets) = machine_secrets.as_ref() {
            if let Some(backup) = backup {
                super::_backup::check_secrets(backup, secrets, &mut found);
            }
            if let Some(llm) = llm {
                super::_llm::check_secrets(llm, secrets, &mut found);
            }
            if tunnel_secrets {
                super::_tunnel::check_prerequisites(value, secrets, &mut found);
            }
        }
        super::_feedback::check_global_prerequisites(
            home,
            path,
            value,
            this.as_ref(),
            machine_secrets.as_ref(),
            &mut found,
        )?;
        if !given.admit_routes_separately {
            found.extend(
                super::_conversation_routes::admit_local_bindings(
                    home,
                    value,
                    this.as_ref(),
                    None,
                    machine_secrets.as_ref(),
                )
                .1,
            );
        }
    }
    if layer.kind() == LayerKind::Global
        && let Some(ingress) = value.get("ingress")
        && ingress.get("reactions").is_some()
        && ingress.get("computer").is_none()
    {
        found.push(KeyFinding::new(
            "ingress.reactions",
            FindingKind::Missing,
            "names the computer that reacts to external facts, and there are none without ingress.computer; set ingress.computer or remove ingress.reactions",
        ));
    }
    if layer.kind() == LayerKind::Global
        && let Some(value) = value.get("github")
        && let Some(raw) = value.get("apps")
        && let Ok(apps) = crate::github::inventory(raw)
    {
        let project = value.get("project_app").and_then(Value::as_str);
        if project.is_none_or(|p| !apps.contains_key(p)) {
            found.push(KeyFinding::new(
                "github.project_app",
                FindingKind::UnresolvedReference,
                "name a profile in github.apps",
            ));
        }
        // The effective selection, so the shipped roles' App references are
        // checked when there is no agents.yaml; one that cannot be read or
        // is invalid leaves them unchecked.
        let declared = match given.agents {
            Some(agents) => Some(agents.clone()),
            None => super::Agents::load(home).ok(),
        };
        if let Some(agents) = declared {
            for (role, selection) in agents.roles {
                if selection
                    .github_app
                    .as_ref()
                    .is_some_and(|p| !apps.contains_key(p))
                {
                    found.push(KeyFinding::new(
                        &format!("roles.{role}.github_app"),
                        FindingKind::UnresolvedReference,
                        "name a profile in github.apps",
                    ));
                }
            }
        }
    }
    let effective = match layer.kind() {
        LayerKind::Global => effective_value(Some(value), None),
        LayerKind::Project => effective_value(global.as_ref(), Some(value)),
        LayerKind::Company => effective_value(global.as_ref(), None),
    }?;
    if layer.kind() != LayerKind::Company {
        workflow_capabilities(home, &effective, &mut found);
    }
    if layer.kind() == LayerKind::Global {
        let mut any_project_todos = false;
        if other_projects {
            let projects: Vec<Option<Value>> = match given.projects {
                Some(projects) => projects.iter().map(|(_, value)| value.clone()).collect(),
                None => super::_llm::published_project_layers(home, value)?,
            };
            for project_value in projects {
                let selected = effective_value(Some(value), project_value.as_ref())?;
                if effective_todos_on(&selected) {
                    any_project_todos |=
                        super::_llm::serves_list(home, Some(value), project_value.as_ref());
                    if selected
                        .get("workflow")
                        .and_then(|w| w.get("domain"))
                        .and_then(Value::as_str)
                        .is_some_and(|domain| domain != "sdlc")
                    {
                        workflow_capabilities(home, &selected, &mut found);
                    }
                }
            }
        }
        if any_project_todos {
            found.extend(super::_llm::todos_screening_finding(home, Some(value)));
        }
    }
    Ok(found
        .into_iter()
        .map(|finding| finding.into_finding(path.to_path_buf()))
        .collect())
}

/// A company's environment runs no todos of others' computers, and neither
/// does one that cannot tell whose it is
/// (`project/instrukt/spec/feature/runner/build-computers`, "Taking part").
fn build_computer_owner(home: &Home, value: &Value) -> Option<KeyFinding> {
    let set = |section: &str, key: &str| {
        value.get(section).and_then(|section| section.get(key)) == Some(&Value::Bool(true))
    };
    if !set("runner", "build_computer") {
        return None;
    }
    let refused = match super::home_owner(home) {
        Ok(super::HomeOwner::Operator) if !set("installation", "guest") => return None,
        Ok(_) => "a company's environment cannot be a build computer".to_owned(),
        Err(reason) => format!("whose environment this is cannot be told: {reason}"),
    };
    Some(KeyFinding::new(
        "runner.build_computer",
        FindingKind::InvalidValue,
        refused,
    ))
}

/// On the ingress computer, every declared source's signing or bearer
/// references resolve from the protected secrets file of the declaring home,
/// and bearer sources additionally require a strict `https` `ingress.url` and
/// a token value dedicated to that one source.
fn ingress_signing(
    home: &Home,
    effective: &Value,
    value: &Value,
    secrets: &super::SecretSource,
    current_home: Option<super::WebhookHome>,
) -> Vec<KeyFinding> {
    let mut found = Vec::new();
    if let Ok(ingress) = super::_webhooks::ingress(effective.get("ingress"))
        && std::fs::read_to_string(home.machine_id_file())
            .ok()
            .as_deref()
            .map(str::trim)
            == Some(ingress.computer.as_str())
        && let Ok(sources) = super::_webhooks::parse(value.get("webhooks"))
    {
        let mut any_bearer = false;
        for (domain, source) in &sources {
            let is_bearer = source.protocol().ok() == Some(super::WebhookProtocol::Bearer);
            any_bearer |= is_bearer;
            match source.resolve(home, secrets) {
                Ok(resolved) => {
                    if is_bearer
                        && super::_webhooks::bearer_secret_conflicts(
                            home,
                            current_home.as_ref(),
                            domain,
                            &resolved,
                            Some((&sources, secrets)),
                        )
                    {
                        found.push(KeyFinding::new(
                            &format!("webhooks.{domain}"),
                            FindingKind::InvalidValue,
                            "bearer token matches another webhook source's secret; configure a dedicated secret",
                        ));
                    }
                }
                Err(error) => {
                    let kind = match error {
                        super::ConfigError::InvalidValue { .. } => FindingKind::InvalidValue,
                        _ => FindingKind::UnresolvedReference,
                    };
                    found.push(KeyFinding::new("webhooks", kind, error.to_string()));
                }
            }
        }
        if any_bearer {
            match ingress.url.as_deref() {
                None => found.push(KeyFinding::new(
                    "ingress.url",
                    FindingKind::Missing,
                    "bearer webhooks require an https ingress.url",
                )),
                Some(url) if !super::https_ingress_url_admitted(url) => found.push(KeyFinding::new(
                    "ingress.url",
                    FindingKind::InvalidValue,
                    "bearer webhooks require an absolute https ingress.url without credentials, query, or fragment",
                )),
                Some(_) => {}
            }
        }
    }
    found
}

/// The secrets a company's declared connectors reference are present and
/// nonblank in the company's own secrets file: a finding at each that is
/// not, naming the door.
fn connector_secrets(
    secrets: &super::_secrets::SecretSnapshot,
    name: &crate::ids::ProjectSlug,
    value: &Value,
) -> Vec<KeyFinding> {
    let Some(connectors) = value.get("connectors").and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (key, entry) in connectors {
        let Some(connector_name) = key.as_str() else {
            continue;
        };
        let kind_name = entry
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or(connector_name);
        let Some(kind) = super::_connectors::declaration(kind_name) else {
            continue;
        };
        for field in kind.fields {
            if !matches!(field.rule, instrukt_connector::Rule::SecretReference { .. }) {
                continue;
            }
            let Some(reference) = entry.get(field.name).and_then(Value::as_str) else {
                continue;
            };
            if let Err(error) = secrets.resolve(reference) {
                found.push(KeyFinding::new(
                    &join("connectors", &join(connector_name, field.name)),
                    FindingKind::Missing,
                    format!("{error}; set it with `instrukt secrets set <NAME> --company {name}`"),
                ));
            }
        }
    }
    found
}

/// Checks `Rule::Port` fields on a company's connectors against duplicate ports
/// within the company and against machine-local ports declared in the global
/// layer (`ingress.port`, `ingress.tunnel.metrics_port`, `nats.local.url`).
pub(super) fn connector_ports(value: &Value, global: Option<&Value>) -> Vec<KeyFinding> {
    let Some(connectors) = value.get("connectors").and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let reserved = global_reserved_ports(global);
    let mut seen: std::collections::BTreeMap<u16, String> = std::collections::BTreeMap::new();
    let mut found = Vec::new();
    for (key, entry) in connectors {
        let Some(connector_name) = key.as_str() else {
            continue;
        };
        let kind_name = entry
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or(connector_name);
        let Some(kind) = super::_connectors::declaration(kind_name) else {
            continue;
        };
        for field in kind.fields {
            if !matches!(field.rule, instrukt_connector::Rule::Port { .. }) {
                continue;
            }
            let Some(port) = entry
                .get(field.name)
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
                .filter(|p| *p >= 1024)
            else {
                continue;
            };
            let field_key = join("connectors", &join(connector_name, field.name));
            if let Some(owner) = reserved.get(&port) {
                found.push(KeyFinding::new(
                    &field_key,
                    FindingKind::InvalidValue,
                    format!("port {port} collides with `{owner}`"),
                ));
            } else if let Some(other) = seen.get(&port) {
                found.push(KeyFinding::new(
                    &field_key,
                    FindingKind::InvalidValue,
                    format!("port {port} collides with connector `{other}`"),
                ));
            } else {
                seen.insert(port, connector_name.to_owned());
            }
        }
    }
    found
}

fn global_reserved_ports(global: Option<&Value>) -> std::collections::BTreeMap<u16, String> {
    let mut reserved = std::collections::BTreeMap::new();
    let Some(global) = global else {
        return reserved;
    };
    if let Some(ingress) = global.get("ingress").and_then(Value::as_mapping) {
        if let Some(port) = ingress
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|p| *p != 0)
        {
            reserved.insert(port, "ingress.port".to_owned());
        }
        if let Some(tunnel) = ingress.get("tunnel").and_then(Value::as_mapping) {
            let metrics_port = tunnel
                .get("metrics_port")
                .and_then(Value::as_u64)
                .and_then(|n| u16::try_from(n).ok())
                .filter(|p| *p != 0)
                .unwrap_or(super::_tunnel::DEFAULT_TUNNEL_METRICS_PORT);
            reserved.insert(metrics_port, "ingress.tunnel.metrics_port".to_owned());
        }
    }
    if let Some(local_url) = global
        .get(super::NATS_KEY)
        .and_then(Value::as_mapping)
        .and_then(|nats| nats.get("local"))
        .and_then(Value::as_mapping)
        .and_then(|local| local.get("url"))
        .and_then(Value::as_str)
        && let Some(port) = super::nats_loopback_port(local_url)
    {
        reserved.insert(port, "nats.local.url".to_owned());
    }
    reserved
}

/// Every explicit `role` on a company's declared connectors must name a role
/// configured in `agents.yaml` or declared by a delivered published procedure.
fn connector_roles(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    value: &Value,
    agents: Option<&super::Agents>,
) -> Vec<KeyFinding> {
    let Some(connectors) = value.get("connectors").and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for (key, entry) in connectors {
        let Some(connector_name) = key.as_str() else {
            continue;
        };
        if entry
            .get("admit")
            .and_then(Value::as_str)
            .and_then(super::ConnectorAdmit::parse)
            == Some(super::ConnectorAdmit::PublicVisitors)
        {
            continue;
        }
        let Some(role_str) = entry.get("role").and_then(Value::as_str) else {
            continue;
        };
        if crate::ids::RoleName::parse(role_str).is_err() {
            continue;
        }
        let configured = agents.map_or_else(
            || role_str == super::COMPANY_AGENT_ROLE,
            |agents| agents.roles.contains_key(role_str),
        );
        if !configured && !role_procedure_available(home, role_str) {
            found.push(KeyFinding::new(
                &join("connectors", &join(connector_name, "role")),
                FindingKind::UnresolvedReference,
                format!(
                    "company `{company}` connector `{connector_name}` names role `{role_str}`, which is neither configured in agents.yaml nor declared by a published procedure"
                ),
            ));
        }
    }
    found
}

/// Prerequisite validation for any connector declaring `admit: public_visitors`
/// (`project/instrukt/spec/feature/company/visitor-assistance`, `UC-VA6`):
/// requires valid `jailed_runtime`, valid `email`, valid `helpdesk`, and a
/// delivered published jailed procedure in company reach.
fn public_visitor_prerequisites(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    value: &Value,
    existing_findings: &[KeyFinding],
    skip_procedure_publication_check: bool,
) -> Vec<KeyFinding> {
    let Some(connectors) = value.get("connectors").and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let has_jailed = value
        .get(super::_jailed::JAILED_RUNTIME_KEY)
        .is_some_and(|v| !v.is_null());
    let jailed_invalid = existing_findings
        .iter()
        .any(|f| super::_jailed::is_jailed_runtime_key(&f.key));
    let has_email = value
        .get(super::_email::EMAIL_KEY)
        .is_some_and(|v| !v.is_null());
    let email_invalid = existing_findings
        .iter()
        .any(|f| super::_email::is_email_key(&f.key));
    let helpdesk_invalid = existing_findings
        .iter()
        .any(|f| super::_helpdesk::is_helpdesk_key(&f.key));

    let company_default_proc = value
        .get(super::_helpdesk::HELPDESK_KEY)
        .and_then(Value::as_mapping)
        .and_then(|m| m.get("procedure"))
        .and_then(Value::as_str)
        .unwrap_or(super::_helpdesk::DEFAULT_PUBLIC_HELPDESK_PROCEDURE);

    let index = if skip_procedure_publication_check {
        None
    } else {
        crate::index::GlobalIndex::load_readable(home)
            .ok()
            .flatten()
    };

    let mut found = Vec::new();
    for (key, entry) in connectors {
        let Some(connector_name) = key.as_str() else {
            continue;
        };
        let is_public = entry
            .get("admit")
            .and_then(Value::as_str)
            .and_then(super::ConnectorAdmit::parse)
            == Some(super::ConnectorAdmit::PublicVisitors);
        if !is_public {
            continue;
        }
        let finding_key = format!("connectors.{connector_name}.visitor_prerequisites");
        if !has_jailed {
            found.push(KeyFinding::new(
                &finding_key,
                FindingKind::Missing,
                format!(
                    "company `{company}` connector `{connector_name}` declares `admit: public_visitors`, which requires `jailed_runtime` in company.yaml"
                ),
            ));
        } else if jailed_invalid {
            found.push(KeyFinding::new(
                &finding_key,
                FindingKind::InvalidValue,
                format!(
                    "company `{company}` connector `{connector_name}` requires a valid `jailed_runtime` configuration with resolvable API-key secrets"
                ),
            ));
        }
        if !has_email {
            found.push(KeyFinding::new(
                &finding_key,
                FindingKind::Missing,
                format!(
                    "company `{company}` connector `{connector_name}` declares `admit: public_visitors`, which requires outbound `email` settings in company.yaml"
                ),
            ));
        } else if email_invalid {
            found.push(KeyFinding::new(
                &finding_key,
                FindingKind::InvalidValue,
                format!(
                    "company `{company}` connector `{connector_name}` requires a valid outbound `email` configuration with a resolvable SMTP password"
                ),
            ));
        }
        if helpdesk_invalid {
            found.push(KeyFinding::new(
                &finding_key,
                FindingKind::InvalidValue,
                format!(
                    "company `{company}` connector `{connector_name}` requires a valid `helpdesk` configuration in company.yaml"
                ),
            ));
        }
        if !skip_procedure_publication_check {
            let proc_id = entry
                .get("procedure")
                .and_then(Value::as_str)
                .unwrap_or(company_default_proc);
            let proc_valid = crate::ids::SnippetId::parse(proc_id)
                .ok()
                .is_some_and(|id| {
                    index.as_ref().is_some_and(|idx| {
                        idx.snippets.iter().any(|e| {
                            e.id == id
                                && e.taxonomy == "procedure"
                                && e.delivered_by.is_empty()
                                && e.jail.is_some()
                                && match e.scope {
                                    crate::index::IndexScope::Global => e.domain != "system",
                                    crate::index::IndexScope::Local => {
                                        super::company_key_from_repository(&e.source_project)
                                            .as_ref()
                                            == Some(company)
                                    }
                                }
                        })
                    })
                });
            if !proc_valid {
                found.push(KeyFinding::new(
                    &finding_key,
                    FindingKind::UnresolvedReference,
                    format!(
                        "company `{company}` connector `{connector_name}` targets jailed procedure `{proc_id}`, which is not a delivered published jailed procedure in company reach"
                    ),
                ));
            }
        }
    }
    found
}

/// A company home's document names the company its folder is named for.
pub(crate) fn company_identity(
    name: &crate::ids::ProjectSlug,
    value: &Value,
) -> Option<KeyFinding> {
    match value.get("company") {
        None => Some(KeyFinding::new(
            "company",
            FindingKind::Missing,
            format!("missing; a company home names its company (`company: {name}`)"),
        )),
        Some(Value::String(text)) if text == name.as_str() => None,
        Some(Value::String(text)) => Some(KeyFinding::new(
            "company",
            FindingKind::InvalidValue,
            format!("names company `{text}`, but the home folder is `{name}`"),
        )),
        // A value of the wrong shape is the schema's own finding.
        Some(_) => None,
    }
}

/// Whether `modules.todos` is on in an already-computed effective value.
pub(crate) fn effective_todos_on(effective: &Value) -> bool {
    effective
        .get("modules")
        .and_then(|m| m.get(Module::Todos.key()))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Whether `modules.todos` is on in the configuration project layer
/// `value` takes part in, judged with the machine's `global` layer.
pub(crate) fn todos_on(value: &Value, global: Option<&Value>) -> Result<bool, ConfigError> {
    Ok(effective_todos_on(&effective_value(global, Some(value))?))
}

/// Todos on in the effective configuration of the project rooted at
/// `root` need its code on GitHub (`github-record`, "Code on GitHub"): a
/// finding at `modules.todos` when it is not.
fn code_on_github(
    root: &Path,
    value: &Value,
    global: Option<&Value>,
) -> Result<Option<KeyFinding>, ConfigError> {
    if !todos_on(value, global)? {
        return Ok(None);
    }
    let configured = value
        .get("github")
        .and_then(|g| g.get("repository"))
        .and_then(Value::as_str);
    // The API address comes from the machine's own layer, never a
    // repository's.
    let api_url = global
        .and_then(|g| g.get("github"))
        .and_then(|g| g.get("api_url"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_GITHUB_API_URL);
    match crate::github::resolve_code_host(configured, api_url, root)? {
        crate::github::CodeHost::GitHub { .. } => Ok(None),
        crate::github::CodeHost::Elsewhere { reason } => Ok(Some(KeyFinding::new(
            "modules.todos",
            FindingKind::TodosNeedGitHub,
            crate::github::todos_need_github(&reason),
        ))),
    }
}

pub(super) fn role_procedure_available(home: &Home, role_name: &str) -> bool {
    use crate::index::{GlobalIndex, RoleProcedure};
    crate::ids::RoleName::parse(role_name)
        .ok()
        .is_some_and(|role| {
            GlobalIndex::load_readable(home)
                .ok()
                .flatten()
                .is_some_and(|index| {
                    index
                        .procedures_declaring(&role)
                        .iter()
                        .any(|entry| matches!(entry, RoleProcedure::Delivered(_)))
                })
        })
}

/// Checks that every structurally valid, in-reach `procedures.<key>.procedure`
/// in a company home names a delivered published `procedure` snippet on this
/// computer (`company-homes`, "Company procedures").
fn company_procedure_publications(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    value: &Value,
) -> Vec<KeyFinding> {
    let Some(procedures) = value.get("procedures").and_then(Value::as_mapping) else {
        return Vec::new();
    };
    let index = crate::index::GlobalIndex::load_readable(home)
        .ok()
        .flatten();
    let mut found = Vec::new();
    for (key, entry) in procedures {
        let Some(entry_key) = key.as_str() else {
            continue;
        };
        let Some(raw_id) = entry.get("procedure").and_then(Value::as_str) else {
            continue;
        };
        let Ok(id) = crate::ids::SnippetId::parse(raw_id) else {
            continue;
        };
        if id.taxonomy() != Some("procedure") {
            continue;
        }
        if id.domain().as_ref().map(|d| d.as_str()) == Some("system") {
            continue;
        }
        if let Some(slug) = id.project_slug()
            && super::_identity::company_key_from_repository(&slug).as_ref() != Some(company)
        {
            continue;
        }
        let delivered = index.as_ref().is_some_and(|index| {
            index
                .snippets
                .iter()
                .any(|s| s.id == id && s.taxonomy == "procedure" && s.delivered_by.is_empty())
        });
        if !delivered {
            found.push(KeyFinding::new(
                &join("procedures", &join(entry_key, "procedure")),
                FindingKind::UnresolvedReference,
                format!(
                    "company `{company}` procedure `{entry_key}` references `{id}`, which is not a delivered published procedure on this computer; run `instrukt docs index --areas procedure` to see available procedures"
                ),
            ));
        }
    }
    found
}

pub(super) fn company_procedure_available(home: &Home) -> bool {
    role_procedure_available(home, super::COMPANY_AGENT_ROLE)
}

pub(super) fn missing_role_procedure(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    connector: Option<&str>,
    role: &str,
) -> Finding {
    let key = match connector {
        Some(name) if role != super::COMPANY_AGENT_ROLE => join("connectors", name),
        _ => "connectors".into(),
    };
    Finding {
        document: Layer::company(company.clone()).path(home),
        key,
        kind: FindingKind::InvalidValue,
        message: format!(
            "company `{company}` needs a published procedure declaring the {role} role"
        ),
        door: super::_error::FindingDoor::ConfigValidate,
    }
}

/// Local publication prerequisite for starting one named connector with `role`.
/// A custom role configured in `agents.yaml` without its own procedure falls
/// back to the `company-agent` procedure.
pub fn connector_role_procedure_finding(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    connector: &str,
    role: &str,
    agents: Option<&super::Agents>,
) -> Option<Finding> {
    if role_procedure_available(home, role) {
        return None;
    }
    if role != super::COMPANY_AGENT_ROLE
        && agents.is_some_and(|agents| agents.roles.contains_key(role))
        && company_procedure_available(home)
    {
        return None;
    }
    let needed_role = if role != super::COMPANY_AGENT_ROLE
        && agents.is_some_and(|agents| agents.roles.contains_key(role))
    {
        super::COMPANY_AGENT_ROLE
    } else {
        role
    };
    Some(missing_role_procedure(
        home,
        company,
        Some(connector),
        needed_role,
    ))
}

/// Local publication prerequisite for starting a company's default connectors.
pub fn connector_procedure_finding(
    home: &Home,
    company: &crate::ids::ProjectSlug,
) -> Option<Finding> {
    (!company_procedure_available(home))
        .then(|| missing_role_procedure(home, company, None, super::COMPANY_AGENT_ROLE))
}

/// Global `nats` prerequisite for declared company connectors; omitted from
/// `findings_in_scope` so `config patch --company` avoids onboarding deadlock.
pub fn connector_nats_finding(
    home: &Home,
    company: &crate::ids::ProjectSlug,
    global: Option<&Value>,
) -> Option<Finding> {
    if global.and_then(|v| v.get(super::NATS_KEY)).is_some() {
        return None;
    }
    Some(Finding {
        document: home.company_dir(company).join(super::COMPANY_DOCUMENT),
        key: "connectors".into(),
        kind: FindingKind::ConnectorsNeedTransport,
        message: format!(
            "company `{company}` declares connectors and needs local messaging transport (`nats`), which is not declared in the global layer; run `instrukt install`"
        ),
        door: super::_error::FindingDoor::ConfigValidate,
    })
}

/// `instrukt config validate`: the findings of `layer`. A missing layer,
/// or one of a newer schema version, is refused rather than judged. A
/// project layer is judged as converted in memory; one committed at an
/// older schema version is no finding, its pending conversion reported by
/// the inspection notice, and the next commit brings it current
/// (`docs/project/spec/feature/configuration/owned-files.md`).
pub fn validate(home: &Home, layer: &Layer) -> Result<Vec<Finding>, ConfigError> {
    let global = if matches!(layer.kind(), LayerKind::Project | LayerKind::Company) {
        super::_layer::inspect_layer(home, &Layer::Global)
            .ok()
            .and_then(|view| view.value)
    } else {
        None
    };
    let inspect_global = (layer.kind() == LayerKind::Project)
        .then_some(global.as_ref())
        .flatten();
    let view = super::_layer::inspect_layer_over(home, layer, inspect_global)?;
    let path = view.path;
    let Some(value) = view.value else {
        return Err(ConfigError::NoLayer {
            path,
            door: layer.init_door(),
        });
    };
    let mut findings = findings_for(home, layer, &path, &value)?;
    if let Layer::Company { name, checkout } = layer {
        let dir = checkout.clone().unwrap_or_else(|| home.company_dir(name));
        findings.extend(super::_company_document::local_material_in(name, &dir)?);
        if let Some(entries) = value.get("connectors").and_then(Value::as_mapping)
            && !entries.is_empty()
        {
            if let Some(mut finding) = connector_nats_finding(home, name, global.as_ref()) {
                finding.document = path.clone();
                findings.push(finding);
            }
            let agents = super::Agents::load(home).ok();
            let mut reported_default = false;
            for (key, entry) in entries {
                let Some(connector_name) = key.as_str() else {
                    continue;
                };
                let role = entry
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or(super::COMPANY_AGENT_ROLE);
                if let Some(mut finding) = connector_role_procedure_finding(
                    home,
                    name,
                    connector_name,
                    role,
                    agents.as_ref(),
                ) {
                    if finding.key == "connectors" {
                        if reported_default {
                            continue;
                        }
                        reported_default = true;
                    }
                    finding.document = path.clone();
                    findings.push(finding);
                }
            }
        }
    }
    if layer.kind() == LayerKind::Global
        && let Err(error) = super::Agents::load(home)
    {
        findings.push(Finding {
            document: home.agents_file(),
            key: "agents".into(),
            kind: FindingKind::InvalidValue,
            message: error.to_string(),
            door: super::_error::FindingDoor::ConfigValidate,
        });
    }
    Ok(findings)
}

/// Validate the addressed layer using machine records, without other checkout reads.
pub fn validate_local(home: &Home, layer: &Layer) -> Result<Vec<Finding>, ConfigError> {
    let global = if layer.kind() == LayerKind::Project {
        super::_layer::inspect_layer(home, &Layer::Global)
            .ok()
            .and_then(|view| view.value)
    } else {
        None
    };
    let view = super::_layer::inspect_layer_over(home, layer, global.as_ref())?;
    let Some(value) = view.value else {
        return Err(ConfigError::NoLayer {
            path: view.path,
            door: layer.init_door(),
        });
    };
    let mut found = findings_in_scope(home, layer, &view.path, &value, false, Given::default())?;
    if layer.kind() == LayerKind::Global
        && let Err(error) = super::Agents::load(home)
    {
        found.push(Finding {
            document: home.agents_file(),
            key: "agents".into(),
            kind: FindingKind::InvalidValue,
            message: error.to_string(),
            door: super::_error::FindingDoor::ConfigValidate,
        });
    }
    Ok(found)
}

/// The finding for a document of kind `kind` at schema version `found` when
/// that is not the one this instrukt writes for its kind. A judged document
/// is already converted in memory, so this refuses a patch that writes a
/// non-current version.
fn schema_version_finding(found: u64, kind: LayerKind) -> Option<KeyFinding> {
    let current = kind.current_schema_version();
    (found != current).then(|| {
        KeyFinding::new(
            "schema_version",
            FindingKind::SchemaVersionNotCurrent,
            format!("this instrukt writes schema_version {current}"),
        )
    })
}

/// The findings of a layer document of kind `kind`; a project layer is
/// judged together with the machine's `global` layer.
pub(crate) fn judge(
    value: &Value,
    kind: LayerKind,
    global: Option<&Value>,
    this: Option<&crate::machine::MachineId>,
) -> Vec<KeyFinding> {
    let mut found = _schema::check(value, kind);
    found.extend(
        value
            .get("schema_version")
            .and_then(Value::as_u64)
            .and_then(|found| schema_version_finding(found, kind)),
    );
    if kind == LayerKind::Project
        && value
            .get("project")
            .and_then(Value::as_str)
            .is_some_and(|slug| slug == crate::ids::RELEASE_OWNER)
    {
        found.push(KeyFinding::new(
            "project",
            FindingKind::InvalidValue,
            format!(
                "`{}` is reserved for release-carried platform documentation; choose another project slug",
                crate::ids::RELEASE_OWNER
            ),
        ));
    }
    let effective = match kind {
        LayerKind::Global => effective_value(Some(value), None),
        LayerKind::Project => effective_value(global, Some(value)),
        // A company home combines with no layer; its event switch is the
        // machine's.
        LayerKind::Company => effective_value(global, None),
    };
    let effective = match effective {
        Ok(value) => value,
        Err(error) => {
            found.push(KeyFinding::new(
                "runtimes",
                FindingKind::InvalidValue,
                error.to_string(),
            ));
            return found;
        }
    };
    match kind {
        LayerKind::Project => {
            required_modules(value, &effective, &mut found);
            found.extend(super::_identity::findings(value));
        }
        LayerKind::Global => {
            super::_mcp::check_client_refs(value, Some(value), &mut found);
            super::_conversation_routes::check_cross_keys(value, &mut found);
            runner_runtime(value, &effective, &mut found);
            found.extend(thread_retention_unavailable(&effective));
        }
        LayerKind::Company => {
            super::_mcp::check_client_refs(value, global, &mut found);
        }
    }
    feature_capabilities(value, kind, &effective, this, &mut found);
    references(value, kind, &effective, &mut found);
    if kind == LayerKind::Company
        && value
            .get("connectors")
            .and_then(Value::as_mapping)
            .is_some_and(|connectors| !connectors.is_empty())
    {
        connector_capabilities(&effective, &mut found);
    }
    found
}

/// A declared connector gives its company conversations, whose verbs the
/// machine's chosen runtime must carry (`session-continuity`, "Verb-gated
/// features").
fn connector_capabilities(effective: &Value, out: &mut Vec<KeyFinding>) {
    // An unset runtime is the compiled one; one naming no entry is its own
    // finding and is not judged again here.
    let Some(chosen) = chosen_runtime(effective) else {
        return;
    };
    let features = &[Feature::Conversations];
    let Some(unavailable) = availability(chosen, features) else {
        return;
    };
    out.push(KeyFinding::new(
        "connectors",
        FindingKind::RuntimeCapabilityMissing,
        unavailable.describe(features),
    ));
}

/// A retention window set while the chosen runtime cannot archive threads:
/// a finding at the window naming the runtime and the missing capability
/// (`project/instrukt/spec/feature/configuration/layered-configuration`).
/// Judged on the effective global document, so choosing such a runtime
/// while a window is set finds it too.
pub(super) fn thread_retention_unavailable(effective: &Value) -> Option<KeyFinding> {
    super::_thread_retention::admitted(Some(effective))?;
    let chosen = chosen_runtime(effective)?;
    let features = &[Feature::ThreadRetention];
    let unavailable = availability(chosen, features)?;
    Some(KeyFinding::new(
        super::_thread_retention::PURGE_FINISHED_AFTER_KEY,
        FindingKind::RuntimeCapabilityMissing,
        unavailable.describe(features),
    ))
}

/// The runtime the effective document `effective` chooses: the sole compiled
/// one when `runner.runtime` is unset; `None` when resolution fails, which
/// is its own finding.
fn chosen_runtime(effective: &Value) -> Option<&'static RuntimeDeclaration> {
    let configured = effective
        .get("runner")
        .and_then(|r| r.get("runtime"))
        .and_then(Value::as_str);
    resolve_runtime(configured).ok()
}

/// A module switch or global `runner.runtime` this layer turns on whose
/// features the chosen runtime cannot carry (`session-continuity`,
/// "Verb-gated features"). A `runner.runtime` naming no entry is its own
/// finding and is not judged again here.
fn feature_capabilities(
    value: &Value,
    kind: LayerKind,
    effective: &Value,
    this: Option<&crate::machine::MachineId>,
    out: &mut Vec<KeyFinding>,
) {
    // An unset runtime is the compiled one; one naming no entry is its own
    // finding and is not judged again here.
    let Some(chosen) = chosen_runtime(effective) else {
        return;
    };
    if kind == LayerKind::Project
        && value
            .get("modules")
            .and_then(|m| m.get(Module::Todos.key()))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        let features = Feature::switched_on_by(Module::Todos.key());
        if let Some(unavailable) = availability(chosen, features) {
            out.push(KeyFinding::new(
                "modules.todos",
                FindingKind::RuntimeCapabilityMissing,
                unavailable.describe(features),
            ));
        }
    }
    // Receiving and publishing need no agent: events on the ingress that is
    // not the reacting computer need no runtime.
    if kind == LayerKind::Global
        && runner_runtime_configured(value)
        && !receiving_only(effective, this)
    {
        let features = &[Feature::StandingAgents];
        if let Some(unavailable) = availability(chosen, features) {
            out.push(KeyFinding::new(
                "runner.runtime",
                FindingKind::RuntimeCapabilityMissing,
                unavailable.describe(features),
            ));
        }
    }
}

/// Whether this computer is the ingress and another computer reacts to
/// external facts, as the effective global settings name them.
pub(super) fn receiving_only(effective: &Value, this: Option<&crate::machine::MachineId>) -> bool {
    let Some(this) = this else {
        return false;
    };
    let ingress = effective.get("ingress");
    let named = |key: &str| {
        ingress
            .and_then(|ingress| ingress.get(key))
            .and_then(Value::as_str)
            .and_then(crate::machine::MachineId::parse)
    };
    named("computer").as_ref() == Some(this)
        && super::_webhooks::reacting(ingress).is_some_and(|reacting| &reacting != this)
}

/// `requires`: every module it names is switched on in the effective
/// configuration.
fn required_modules(value: &Value, effective: &Value, out: &mut Vec<KeyFinding>) {
    let Some(required) = value.get("requires").and_then(Value::as_sequence) else {
        return;
    };
    for (i, item) in required.iter().enumerate() {
        let Some(module) = item.as_str().and_then(Module::from_key) else {
            continue;
        };
        let on = effective
            .get("modules")
            .and_then(|m| m.get(module.key()))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !on {
            out.push(KeyFinding::new(
                &join("requires", &i.to_string()),
                FindingKind::ModuleSwitchedOff,
                format!("requires module `{}`, which is switched off", module.key()),
            ));
        }
    }
}

/// Whether `runner.runtime` is explicitly configured in `effective`.
pub(crate) fn runner_runtime_configured(effective: &Value) -> bool {
    effective
        .get("runner")
        .and_then(|r| r.get("runtime"))
        .and_then(Value::as_str)
        .is_some()
}

fn runner_runtime(value: &Value, _effective: &Value, out: &mut Vec<KeyFinding>) {
    if let Some(name) = value
        .get("runner")
        .and_then(|r| r.get("runtime"))
        .and_then(Value::as_str)
        && let Err(error) = resolve_runtime(Some(name))
    {
        let message = match error {
            ConfigError::InvalidValue { message, .. } => message,
            other => other.to_string(),
        };
        out.push(KeyFinding::new(
            "runner.runtime",
            FindingKind::UnknownRuntime,
            message,
        ));
    }
}

/// Every reference resolves and none leads back to itself. Webhook secret
/// references are checked by their typed accessor.
fn references(value: &Value, kind: LayerKind, effective: &Value, out: &mut Vec<KeyFinding>) {
    let mut strings = Vec::new();
    collect_strings(&_schema::permitted(value, kind), "", &mut strings);
    for (path, text) in strings {
        if super::_interpolate::stored_reference(&path) {
            continue;
        }
        let error = Interpolator::new(effective, Mode::Check)
            .expand_text(&text, Some(&path))
            .err();
        let Some(error) = error else { continue };
        let kind = match error {
            ConfigError::Cycle { .. } => FindingKind::ReferenceCycle,
            _ => FindingKind::UnresolvedReference,
        };
        out.push(KeyFinding::new(&path, kind, error.to_string()));
    }
}

fn collect_strings(value: &Value, path: &str, out: &mut Vec<(String, String)>) {
    match value {
        Value::String(text) => out.push((path.to_owned(), text.clone())),
        Value::Mapping(map) => {
            for (key, child) in map {
                collect_strings(child, &join(path, &key_text(key)), out);
            }
        }
        Value::Sequence(seq) => {
            for (i, child) in seq.iter().enumerate() {
                collect_strings(child, &join(path, &i.to_string()), out);
            }
        }
        _ => {}
    }
}

/// Admission reads typed capability declarations, never action/template prose.
fn workflow_capabilities(home: &Home, effective: &Value, out: &mut Vec<KeyFinding>) {
    if effective
        .get("modules")
        .and_then(|m| m.get("todos"))
        .and_then(Value::as_bool)
        != Some(true)
    {
        return;
    }
    let Some(runtime) = chosen_runtime(effective) else {
        return;
    };
    let domain = effective
        .get("workflow")
        .and_then(|w| w.get("domain"))
        .and_then(Value::as_str)
        .unwrap_or("sdlc");
    let dir = home.docs_dir().join(domain).join("workflow");
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            out.push(KeyFinding::new(
                "workflow.domain",
                FindingKind::UnresolvedReference,
                format!("cannot read {}: {error}", dir.display()),
            ));
            return;
        }
    };
    for entry in entries {
        let result = (|| -> Result<(), String> {
            let file = entry.map_err(|e| e.to_string())?.path();
            if file.extension().is_none_or(|e| e != "yaml") {
                return Ok(());
            }
            let text =
                std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let value: Value =
                serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
            let requires = value
                .get("requires")
                .ok_or_else(|| format!("{}: missing requires declaration", file.display()))?;
            let capabilities: Vec<super::WorkflowCapability> =
                serde_yaml_ng::from_value(requires.clone())
                    .map_err(|e| format!("{} requires: {e}", file.display()))?;
            for capability in capabilities {
                if !capability.supported_by(runtime) {
                    out.push(KeyFinding::new(
                        "modules.todos",
                        FindingKind::RuntimeCapabilityMissing,
                        format!(
                            "{} requires {capability}; runtime `{}` lacks this capability",
                            file.display(),
                            runtime.name()
                        ),
                    ));
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            out.push(KeyFinding::new(
                "workflow.domain",
                FindingKind::UnresolvedReference,
                error,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{COMPANY_SCHEMA_VERSION, GLOBAL_SCHEMA_VERSION};

    fn current_document(kind: LayerKind, settings: &str) -> Value {
        serde_yaml_ng::from_str(&format!(
            "schema_version: {}\n{settings}",
            kind.current_schema_version()
        ))
        .unwrap()
    }

    #[test]
    fn retired_runtime_configuration_is_unknown() {
        let doc = current_document(LayerKind::Global, "runtimes: []");
        let found = judge(&doc, LayerKind::Global, None, None);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, FindingKind::InvalidValue);
    }
    #[test]
    fn t3_supports_todos_and_queued_event_delivery() {
        crate::config::_runtime::install_fixture();
        let global = current_document(LayerKind::Global, "runner: {runtime: t3}\nnats: {}");
        assert!(judge(&global, LayerKind::Global, None, None).is_empty());
        let project = current_document(
            LayerKind::Project,
            "project: demo\nmodules: {todos: true}\n",
        );
        assert!(judge(&project, LayerKind::Project, Some(&global), None).is_empty());
    }
    #[test]
    fn a_declared_connector_needs_a_chosen_runtime_that_carries_conversations() {
        crate::config::_connectors::install_fixture();
        crate::config::_runtime::install_fixture();
        let company = current_document(
            LayerKind::Company,
            "company: acme\nconnectors: {slack: {handle: '@office', app_token: '${A}', bot_token: '${B}'}}",
        );
        let found = |global: &Value| {
            judge(&company, LayerKind::Company, Some(global), None)
                .iter()
                .map(|f| (f.key.clone(), f.kind))
                .collect::<Vec<_>>()
        };
        // An unset runtime is the compiled one, which carries conversations.
        assert!(found(&current_document(LayerKind::Global, "ticks: 'on'")).is_empty());
        assert!(
            found(&current_document(
                LayerKind::Global,
                "runner: {runtime: t3}"
            ))
            .is_empty()
        );
    }
    #[test]
    fn references_still_detect_cycles_and_missing_keys() {
        let doc = current_document(LayerKind::Global, "runner: {notify: '{runner.notify}'}");
        assert!(
            judge(&doc, LayerKind::Global, None, None)
                .iter()
                .any(|f| f.kind == FindingKind::ReferenceCycle)
        );
    }

    #[test]
    fn named_connectors_default_kind_and_validate_settings() {
        crate::config::_connectors::install_fixture();
        crate::config::_runtime::install_fixture();
        let global = current_document(LayerKind::Global, "runner: {runtime: t3}");

        // Multiple named Slack connectors with explicit kind and policy settings.
        let valid = current_document(
            LayerKind::Company,
            r#"company: acme
connectors:
  slack:
    handle: '@office'
    app_token: '${APP_A}'
    bot_token: '${BOT_A}'
  second:
    kind: slack
    handle: '@tech'
    purpose: Coding assistance
    role: company-agent
    admit: admins_only
    session_scope: company
    app_token: '${APP_B}'
    bot_token: '${BOT_B}'
"#,
        );
        let findings = judge(&valid, LayerKind::Company, Some(&global), None);
        assert!(findings.is_empty(), "{findings:?}");

        let parsed = super::super::_company::connectors(valid.get("connectors")).unwrap();
        insta::assert_debug_snapshot!(parsed, @r#"
        [
            DeclaredConnector {
                key: "slack",
                handle: "@office",
                purpose: None,
                kind: "slack",
                role: RoleName(
                    "company-agent",
                ),
                admit: Members,
                session_scope: Conversation,
                procedure: None,
                entry: Mapping {
                    "handle": String("@office"),
                    "app_token": String("${APP_A}"),
                    "bot_token": String("${BOT_A}"),
                },
            },
            DeclaredConnector {
                key: "second",
                handle: "@tech",
                purpose: Some(
                    "Coding assistance",
                ),
                kind: "slack",
                role: RoleName(
                    "company-agent",
                ),
                admit: AdminsOnly,
                session_scope: Company,
                procedure: None,
                entry: Mapping {
                    "kind": String("slack"),
                    "handle": String("@tech"),
                    "purpose": String("Coding assistance"),
                    "role": String("company-agent"),
                    "admit": String("admins_only"),
                    "session_scope": String("company"),
                    "app_token": String("${APP_B}"),
                    "bot_token": String("${BOT_B}"),
                },
            },
        ]
        "#);

        // Unknown kind, invalid admit/session_scope, and retired reply_mode are reported at their paths.
        let invalid = current_document(
            LayerKind::Company,
            r#"company: acme
connectors:
  unknown-one:
    handle: '@unknown'
    app_token: '${APP}'
  bad-opts:
    kind: slack
    handle: '@bad'
    admit: everyone
    session_scope: global
    reply_mode: explicit
    app_token: '${APP}'
    bot_token: '${BOT}'
"#,
        );
        let keys: Vec<(String, FindingKind)> =
            judge(&invalid, LayerKind::Company, Some(&global), None)
                .into_iter()
                .map(|f| (f.key, f.kind))
                .collect();
        assert!(
            keys.contains(&("connectors.unknown-one".into(), FindingKind::UnknownKey)),
            "{keys:?}"
        );
        assert!(
            keys.contains(&(
                "connectors.bad-opts.admit".into(),
                FindingKind::InvalidValue
            )),
            "{keys:?}"
        );
        assert!(
            keys.contains(&(
                "connectors.bad-opts.session_scope".into(),
                FindingKind::InvalidValue
            )),
            "{keys:?}"
        );
        assert!(
            keys.contains(&(
                "connectors.bad-opts.reply_mode".into(),
                FindingKind::UnknownKey
            )),
            "{keys:?}"
        );
    }

    #[test]
    fn named_connector_secrets_and_roles_validate_against_home() {
        crate::config::_connectors::install_fixture();
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
        )
        .unwrap();
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        std::fs::write(
            company_dir.join(super::super::COMPANY_DOCUMENT),
            format!(
                r#"schema_version: {COMPANY_SCHEMA_VERSION}
company: acme
connectors:
  second:
    kind: slack
    handle: '@tech'
    role: nonexistent-role
    app_token: '${{MISSING_APP}}'
    bot_token: '${{MISSING_BOT}}'
"#
            ),
        )
        .unwrap();
        let findings = validate(&home, &Layer::company(company)).unwrap();
        let keys: Vec<&str> = findings.iter().map(|f| f.key.as_str()).collect();
        assert!(
            keys.contains(&"connectors.second.app_token"),
            "expected missing secret at connectors.second.app_token, got {keys:?}"
        );
        assert!(
            keys.contains(&"connectors.second.bot_token"),
            "expected missing secret at connectors.second.bot_token, got {keys:?}"
        );
        assert!(
            keys.contains(&"connectors.second.role"),
            "expected unknown role finding at connectors.second.role, got {keys:?}"
        );
    }

    #[test]
    fn todos_need_screening_validates_secret_and_refused_findings_matrix() {
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
        )
        .unwrap();

        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let project_yaml = repo.join(super::super::CONFIG_FILE_NAME);
        std::fs::write(
            &project_yaml,
            format!(
                "schema_version: {}\nproject: demo\ngithub: {{repository: acme/demo}}\nmodules: {{todos: false}}\n",
                super::super::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let project_layer = Layer::Project(repo.clone());

        // Enabling project modules.todos without global llm.screening is refused.
        let rev = super::super::revision(&home, &project_layer).unwrap();
        let err = super::super::patch(
            &home,
            &project_layer,
            &rev,
            &serde_yaml_ng::from_str("modules: {todos: true}\n").unwrap(),
        )
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)), "{err:?}");

        // Publish a project with pre-existing modules.todos: true and no llm.screening.
        std::fs::write(
            &project_yaml,
            format!(
                "schema_version: {}\nproject: demo\ngithub: {{repository: acme/demo}}\nmodules: {{todos: true}}\n",
                super::super::PROJECT_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let record = crate::publication::PublishedRecord {
            project: crate::ids::ProjectSlug::parse("demo").unwrap(),
            checkout: repo.clone(),
            commit: crate::ids::CommitSha::parse("0123456789abcdef0123456789abcdef01234567")
                .unwrap(),
            remote: None,
        };
        std::fs::create_dir_all(home.publication_state_dir()).unwrap();
        std::fs::write(
            home.publication_state_dir().join("demo.yaml"),
            serde_yaml_ng::to_string(&record).unwrap(),
        )
        .unwrap();

        // Pre-existing published project todos without llm.screening still allows unrelated global patch (`ticks`).
        let rev = super::super::revision(&home, &Layer::Global).unwrap();
        super::super::patch(
            &home,
            &Layer::Global,
            &rev,
            &serde_yaml_ng::from_str("ticks: 'on'\n").unwrap(),
        )
        .unwrap();

        // Configuring valid llm.screening with resolved secret passes validation.
        super::super::set_secret(&home, "TEST_SCR", "secret-val").unwrap();
        let rev = super::super::revision(&home, &Layer::Global).unwrap();
        super::super::patch(
            &home,
            &Layer::Global,
            &rev,
            &serde_yaml_ng::from_str(
                "llm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: m\n      api_key: '${TEST_SCR}'\n",
            )
            .unwrap(),
        )
        .unwrap();
        assert!(validate(&home, &Layer::Global).unwrap().is_empty());

        // Removing llm.screening while a published project has modules.todos on is refused.
        let rev = super::super::revision(&home, &Layer::Global).unwrap();
        let err = super::super::patch(
            &home,
            &Layer::Global,
            &rev,
            &serde_yaml_ng::from_str("llm: null\n").unwrap(),
        )
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)), "{err:?}");
    }

    #[test]
    fn company_connector_patch_succeeds_without_nats_while_validate_reports_transport_finding() {
        use std::os::unix::fs::PermissionsExt as _;
        crate::config::_connectors::install_fixture();
        crate::config::_runtime::install_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        std::fs::create_dir_all(home.root()).unwrap();
        std::fs::write(
            home.global_config(),
            format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\n"),
        )
        .unwrap();
        let company = crate::ids::ProjectSlug::parse("acme").unwrap();
        let company_dir = home.company_dir(&company);
        std::fs::create_dir_all(&company_dir).unwrap();
        std::fs::write(
            company_dir.join(super::super::COMPANY_DOCUMENT),
            format!(
                "schema_version: {}\ncompany: acme\n",
                super::super::COMPANY_SCHEMA_VERSION
            ),
        )
        .unwrap();
        let connector_yaml = "connectors:\n  slack:\n    kind: slack\n    handle: '@acme'\n    app_token: '${SLACK_APP}'\n    bot_token: '${SLACK_BOT}'\n";
        let layer = Layer::company(company.clone());

        // `config patch --company` succeeds without global `nats` (deadlock-free onboarding).
        let rev = super::super::revision(&home, &layer).unwrap();
        let secrets = home.company_secrets_file(&company);
        std::fs::write(&secrets, "SLACK_APP=xapp-1\nSLACK_BOT=xoxb-1\n").unwrap();
        std::fs::set_permissions(&secrets, std::fs::Permissions::from_mode(0o600)).unwrap();
        super::super::patch(
            &home,
            &layer,
            &rev,
            &serde_yaml_ng::from_str(connector_yaml).unwrap(),
        )
        .unwrap();

        // `config validate --company` reports missing global `nats` with `instrukt install` door.
        let findings = validate(&home, &layer).unwrap();
        let transport_finding = findings
            .iter()
            .find(|f| f.kind == FindingKind::ConnectorsNeedTransport && f.key == "connectors")
            .unwrap_or_else(|| {
                panic!("expected ConnectorsNeedTransport finding, got: {findings:?}")
            });
        insta::assert_snapshot!(
            transport_finding.message,
            @"company `acme` declares connectors and needs local messaging transport (`nats`), which is not declared in the global layer; run `instrukt install`"
        );

        // Once global `nats` is declared, the transport finding clears.
        std::fs::write(
            home.global_config(),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nnats:\n  local: {{url: 'nats://127.0.0.1:4222', owned: true}}\n  seed: '${{INSTRUKT_NATS_SEED}}'\n"
            ),
        )
        .unwrap();
        let findings = validate(&home, &layer).unwrap();
        assert!(
            !findings
                .iter()
                .any(|f| f.kind == FindingKind::ConnectorsNeedTransport),
            "unexpected transport finding after adding nats: {findings:?}"
        );
    }
}
