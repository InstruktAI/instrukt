//! T3 `server.getConfig` snapshot decoding, provider readiness translation,
//! and configured agent runtime home discovery.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use instrukt_core::config::{Env, HarnessKind};
use instrukt_core::home::Home;
use instrukt_core::ids::ProviderInstanceId;
use instrukt_core::interfaces::{ConfiguredInstance, InstructionAssurance, InstructionHomeSource};
use instrukt_runtime::{ProviderFacts, ProviderSnapshot, ReportedModel, RuntimeError, UsageWindow};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::json;

use super::_rpc::{RpcFailure, Token, rpc_within};
use super::{ReadTokenLease, TIMEOUT, refused, server_endpoint};

#[derive(Deserialize)]
pub(super) struct Snapshot {
    providers: Vec<Provider>,
    settings: Settings,
    #[serde(default)]
    pub(super) environment: serde_json::Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    #[serde(default)]
    provider_instances: BTreeMap<ProviderInstanceId, InstanceSettings>,
}

#[derive(Deserialize)]
struct InstanceSettings {
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    environment: Vec<Variable>,
    #[serde(default)]
    config: serde_json::Value,
}

fn enabled_by_default() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Variable {
    name: String,
    #[serde(default)]
    value: serde_json::Value,
    #[serde(default)]
    sensitive: bool,
    #[serde(default)]
    value_redacted: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimePaths {
    home_path: String,
    #[serde(default)]
    shadow_home_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    instance_id: ProviderInstanceId,
    driver: String,
    enabled: bool,
    installed: bool,
    status: Status,
    auth: Auth,
    #[serde(default, deserialize_with = "present")]
    availability: Option<Available>,
    #[serde(default, deserialize_with = "present")]
    unavailable_reason: Option<String>,
    models: Vec<Model>,
    #[serde(default, deserialize_with = "present")]
    usage_limits: Option<Usage>,
    #[serde(default, deserialize_with = "present")]
    runtime_paths: Option<RuntimePaths>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ready,
    Warning,
    Error,
    Disabled,
}

#[derive(Deserialize)]
struct Auth {
    status: AuthStatus,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum AuthStatus {
    Authenticated,
    Unauthenticated,
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Available {
    Available,
    Unavailable,
}

#[derive(Deserialize)]
struct Model {
    slug: String,
    #[serde(default)]
    aliases: Vec<String>,
}

#[derive(Deserialize)]
struct Usage {
    windows: Vec<Window>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    id: String,
    used_percent: f64,
    #[serde(default, deserialize_with = "present")]
    resets_at: Option<Timestamp>,
}

fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

pub(super) fn read_rpc(endpoint: &url::Url, token: &str) -> Result<Snapshot, RpcFailure> {
    let value = rpc_within(
        endpoint,
        token,
        "server.getConfig",
        "readiness",
        json!({}),
        TIMEOUT,
        &mut || Ok(()),
    )?;
    let snapshot: Snapshot = serde_json::from_value(value)
        .map_err(|_| RpcFailure::ServerExit(refused("unrecognized provider snapshot shape")))?;
    let mut ids = BTreeSet::new();
    for provider in &snapshot.providers {
        if provider.driver.is_empty()
            || !ids.insert(&provider.instance_id)
            || provider.models.iter().any(|m| m.slug.is_empty())
            || provider.usage_limits.as_ref().is_some_and(|usage| {
                usage.windows.iter().any(|window| {
                    window.id.is_empty()
                        || !window.used_percent.is_finite()
                        || !(0.0..=100.0).contains(&window.used_percent)
                })
            })
        {
            return Err(RpcFailure::ServerExit(refused(
                "invalid provider snapshot facts",
            )));
        }
    }
    Ok(snapshot)
}

pub(super) fn acquire(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
) -> Result<Snapshot, RuntimeError> {
    let endpoint = server_endpoint(home, env)?;
    if let Some(lease) = lease {
        let token = lease.get_or_issue(TIMEOUT)?;
        return match read_rpc(&endpoint, &token.secret) {
            Ok(snapshot) => Ok(snapshot),
            Err(RpcFailure::Unauthorized(_)) => {
                lease.invalidate_if_matching(&token.secret);
                let fresh = lease.get_or_issue(TIMEOUT)?;
                read_rpc(&endpoint, &fresh.secret).map_err(|err| err.into_dispatch().into_inner())
            }
            Err(err) => Err(err.into_dispatch().into_inner()),
        };
    }
    let token = Token::issue()?;
    let result = read_rpc(&endpoint, &token.secret).map_err(|err| err.into_dispatch().into_inner());
    let cleanup = token.revoke();
    match (result, cleanup) {
        (Ok(snapshot), Ok(())) => Ok(snapshot),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error),
        (Err(_), Err(_)) => Err(refused(
            "snapshot read and readiness token revocation both failed",
        )),
    }
}

pub(crate) fn snapshot(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
) -> Result<ProviderSnapshot, RuntimeError> {
    Ok(translate(acquire(home, env, lease)?))
}

pub(crate) fn configured(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
) -> Result<Vec<ConfiguredInstance>, RuntimeError> {
    Ok(configured_instances(
        acquire(home, env, lease)?,
        home.machine_user_home(),
        env,
    ))
}

fn kind(driver: &str) -> Option<HarnessKind> {
    match driver {
        "claudeAgent" => Some(HarnessKind::Claude),
        "codex" => Some(HarnessKind::Codex),
        "antigravity" => Some(HarnessKind::Antigravity),
        "cursor" => Some(HarnessKind::Cursor),
        "grok" => Some(HarnessKind::Grok),
        "fx" => Some(HarnessKind::Fx),
        "opencode" => Some(HarnessKind::OpenCode),
        "kiro" => Some(HarnessKind::Kiro),
        "pi" => Some(HarnessKind::Pi),
        "muse" => Some(HarnessKind::Muse),
        "acpRegistry" => Some(HarnessKind::AcpRegistry),
        _ => None,
    }
}

fn scoped_family(id: &str) -> Option<String> {
    id.strip_prefix("seven_day_")
        .filter(|name| !name.is_empty())
        .map(str::to_lowercase)
}

fn unavailable(provider: &Provider) -> Option<String> {
    if !provider.enabled || matches!(provider.status, Status::Disabled) {
        return Some("instance disabled".into());
    }
    if !provider.installed {
        return Some("harness not installed".into());
    }
    if matches!(provider.auth.status, AuthStatus::Unauthenticated) {
        return Some("instance unauthenticated".into());
    }
    if matches!(provider.availability, Some(Available::Unavailable)) {
        return Some(
            provider
                .unavailable_reason
                .clone()
                .unwrap_or_else(|| "provider unavailable".into()),
        );
    }
    if matches!(provider.status, Status::Error) {
        return Some("provider status error".into());
    }
    if provider.driver == "claudeAgent"
        && matches!(provider.status, Status::Warning)
        && matches!(provider.auth.status, AuthStatus::Unknown)
    {
        return Some("Claude authentication probe failed or incomplete".into());
    }
    None
}

fn configured_instances(source: Snapshot, user_home: &Path, env: &Env) -> Vec<ConfiguredInstance> {
    let mut settings = source.settings.provider_instances;
    source
        .providers
        .into_iter()
        .filter_map(|provider| {
            let instance = settings.remove(&provider.instance_id);
            let enabled = instance
                .as_ref()
                .map_or(provider.enabled, |settings| settings.enabled);
            if !enabled {
                return None;
            }
            let driver = instrukt_core::docs::AgentCli::named(&provider.driver)?;
            let runtime = if driver.name() == "claudeAgent" {
                "claude".to_owned()
            } else {
                driver.name().to_owned()
            };
            let read = Instance {
                settings: instance.as_ref(),
                user_home,
            };
            let (variable, default) = match provider.driver.as_str() {
                "codex" => (Some("CODEX_HOME"), Some(".codex")),
                "claudeAgent" => (Some("CLAUDE_CONFIG_DIR"), Some(".claude")),
                "opencode" => (Some("OPENCODE_CONFIG_DIR"), Some(".config/opencode")),
                "fx" => (Some("FX_HOME"), Some(".fx")),
                "kiro" => (Some("KIRO_HOME"), Some(".kiro")),
                "pi" => (Some("PI_CODING_AGENT_DIR"), Some(".pi/agent")),
                "cursor" => (None, Some(".cursor")),
                "grok" => (None, Some(".grok")),
                "antigravity" => (None, Some(".gemini")),
                _ => (None, None),
            };
            let native_runtime = default.map(|_| runtime.clone());
            let mut home = None;
            let mut opaque = match provider.driver.as_str() {
                "codex" if provider.runtime_paths.is_none() => {
                    read.opaque_config("homePath") || read.opaque_config("shadowHomePath")
                }
                "claudeAgent" => read.opaque_config("homePath"),
                _ => false,
            };
            let mut link_folders = Vec::new();
            let registry_agent = (runtime == "acpRegistry")
                .then(|| read.text("agentId").map(str::to_owned))
                .flatten();
            if runtime == "codex" {
                if let Some(paths) = &provider.runtime_paths {
                    home = read.path(&paths.home_path);
                    link_folders
                        .extend(paths.shadow_home_path.as_deref().and_then(|p| read.path(p)));
                } else {
                    home = read.config("homePath");
                    link_folders.extend(read.config("shadowHomePath"));
                }
            } else if provider.driver == "claudeAgent" {
                home = read.config("homePath");
            }
            if home.is_none()
                && !opaque
                && let Some(name) = variable
            {
                let instance_allowed = runtime != "codex" || link_folders.is_empty();
                let selected = instance_allowed
                    .then(|| {
                        read.settings
                            .and_then(|s| s.environment.iter().rev().find(|v| v.name == name))
                    })
                    .flatten();
                if let Some(value) = selected {
                    opaque = value.sensitive || value.value_redacted || !value.value.is_string();
                    if !opaque {
                        home = value.value.as_str().and_then(|v| read.path(v));
                    }
                } else {
                    home = env.get(name).and_then(|value| {
                        if matches!(runtime.as_str(), "codex" | "claude") {
                            let value = value.trim();
                            (!value.is_empty()).then(|| PathBuf::from(value))
                        } else {
                            read.path(value)
                        }
                    });
                }
            }
            let home_source = if opaque || default.is_none() {
                InstructionHomeSource::Unknown
            } else if home.is_some() {
                InstructionHomeSource::NativeVariable
            } else {
                InstructionHomeSource::Default
            };
            if home.is_none() && !opaque {
                home = default.map(|p| user_home.join(p));
            }
            let mut assurance = Vec::new();
            if matches!(runtime.as_str(), "claude" | "fx")
                && home_source == InstructionHomeSource::NativeVariable
            {
                assurance.push(InstructionAssurance::InstructionRelocationUnverified);
            }
            if runtime == "antigravity"
                || (runtime == "grok"
                    && read
                        .variable("GROK_HOME")
                        .as_ref()
                        .zip(home.as_ref())
                        .is_some_and(|(actual, target)| actual != target))
            {
                assurance.push(InstructionAssurance::RuntimeHomeDiffers);
            }
            let unknown_home = home
                .iter()
                .chain(&link_folders)
                .find(|path| path.is_relative())
                .cloned();
            if unknown_home.is_some() {
                home = None;
                link_folders.clear();
            }
            Some(ConfiguredInstance {
                instance: provider.instance_id,
                runtime,
                native_runtime,
                registry_agent,
                home,
                link_folders,
                unknown_home,
                home_source,
                assurance,
            })
        })
        .collect()
}

struct Instance<'a> {
    settings: Option<&'a InstanceSettings>,
    user_home: &'a Path,
}

impl Instance<'_> {
    fn text(&self, key: &str) -> Option<&str> {
        self.settings?.config.get(key)?.as_str()
    }

    fn opaque_config(&self, key: &str) -> bool {
        self.settings
            .and_then(|settings| settings.config.get(key))
            .is_some_and(|value| !value.is_string())
    }

    fn config(&self, key: &str) -> Option<PathBuf> {
        self.path(self.text(key)?)
    }

    fn variable(&self, name: &str) -> Option<PathBuf> {
        let variable = self
            .settings?
            .environment
            .iter()
            .rev()
            .find(|variable| variable.name == name)?;
        if variable.sensitive || variable.value_redacted {
            return None;
        }
        self.path(variable.value.as_str()?)
    }

    fn path(&self, value: &str) -> Option<PathBuf> {
        let value = value.trim();
        match value.strip_prefix('~') {
            _ if value.is_empty() => None,
            Some("") => Some(self.user_home.to_path_buf()),
            Some(rest) if rest.starts_with('/') => {
                Some(self.user_home.join(rest.trim_start_matches('/')))
            }
            _ => Some(PathBuf::from(value)),
        }
    }
}

pub(super) fn translate(source: Snapshot) -> ProviderSnapshot {
    ProviderSnapshot {
        native_picks: vec!["auto".into(), "default".into()],
        providers: source
            .providers
            .into_iter()
            .map(|provider| {
                let unavailable_reason = unavailable(&provider);
                ProviderFacts {
                    kind: kind(&provider.driver),
                    instance: provider.instance_id,
                    unavailable_reason,
                    models: provider
                        .models
                        .into_iter()
                        .map(|model| ReportedModel {
                            name: model.slug,
                            aliases: model.aliases,
                        })
                        .collect(),
                    usage: provider
                        .usage_limits
                        .into_iter()
                        .flat_map(|usage| usage.windows)
                        .map(|window| UsageWindow {
                            model_family: scoped_family(&window.id),
                            id: window.id,
                            used_percent: window.used_percent,
                            resets_at: window.resets_at,
                        })
                        .collect(),
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use instrukt_core::ids::ProviderInstanceId;
    use instrukt_core::interfaces::ConfiguredInstance;
    use serde_json::json;

    use super::{Snapshot, configured_instances, translate};

    fn provider(id: &str, driver: &str, enabled: bool) -> serde_json::Value {
        json!({"instanceId":id,"driver":driver,"enabled":enabled,"installed":true,
            "status":if enabled {"ready"} else {"disabled"},"auth":{"status":"unknown"},
            "checkedAt":"2026-11-19T10:00:00.000Z","models":[]})
    }

    fn variable(name: &str, value: &str) -> serde_json::Value {
        json!({"name":name,"value":value,"sensitive":false})
    }

    #[test]
    fn incomplete_claude_auth_probe_is_unavailable() {
        let mut facts = provider("claudeAgent", "claudeAgent", true);
        facts["status"] = json!("warning");
        let snapshot =
            serde_json::from_value(json!({"providers": [facts], "settings": {}})).unwrap();
        assert!(
            translate(snapshot).providers[0]
                .unavailable_reason
                .is_some()
        );
    }

    #[test]
    fn an_instance_without_its_harness_is_unavailable() {
        let mut facts = provider("codex", "codex", true);
        facts["installed"] = json!(false);
        let snapshot =
            serde_json::from_value(json!({"providers": [facts], "settings": {}})).unwrap();
        assert!(
            translate(snapshot).providers[0]
                .unavailable_reason
                .is_some()
        );
    }

    #[test]
    fn a_usage_window_names_the_one_model_family_it_is_limited_to() {
        let mut facts = provider("claudeAgent", "claudeAgent", true);
        facts["usageLimits"] = json!({"windows": [
            {"id": "five_hour", "usedPercent": 40},
            {"id": "seven_day_fable", "usedPercent": 100, "resetsAt": "2099-01-01T00:00:00Z"},
        ]});
        let snapshot =
            serde_json::from_value(json!({"providers": [facts], "settings": {}})).unwrap();
        let usage = &translate(snapshot).providers[0].usage;
        let families: Vec<_> = usage.iter().map(|w| w.model_family.as_deref()).collect();
        assert_eq!(families, [None, Some("fable")]);
        assert_eq!(usage[0].resets_at, None);
        assert_eq!(usage[1].resets_at, "2099-01-01T00:00:00Z".parse().ok());
        assert!((usage[1].used_percent - 100.0).abs() < f64::EPSILON);
    }

    #[test]
    fn ready_codex_with_unknown_openai_auth_is_available() {
        let facts = provider("codex", "codex", true);
        let snapshot =
            serde_json::from_value(json!({"providers": [facts], "settings": {}})).unwrap();
        assert!(
            translate(snapshot).providers[0]
                .unavailable_reason
                .is_none()
        );
    }

    #[test]
    fn configured_instances_carry_the_homes_the_adapter_resolves() {
        let mut managed = provider("codex-managed", "codex", true);
        managed["runtimePaths"] =
            json!({"homePath":"/srv/t3/codex","shadowHomePath":"/srv/t3/codex-auth"});
        let value = json!({
            "providers": [
                provider("codex", "codex", true),
                provider("claudeAgent", "claudeAgent", true),
                provider("pi-work", "pi", true),
                provider("opencode", "opencode", true),
                provider("kiro", "kiro", false),
                provider("acp-gemini", "acpRegistry", true),
                provider("claude-secret", "claudeAgent", true),
                provider("codex-overlay", "codex", true),
                provider("codex-overlay-env", "codex", true),
                managed,
                provider("cursor", "cursor", true),
                provider("grok", "grok", true),
                provider("antigravity", "antigravity", true),
                provider("future", "FutureHarness", true),
                provider("opencode-xdg", "opencode", true),
                provider("pi-empty", "pi", true),
                provider("unrecognised-claude", "claude", true),
            ],
            "settings": {"providerInstances": {
                "pi-work": {"driver":"pi","enabled":true,
                    "environment":[variable("PI_CODING_AGENT_DIR","~/agents/pi")]},
                "opencode": {"driver":"opencode","enabled":true,"environment":[
                    variable("XDG_CONFIG_HOME","/srv/xdg"),
                    variable("OPENCODE_CONFIG_DIR","/srv/opencode")]},
                "kiro": {"driver":"kiro","enabled":false,
                    "environment":[variable("KIRO_HOME","/srv/kiro")]},
                "acp-gemini": {"driver":"acpRegistry","config":{"agentId":"gemini"}},
                "claude-secret": {"driver":"claudeAgent","environment":[
                    {"name":"CLAUDE_CONFIG_DIR","value":"","sensitive":true,"valueRedacted":true}]},
                "codex-overlay": {"driver":"codex","config":{
                    "homePath":"/srv/codex","shadowHomePath":"/srv/codex-personal"}},
                "codex-overlay-env": {"driver":"codex",
                    "environment":[variable("CODEX_HOME","/srv/env-codex")],
                    "config":{"homePath":"","shadowHomePath":"/srv/codex-work"}},
                "codex-managed": {"driver":"codex","config":{"setupMode":"managed"}},
                "grok": {"driver":"grok","environment":[variable("HOME","/must-not-use"), variable("GROK_HOME","/srv/grok")]},
                "opencode-xdg": {"driver":"opencode","environment":[variable("XDG_CONFIG_HOME","/must-not-use")]},
                "pi-empty": {"driver":"pi","environment":[variable("PI_CODING_AGENT_DIR", "")]},
            }},
        });
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        let instances = configured_instances(
            snapshot,
            Path::new("/home/user"),
            &instrukt_core::config::Env::from_pairs([
                ("CODEX_HOME", "/srv/inherited-codex"),
                ("CLAUDE_CONFIG_DIR", "/srv/inherited-claude"),
                ("OPENCODE_CONFIG_DIR", "/srv/inherited-opencode"),
                ("HOME", "/must-not-use"),
                ("PI_CODING_AGENT_DIR", "/srv/inherited-pi"),
            ]),
        );
        let instance = |id: &str,
                        runtime: &str,
                        registry_agent: Option<&str>,
                        home: Option<&str>,
                        link_folders: &[&str]| ConfiguredInstance {
            instance: ProviderInstanceId::parse(id).unwrap(),
            runtime: runtime.into(),
            native_runtime: if id == "unrecognised-claude"
                || matches!(runtime, "acpRegistry" | "FutureHarness")
            {
                None
            } else {
                Some(runtime.into())
            },
            registry_agent: registry_agent.map(str::to_owned),
            home: home.map(PathBuf::from).or_else(|| match runtime {
                "codex" => Some(PathBuf::from("/home/user/.codex")),
                "claude" if !matches!(id, "claude-secret" | "unrecognised-claude") => {
                    Some(PathBuf::from("/home/user/.claude"))
                }
                _ => None,
            }),
            link_folders: link_folders.iter().map(PathBuf::from).collect(),
            unknown_home: None,
            home_source: if matches!(id, "claude-secret" | "unrecognised-claude")
                || matches!(runtime, "acpRegistry" | "FutureHarness")
            {
                instrukt_core::interfaces::InstructionHomeSource::Unknown
            } else if id == "pi-empty" || matches!(runtime, "cursor" | "grok" | "antigravity") {
                instrukt_core::interfaces::InstructionHomeSource::Default
            } else if home.is_some() {
                instrukt_core::interfaces::InstructionHomeSource::NativeVariable
            } else {
                instrukt_core::interfaces::InstructionHomeSource::Default
            },
            assurance: if matches!(runtime, "grok" | "antigravity") {
                vec![instrukt_core::interfaces::InstructionAssurance::RuntimeHomeDiffers]
            } else if runtime == "claude" && home.is_some() {
                vec![instrukt_core::interfaces::InstructionAssurance::InstructionRelocationUnverified]
            } else {
                vec![]
            },
        };
        assert_eq!(
            instances,
            vec![
                instance("codex", "codex", None, Some("/srv/inherited-codex"), &[]),
                instance(
                    "claudeAgent",
                    "claude",
                    None,
                    Some("/srv/inherited-claude"),
                    &[]
                ),
                instance("pi-work", "pi", None, Some("/home/user/agents/pi"), &[]),
                instance("opencode", "opencode", None, Some("/srv/opencode"), &[]),
                instance("acp-gemini", "acpRegistry", Some("gemini"), None, &[]),
                instance("claude-secret", "claude", None, None, &[]),
                instance(
                    "codex-overlay",
                    "codex",
                    None,
                    Some("/srv/codex"),
                    &["/srv/codex-personal"],
                ),
                instance(
                    "codex-overlay-env",
                    "codex",
                    None,
                    Some("/srv/inherited-codex"),
                    &["/srv/codex-work"]
                ),
                instance(
                    "codex-managed",
                    "codex",
                    None,
                    Some("/srv/t3/codex"),
                    &["/srv/t3/codex-auth"],
                ),
                instance("cursor", "cursor", None, Some("/home/user/.cursor"), &[]),
                instance("grok", "grok", None, Some("/home/user/.grok"), &[]),
                instance(
                    "antigravity",
                    "antigravity",
                    None,
                    Some("/home/user/.gemini"),
                    &[]
                ),
                instance("future", "FutureHarness", None, None, &[]),
                instance(
                    "opencode-xdg",
                    "opencode",
                    None,
                    Some("/srv/inherited-opencode"),
                    &[]
                ),
                instance("pi-empty", "pi", None, Some("/home/user/.pi/agent"), &[]),
                instance("unrecognised-claude", "claude", None, None, &[]),
            ]
        );
    }

    #[test]
    fn a_home_named_relative_to_t3s_own_working_directory_is_not_known() {
        let value = json!({
            "providers": [
                provider("codex-relative", "codex", true),
                provider("codex-dot", "codex", true),
                provider("codex-shadow", "codex", true),
            ],
            "settings": {"providerInstances": {
                "codex-relative": {"driver":"codex","config":{"homePath":"contract-codex-shared"}},
                "codex-dot": {"driver":"codex","config":{"homePath":"."}},
                "codex-shadow": {"driver":"codex","config":{
                    "homePath":"/srv/codex","shadowHomePath":"overlay"}},
            }},
        });
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        let unknown = |id: &str, path: &str| ConfiguredInstance {
            instance: ProviderInstanceId::parse(id).unwrap(),
            runtime: "codex".into(),
            native_runtime: Some("codex".into()),
            registry_agent: None,
            home: None,
            link_folders: Vec::new(),
            unknown_home: Some(PathBuf::from(path)),
            home_source: instrukt_core::interfaces::InstructionHomeSource::NativeVariable,
            assurance: vec![],
        };
        assert_eq!(
            configured_instances(
                snapshot,
                Path::new("/home/user"),
                &instrukt_core::config::Env::default()
            ),
            vec![
                unknown("codex-relative", "contract-codex-shared"),
                unknown("codex-dot", "."),
                unknown("codex-shadow", "overlay"),
            ]
        );
    }

    #[test]
    fn an_instance_t3_failed_to_create_is_still_configured_by_its_settings() {
        let mut failed = provider("codex-overlay", "codex", false);
        failed["unavailableReason"] = json!(
            "Driver 'codex' failed to create instance: Cannot create Codex shadow home entry 'AGENTS.md'"
        );
        let value = json!({
            "providers": [
                failed,
                provider("claudeAgent", "claudeAgent", false),
                provider("codex-off", "codex", true),
            ],
            "settings": {"providerInstances": {
                "codex-overlay": {"driver":"codex","enabled":true,"config":{
                    "homePath":"/srv/codex","shadowHomePath":"/srv/codex-personal"}},
                "codex-off": {"driver":"codex","enabled":false},
            }},
        });
        let snapshot: Snapshot = serde_json::from_value(value).unwrap();
        assert_eq!(
            configured_instances(
                snapshot,
                Path::new("/home/user"),
                &instrukt_core::config::Env::default()
            ),
            vec![ConfiguredInstance {
                instance: ProviderInstanceId::parse("codex-overlay").unwrap(),
                runtime: "codex".into(),
                native_runtime: Some("codex".into()),
                registry_agent: None,
                home: Some(PathBuf::from("/srv/codex")),
                link_folders: vec![PathBuf::from("/srv/codex-personal")],
                unknown_home: None,
                home_source: instrukt_core::interfaces::InstructionHomeSource::NativeVariable,
                assurance: vec![],
            }]
        );
    }
}
