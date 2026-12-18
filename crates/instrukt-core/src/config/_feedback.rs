//! Global product feedback configuration (`feedback` in `~/.instrukt/instrukt.yaml`)
//! (`project/instrukt/spec/feature/configuration/layered-configuration`,
//! `project/instrukt/spec/feature/runner/product-feedback`).

use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map as JsonMap, json};
use serde_yaml_ng::{Mapping, Value};

use super::_error::{ConfigError, Finding, FindingKind};
use super::_interpolate::{join, key_text};
use super::_layer::{Layer, read_usable};
use super::_llm::LlmAdmission;
use super::_nats::{NATS_KEY, NatsClusterEndpoint, NatsTransport};
use super::_notify::{Notify, parse_notify};
use super::_runtime::resolve_runtime;
use super::_schema::{KeyFinding, LayerKind, secret_reference};
use super::_secrets::{SecretSnapshot, SecretSource, SecretValue, reference};
use crate::home::Home;
use crate::machine::{MachineId, existing_machine_id};

/// Top-level global-layer key holding independent product feedback opt-ins.
pub const FEEDBACK_KEY: &str = "feedback";

/// Canonical upstream product feedback intake endpoint.
pub const UPSTREAM_FEEDBACK_URL: &str = "https://feedback.instrukt.ai/hooks/inbound/feedback";

/// Disabled sender destination value (default).
pub const FEEDBACK_OFF: &str = "off";

/// Named upstream sender destination value.
pub const FEEDBACK_UPSTREAM: &str = "upstream";

const KEY_DESTINATION: &str = "destination";
const KEY_SECRET: &str = "secret";
const KEY_RECEIVER: &str = "receiver";
const KEY_CURATION: &str = "curation";
const KEY_ENABLED: &str = "enabled";

const TOP_KEYS: [&str; 4] = [KEY_DESTINATION, KEY_SECRET, KEY_RECEIVER, KEY_CURATION];
const RECEIVER_KEYS: [&str; 2] = [KEY_ENABLED, KEY_SECRET];
const CURATION_KEYS: [&str; 1] = [KEY_ENABLED];
const REDACTED_SECRET_PLACEHOLDER: &str = "<protected-file reference>";

fn feedback_path(segments: &[&str]) -> String {
    segments
        .iter()
        .fold(FEEDBACK_KEY.to_owned(), |acc, seg| join(&acc, seg))
}

/// Validated, admitted sender configuration held solely for one outbound HTTPS
/// submission. Never implements `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct FeedbackSenderConfig {
    destination: url::Url,
    secret: Option<SecretValue>,
}

impl FeedbackSenderConfig {
    pub fn destination(&self) -> &url::Url {
        &self.destination
    }

    pub fn secret(&self) -> Option<&SecretValue> {
        self.secret.as_ref()
    }
}

impl fmt::Debug for FeedbackSenderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedbackSenderConfig")
            .field("destination", &self.destination.as_str())
            .field("secret", &self.secret)
            .finish()
    }
}

/// Validated, admitted receive-only ingress configuration for `/hooks/inbound/feedback`.
/// Never implements `Serialize`.
#[derive(Clone, PartialEq, Eq)]
pub struct FeedbackReceiverConfig {
    port: u16,
    cluster: NatsClusterEndpoint,
    secret: Option<SecretValue>,
}

impl FeedbackReceiverConfig {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn cluster(&self) -> &NatsClusterEndpoint {
        &self.cluster
    }

    pub fn secret(&self) -> Option<&SecretValue> {
        self.secret.as_ref()
    }
}

impl fmt::Debug for FeedbackReceiverConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedbackReceiverConfig")
            .field("port", &self.port)
            .field("cluster", &self.cluster.url())
            .field("secret", &self.secret)
            .finish()
    }
}

/// Validated, admitted nightly curation configuration on the reacting computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackCurationConfig {
    ingress_computer: MachineId,
    reactions_computer: MachineId,
    cluster: NatsClusterEndpoint,
}

impl FeedbackCurationConfig {
    pub fn ingress_computer(&self) -> &MachineId {
        &self.ingress_computer
    }

    pub fn reactions_computer(&self) -> &MachineId {
        &self.reactions_computer
    }

    pub fn cluster(&self) -> &NatsClusterEndpoint {
        &self.cluster
    }
}

/// Three-state admission result for an independent global `feedback` part.
#[derive(Debug, Clone)]
pub enum FeedbackAdmission<T> {
    /// Disabled by absence or explicit `off` / `enabled: false`.
    Disabled,
    /// Validated and resolved against the current machine layer and secrets file.
    Admitted(Box<T>),
    /// Enabled or malformed, with findings explaining why the part is withheld.
    Withheld(Vec<Finding>),
}

/// Whether `finding` belongs to `feedback` so global admission withholds only
/// the affected feedback part while preserving independent valid routes.
pub fn withholds_feedback(finding: &Finding) -> bool {
    finding.key == FEEDBACK_KEY
        || finding
            .key
            .strip_prefix(FEEDBACK_KEY)
            .is_some_and(|rest| rest.starts_with('.'))
}

enum FeedbackDocument {
    Disabled,
    Withheld(Vec<Finding>),
    Present {
        path: PathBuf,
        global: Value,
        map: Mapping,
    },
}

fn read_feedback_mapping(home: &Home) -> Result<FeedbackDocument, ConfigError> {
    let path = home.global_config();
    let Some(global) = read_usable(home, &Layer::Global)? else {
        return Ok(FeedbackDocument::Disabled);
    };
    let Some(raw) = global.get(FEEDBACK_KEY) else {
        return Ok(FeedbackDocument::Disabled);
    };
    let Some(map) = raw.as_mapping().cloned() else {
        return Ok(FeedbackDocument::Withheld(to_findings(
            &path,
            vec![KeyFinding::new(
                FEEDBACK_KEY,
                FindingKind::InvalidValue,
                "expected a mapping",
            )],
        )));
    };
    Ok(FeedbackDocument::Present { path, global, map })
}

/// Fresh per-operation admission for `instrukt feedback` from the machine layer,
/// bypassing any stale served generation.
pub fn inspect_global_feedback_sender(
    home: &Home,
) -> Result<FeedbackAdmission<FeedbackSenderConfig>, ConfigError> {
    let (path, map) = match read_feedback_mapping(home)? {
        FeedbackDocument::Disabled => return Ok(FeedbackAdmission::Disabled),
        FeedbackDocument::Withheld(findings) => return Ok(FeedbackAdmission::Withheld(findings)),
        FeedbackDocument::Present { path, map, .. } => (path, map),
    };
    let mut findings = Vec::new();
    let dest_path = feedback_path(&[KEY_DESTINATION]);
    let secret_path = feedback_path(&[KEY_SECRET]);
    let destination = match map.get(KEY_DESTINATION) {
        None => None,
        Some(val) => parse_destination_value(val, &dest_path, &mut findings),
    };
    let secret_ref = match map.get(KEY_SECRET) {
        None => None,
        Some(val) => parse_secret_ref(val, &secret_path, &mut findings),
    };
    let Some(destination) = destination else {
        return Ok(if findings.is_empty() {
            FeedbackAdmission::Disabled
        } else {
            FeedbackAdmission::Withheld(to_findings(&path, findings))
        });
    };
    let secret = if let Some(ref_text) = secret_ref {
        let secrets = SecretSnapshot::read(home, &SecretSource::Machine);
        resolve_bearer(&secrets, ref_text, &secret_path, &mut findings)
    } else {
        None
    };
    if !findings.is_empty() {
        return Ok(FeedbackAdmission::Withheld(to_findings(&path, findings)));
    }
    Ok(FeedbackAdmission::Admitted(Box::new(
        FeedbackSenderConfig {
            destination,
            secret,
        },
    )))
}

/// Fresh per-operation admission for `/hooks/inbound/feedback` on ingress,
/// bypassing any stale served generation.
pub fn inspect_global_feedback_receiver(
    home: &Home,
) -> Result<FeedbackAdmission<FeedbackReceiverConfig>, ConfigError> {
    let (path, global, map) = match read_feedback_mapping(home)? {
        FeedbackDocument::Disabled => return Ok(FeedbackAdmission::Disabled),
        FeedbackDocument::Withheld(findings) => return Ok(FeedbackAdmission::Withheld(findings)),
        FeedbackDocument::Present { path, global, map } => (path, global, map),
    };
    let Some(receiver_raw) = map.get(KEY_RECEIVER) else {
        return Ok(FeedbackAdmission::Disabled);
    };
    let mut findings = Vec::new();
    let receiver_path = feedback_path(&[KEY_RECEIVER]);
    let (enabled, secret_ref) = check_receiver_shape(receiver_raw, &receiver_path, &mut findings);
    if !enabled {
        return Ok(if findings.is_empty() {
            FeedbackAdmission::Disabled
        } else {
            FeedbackAdmission::Withheld(to_findings(&path, findings))
        });
    }
    let this = existing_machine_id(home).ok().flatten();
    let placement = check_receiver_prerequisites(&global, this.as_ref(), &mut findings);
    let secret = if let Some(ref_text) = secret_ref {
        let secrets = SecretSnapshot::read(home, &SecretSource::Machine);
        let receiver_secret_path = feedback_path(&[KEY_RECEIVER, KEY_SECRET]);
        resolve_bearer(&secrets, ref_text, &receiver_secret_path, &mut findings)
    } else {
        None
    };
    match (placement, findings.is_empty()) {
        (Some((port, cluster)), true) => Ok(FeedbackAdmission::Admitted(Box::new(
            FeedbackReceiverConfig {
                port,
                cluster,
                secret,
            },
        ))),
        _ => Ok(FeedbackAdmission::Withheld(to_findings(&path, findings))),
    }
}

/// Fresh per-operation admission for nightly feedback curation on the reacting
/// computer, bypassing any stale served generation.
pub fn inspect_global_feedback_curation(
    home: &Home,
) -> Result<FeedbackAdmission<FeedbackCurationConfig>, ConfigError> {
    let (path, global, map) = match read_feedback_mapping(home)? {
        FeedbackDocument::Disabled => return Ok(FeedbackAdmission::Disabled),
        FeedbackDocument::Withheld(findings) => return Ok(FeedbackAdmission::Withheld(findings)),
        FeedbackDocument::Present { path, global, map } => (path, global, map),
    };
    let Some(curation_raw) = map.get(KEY_CURATION) else {
        return Ok(FeedbackAdmission::Disabled);
    };
    let mut findings = Vec::new();
    let curation_path = feedback_path(&[KEY_CURATION]);
    let enabled = check_curation_shape(curation_raw, &curation_path, &mut findings);
    if !enabled {
        return Ok(if findings.is_empty() {
            FeedbackAdmission::Disabled
        } else {
            FeedbackAdmission::Withheld(to_findings(&path, findings))
        });
    }
    let this = existing_machine_id(home).ok().flatten();
    let placement =
        check_curation_prerequisites(home, &path, &global, this.as_ref(), &mut findings)?;
    match (placement, findings.is_empty()) {
        (Some((ingress_computer, reactions_computer, cluster)), true) => Ok(
            FeedbackAdmission::Admitted(Box::new(FeedbackCurationConfig {
                ingress_computer,
                reactions_computer,
                cluster,
            })),
        ),
        _ => Ok(FeedbackAdmission::Withheld(to_findings(&path, findings))),
    }
}

/// Validates structural shape of `feedback` at `path`.
pub(super) fn check(value: &Value, path: &str, out: &mut Vec<KeyFinding>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return;
    };
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        if !TOP_KEYS.contains(&name.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        match name.as_str() {
            KEY_DESTINATION => {
                let _ = parse_destination_value(field_value, &child, out);
            }
            KEY_SECRET => {
                let _ = parse_secret_ref(field_value, &child, out);
            }
            KEY_RECEIVER => {
                let _ = check_receiver_shape(field_value, &child, out);
            }
            KEY_CURATION => {
                let _ = check_curation_shape(field_value, &child, out);
            }
            _ => {}
        }
    }
}

fn sender_destination_configured(map: &Mapping) -> Option<&str> {
    map.get(KEY_DESTINATION)
        .and_then(Value::as_str)
        .filter(|d| *d != FEEDBACK_OFF)
}

fn enabled_submap<'a>(map: &'a Mapping, key: &str) -> Option<&'a Mapping> {
    map.get(key)
        .and_then(Value::as_mapping)
        .filter(|sub| sub.get(KEY_ENABLED).and_then(Value::as_bool) == Some(true))
}

/// Whether `feedback` enables a sender or receiver that declares a secret reference.
pub(super) fn needs_secret_snapshot(raw: &Value) -> bool {
    let Some(map) = raw.as_mapping() else {
        return false;
    };
    let sender_needs =
        sender_destination_configured(map).is_some() && map.get(KEY_SECRET).is_some();
    let receiver_needs =
        enabled_submap(map, KEY_RECEIVER).is_some_and(|r| r.get(KEY_SECRET).is_some());
    sender_needs || receiver_needs
}

/// Validates cross-key placement, transport, screening, runtime, notification,
/// and secret prerequisites for enabled `feedback` parts on the global layer.
pub(super) fn check_global_prerequisites(
    home: &Home,
    document: &Path,
    global: &Value,
    this: Option<&MachineId>,
    secrets: Option<&SecretSnapshot>,
    out: &mut Vec<KeyFinding>,
) -> Result<(), ConfigError> {
    let Some(map) = global.get(FEEDBACK_KEY).and_then(Value::as_mapping) else {
        return Ok(());
    };
    let sender_enabled =
        sender_destination_configured(map).is_some_and(|d| parse_destination_str(d).is_ok());
    if sender_enabled
        && let Some(ref_text) = map
            .get(KEY_SECRET)
            .and_then(Value::as_str)
            .filter(|s| reference(s).is_some())
        && let Some(secrets) = secrets
    {
        let secret_path = feedback_path(&[KEY_SECRET]);
        let _ = resolve_bearer(secrets, ref_text, &secret_path, out);
    }
    if let Some(receiver) = enabled_submap(map, KEY_RECEIVER) {
        let _ = check_receiver_prerequisites(global, this, out);
        if let Some(ref_text) = receiver
            .get(KEY_SECRET)
            .and_then(Value::as_str)
            .filter(|s| reference(s).is_some())
            && let Some(secrets) = secrets
        {
            let receiver_secret_path = feedback_path(&[KEY_RECEIVER, KEY_SECRET]);
            let _ = resolve_bearer(secrets, ref_text, &receiver_secret_path, out);
        }
    }
    if enabled_submap(map, KEY_CURATION).is_some() {
        let _ = check_curation_prerequisites(home, document, global, this, out)?;
    }
    Ok(())
}

/// Masks non-reference literal credentials under `feedback` and strips any
/// embedded userinfo from `feedback.destination` before display or interpolation.
pub(super) fn redact(value: &mut Value) {
    let Some(feedback) = value.get_mut(FEEDBACK_KEY).and_then(Value::as_mapping_mut) else {
        return;
    };
    mask_secret_field(feedback.get_mut(KEY_SECRET));
    if let Some(dest) = feedback.get_mut(KEY_DESTINATION)
        && let Some(raw) = dest.as_str()
        && let Some(redacted) = redact_destination(raw)
    {
        *dest = Value::String(redacted);
    }
    if let Some(receiver) = feedback
        .get_mut(KEY_RECEIVER)
        .and_then(Value::as_mapping_mut)
    {
        mask_secret_field(receiver.get_mut(KEY_SECRET));
    }
}

fn mask_secret_field(slot: Option<&mut Value>) {
    if let Some(entry) = slot
        && !entry.is_null()
        && !entry.as_str().is_some_and(super::is_secret_reference)
    {
        *entry = Value::String(REDACTED_SECRET_PLACEHOLDER.into());
    }
}

fn redact_destination(raw: &str) -> Option<String> {
    if raw == FEEDBACK_OFF || raw == FEEDBACK_UPSTREAM {
        return None;
    }
    match url::Url::parse(raw) {
        Ok(mut parsed) => {
            if parsed.username().is_empty() && parsed.password().is_none() {
                return None;
            }
            if parsed.set_username("").is_err() || parsed.set_password(None).is_err() {
                return Some(REDACTED_SECRET_PLACEHOLDER.into());
            }
            Some(parsed.to_string())
        }
        Err(_) if raw.contains('@') => Some(REDACTED_SECRET_PLACEHOLDER.into()),
        Err(_) => None,
    }
}

/// JSON Schema of the global `feedback` mapping.
pub(super) fn json_schema() -> serde_json::Value {
    let receiver_props = JsonMap::from_iter([
        (
            KEY_ENABLED.into(),
            json!({
                "type": "boolean",
                "default": false,
                "description": "Enable `/hooks/inbound/feedback` on the designated ingress computer (requires distinct `ingress.reactions` and TLS-first `nats.cluster.url`).",
            }),
        ),
        (
            KEY_SECRET.into(),
            secret_reference(
                "Optional shared bearer token required on `/hooks/inbound/feedback`",
                LayerKind::Global,
            ),
        ),
    ]);
    let curation_props = JsonMap::from_iter([(
        KEY_ENABLED.into(),
        json!({
            "type": "boolean",
            "default": false,
            "description": "Enable nightly safety-screened feedback curation on the distinct reacting computer (requires TLS-first `nats.cluster.url`, admitted `llm.screening`, selected `runner.runtime`, and explicit `runner.notify`).",
        }),
    )]);
    let top_props = JsonMap::from_iter([
        (
            KEY_DESTINATION.into(),
            json!({
                "type": "string",
                "default": FEEDBACK_OFF,
                "description": format!(
                    "Sender destination: `{FEEDBACK_OFF}` (default, zero outbound traffic), `{FEEDBACK_UPSTREAM}` ({UPSTREAM_FEEDBACK_URL}), or a literal absolute HTTPS URL without userinfo, fragments, controls, or interpolation."
                ),
            }),
        ),
        (
            KEY_SECRET.into(),
            secret_reference(
                "Optional bearer token sent by `instrukt feedback` to an authenticated collector",
                LayerKind::Global,
            ),
        ),
        (
            KEY_RECEIVER.into(),
            json!({
                "type": "object",
                "additionalProperties": false,
                "description": "Receive-only ingress collector settings for `/hooks/inbound/feedback` on `ingress.computer`.",
                "properties": receiver_props,
            }),
        ),
        (
            KEY_CURATION.into(),
            json!({
                "type": "object",
                "additionalProperties": false,
                "description": "Nightly safety-screened curation settings on `ingress.reactions`.",
                "properties": curation_props,
            }),
        ),
    ]);
    json!({
        "type": "object",
        "additionalProperties": false,
        "description": "Independent global product feedback sender, ingress receiver, and nightly curation opt-ins.",
        "properties": top_props,
    })
}

fn parse_destination_value(
    value: &Value,
    path: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<url::Url> {
    let Some(raw) = value.as_str() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected `off`, `upstream`, or a literal absolute HTTPS URL",
        ));
        return None;
    };
    match parse_destination_str(raw) {
        Ok(url) => url,
        Err(message) => {
            out.push(KeyFinding::new(path, FindingKind::InvalidValue, message));
            None
        }
    }
}

/// Parses `feedback.destination`: `off` -> `Ok(None)`, `upstream` or a literal
/// absolute HTTPS URL -> `Ok(Some(Url))`. Rejects controls, whitespace,
/// interpolation tokens, userinfo, fragments, and non-HTTPS schemes before
/// URL normalization can hide them.
fn parse_destination_str(raw: &str) -> Result<Option<url::Url>, &'static str> {
    if raw == FEEDBACK_OFF {
        return Ok(None);
    }
    if raw == FEEDBACK_UPSTREAM {
        return url::Url::parse(UPSTREAM_FEEDBACK_URL)
            .map(Some)
            .map_err(|_| "invalid upstream feedback URL");
    }
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(
            "expected `off`, `upstream`, or a literal absolute HTTPS URL without whitespace or control characters",
        );
    }
    if raw.contains("${") || raw.contains('{') || raw.contains('}') {
        return Err("feedback.destination must be a literal address without interpolation");
    }
    if raw.contains('#') {
        return Err("feedback.destination must not contain a fragment");
    }
    let Some(after_scheme) = raw.strip_prefix("https://") else {
        return Err("expected `off`, `upstream`, or an absolute `https://` URL");
    };
    let authority = after_scheme.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err("feedback.destination must include a host");
    }
    if authority.contains('@') {
        return Err("feedback.destination must not embed userinfo or credentials");
    }
    let parsed = url::Url::parse(raw)
        .map_err(|_| "expected `off`, `upstream`, or a valid absolute HTTPS URL")?;
    if parsed.scheme() != "https"
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err("expected an absolute HTTPS URL with a host and no userinfo or fragment");
    }
    Ok(Some(parsed))
}

fn parse_secret_ref<'a>(
    value: &'a Value,
    path: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<&'a str> {
    let Some(raw) = value.as_str() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`",
        ));
        return None;
    };
    if reference(raw).is_none() {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "credentials must be an exact `${NAME}` secret reference into `~/.instrukt/secrets.env`; store the value with `instrukt secrets set <NAME>`",
        ));
        return None;
    }
    Some(raw)
}

fn is_valid_bearer_token(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

fn resolve_bearer(
    secrets: &SecretSnapshot,
    ref_text: &str,
    path: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<SecretValue> {
    match secrets.resolve(ref_text) {
        Ok(value) if is_valid_bearer_token(&value) => Some(SecretValue::new(value)),
        Ok(_) => {
            out.push(KeyFinding::new(
                path,
                FindingKind::InvalidValue,
                "secret must be a nonempty bearer token without whitespace or control characters",
            ));
            None
        }
        Err(error) => {
            out.push(KeyFinding::new(
                path,
                FindingKind::UnresolvedReference,
                format!("{error}; store it with `instrukt secrets set <NAME>`"),
            ));
            None
        }
    }
}

fn check_receiver_shape<'a>(
    value: &'a Value,
    path: &str,
    out: &mut Vec<KeyFinding>,
) -> (bool, Option<&'a str>) {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return (false, None);
    };
    let mut enabled = false;
    let mut secret_ref = None;
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        if !RECEIVER_KEYS.contains(&name.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        match name.as_str() {
            KEY_ENABLED => match field_value.as_bool() {
                Some(v) => enabled = v,
                None => out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    "expected true or false",
                )),
            },
            KEY_SECRET => {
                secret_ref = parse_secret_ref(field_value, &child, out);
            }
            _ => {}
        }
    }
    (enabled, secret_ref)
}

fn check_curation_shape(value: &Value, path: &str, out: &mut Vec<KeyFinding>) -> bool {
    let Some(map) = value.as_mapping() else {
        out.push(KeyFinding::new(
            path,
            FindingKind::InvalidValue,
            "expected a mapping",
        ));
        return false;
    };
    let mut enabled = false;
    for (key, field_value) in map {
        let name = key_text(key);
        let child = join(path, &name);
        if !CURATION_KEYS.contains(&name.as_str()) {
            out.push(KeyFinding::new(
                &child,
                FindingKind::UnknownKey,
                "unknown key",
            ));
            continue;
        }
        if name == KEY_ENABLED {
            match field_value.as_bool() {
                Some(v) => enabled = v,
                None => out.push(KeyFinding::new(
                    &child,
                    FindingKind::InvalidValue,
                    "expected true or false",
                )),
            }
        }
    }
    enabled
}

fn check_distinct_placement(
    global: &Value,
    key: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<(MachineId, MachineId, u16)> {
    let ingress = match super::_webhooks::ingress(global.get("ingress")) {
        Ok(ingress) => ingress,
        Err(_) => {
            out.push(KeyFinding::new(
                key,
                FindingKind::Missing,
                "requires explicit distinct `ingress.computer`, `ingress.reactions`, and `ingress.port`",
            ));
            return None;
        }
    };
    let Some(reactions) = ingress.reactions else {
        out.push(KeyFinding::new(
            key,
            FindingKind::Missing,
            "requires explicit `ingress.reactions` distinct from `ingress.computer`",
        ));
        return None;
    };
    if ingress.computer == reactions {
        out.push(KeyFinding::new(
            key,
            FindingKind::InvalidValue,
            "`ingress.computer` and `ingress.reactions` must name distinct computers for product feedback collection",
        ));
        return None;
    }
    Some((ingress.computer, reactions, ingress.port))
}

fn check_tls_cluster(
    global: &Value,
    key: &str,
    out: &mut Vec<KeyFinding>,
) -> Option<NatsClusterEndpoint> {
    let raw = global
        .get(NATS_KEY)
        .and_then(|n| n.get("cluster"))
        .and_then(|c| c.get("url"))
        .and_then(Value::as_str);
    match raw.and_then(NatsClusterEndpoint::parse) {
        Some(endpoint) if endpoint.transport() == NatsTransport::TlsFirst => Some(endpoint),
        _ => {
            out.push(KeyFinding::new(
                key,
                FindingKind::Missing,
                "requires a TLS-first (`tls://<host>:<port>`) `nats.cluster.url`",
            ));
            None
        }
    }
}

fn check_receiver_prerequisites(
    global: &Value,
    this: Option<&MachineId>,
    out: &mut Vec<KeyFinding>,
) -> Option<(u16, NatsClusterEndpoint)> {
    let key = feedback_path(&[KEY_RECEIVER, KEY_ENABLED]);
    let placement = check_distinct_placement(global, &key, out);
    let cluster = check_tls_cluster(global, &key, out);
    let (ingress_computer, _, port) = placement?;
    match this {
        Some(id) if *id == ingress_computer => {}
        Some(_) => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::InvalidValue,
                "feedback receiver may only be enabled on the designated `ingress.computer`",
            ));
            return None;
        }
        None => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::Missing,
                "machine identity is missing; cannot verify `ingress.computer` placement",
            ));
            return None;
        }
    }
    cluster.map(|endpoint| (port, endpoint))
}

fn check_curation_prerequisites(
    home: &Home,
    document: &Path,
    global: &Value,
    this: Option<&MachineId>,
    out: &mut Vec<KeyFinding>,
) -> Result<Option<(MachineId, MachineId, NatsClusterEndpoint)>, ConfigError> {
    let key = feedback_path(&[KEY_CURATION, KEY_ENABLED]);
    let placement = check_distinct_placement(global, &key, out);
    let cluster = check_tls_cluster(global, &key, out);
    let mut ok = true;
    if let Some((_, ref reactions, _)) = placement {
        match this {
            Some(id) if id == reactions => {}
            Some(_) => {
                out.push(KeyFinding::new(
                    &key,
                    FindingKind::InvalidValue,
                    "feedback curation may only be enabled on the designated `ingress.reactions` computer",
                ));
                ok = false;
            }
            None => {
                out.push(KeyFinding::new(
                    &key,
                    FindingKind::Missing,
                    "machine identity is missing; cannot verify `ingress.reactions` placement",
                ));
                ok = false;
            }
        }
    } else {
        ok = false;
    }

    match super::_llm::admit_screening_from_layer(home, document, global)? {
        LlmAdmission::Admitted(_) => {}
        LlmAdmission::Unconfigured | LlmAdmission::Withheld(_) => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::Missing,
                "requires admitted `llm.screening` endpoints for untrusted-text safety screening",
            ));
            ok = false;
        }
    }

    let runtime_name = global
        .get("runner")
        .and_then(|r| r.get("runtime"))
        .and_then(Value::as_str);
    match runtime_name {
        Some(name) if resolve_runtime(Some(name)).is_ok() => {}
        Some(_) => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::InvalidValue,
                "requires a valid compiled `runner.runtime` for curation thread launch",
            ));
            ok = false;
        }
        None => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::Missing,
                "requires a configured `runner.runtime` for curation thread launch",
            ));
            ok = false;
        }
    }

    let notify = parse_notify(global.get("runner").and_then(|r| r.get("notify")));
    match notify {
        Ok(Notify::Command(_) | Notify::Connector(_)) => {}
        Ok(Notify::Off | Notify::RuntimeDefault) | Err(_) => {
            out.push(KeyFinding::new(
                &key,
                FindingKind::Missing,
                "requires an explicit `runner.notify` command or company-connector route (`off` and unset runtime default cannot deliver a digest link)",
            ));
            ok = false;
        }
    }

    if !ok {
        return Ok(None);
    }
    Ok(placement
        .zip(cluster)
        .map(|((ingress, reactions, _), cluster)| (ingress, reactions, cluster)))
}

fn to_findings(document: &Path, key_findings: Vec<KeyFinding>) -> Vec<Finding> {
    key_findings
        .into_iter()
        .map(|finding| Finding {
            document: document.to_path_buf(),
            key: finding.key,
            kind: finding.kind,
            message: finding.message,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GLOBAL_SCHEMA_VERSION, Layer, PROJECT_SCHEMA_VERSION, validate};

    fn write_file(path: &Path, content: &str) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }

    fn write_secret(home: &Home, content: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = home.secrets_file();
        write_file(&path, content);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn set_machine_id(home: &Home, id: &str) {
        write_file(&home.machine_id_file(), id);
    }

    const INGRESS_ID: &str = "1111111111111111";
    const REACTIONS_ID: &str = "2222222222222222";

    #[test]
    fn rejects_feedback_in_project_layer() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let repo = dir.path().join("repo");
        write_file(
            &repo.join("instrukt.yaml"),
            &format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: false\nfeedback:\n  destination: upstream\n"
            ),
        );
        let findings = validate(&home, &Layer::Project(repo)).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.key == FEEDBACK_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer in project layer, got: {findings:?}"
        );
    }

    #[test]
    fn rejects_feedback_in_company_layer() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let slug = crate::ids::ProjectSlug::parse("acme").unwrap();
        write_file(
            &home.company_dir(&slug).join("company.yaml"),
            &format!(
                "schema_version: {}\ncompany: acme\nfeedback:\n  destination: upstream\n",
                crate::config::COMPANY_SCHEMA_VERSION
            ),
        );
        let findings = validate(&home, &Layer::company(slug)).unwrap();
        assert!(
            findings
                .iter()
                .any(|f| f.key == FEEDBACK_KEY && f.kind == FindingKind::NotPermittedInLayer),
            "expected NotPermittedInLayer in company home, got: {findings:?}"
        );
    }

    #[test]
    fn schema_places_feedback_only_in_global_layer() {
        let schema = crate::config::editor_schema();
        assert!(schema["properties"].get(FEEDBACK_KEY).is_none());
        let global_schema = crate::config::layer_json_schema(LayerKind::Global);
        assert!(global_schema["properties"].get(FEEDBACK_KEY).is_some());
    }

    #[test]
    fn receiver_withheld_without_distinct_reactions_and_tls_cluster() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, INGRESS_ID);
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  port: 8443\nnats:\n  cluster:\n    url: nats://cluster.example.test:4222\nfeedback:\n  receiver:\n    enabled: true\n"
            ),
        );
        let receiver = inspect_global_feedback_receiver(&home).unwrap();
        assert!(
            matches!(receiver, FeedbackAdmission::Withheld(ref f) if f.len() >= 2),
            "expected withheld receiver, got: {receiver:?}"
        );
    }

    #[test]
    fn receiver_withheld_on_reacting_computer() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, REACTIONS_ID);
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  reactions: '{REACTIONS_ID}'\n  port: 8443\nnats:\n  cluster:\n    url: tls://cluster.example.test:4222\nfeedback:\n  receiver:\n    enabled: true\n"
            ),
        );
        assert!(matches!(
            inspect_global_feedback_receiver(&home).unwrap(),
            FeedbackAdmission::Withheld(_)
        ));
    }

    #[test]
    fn curation_withheld_without_screening_runtime_or_notify() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, REACTIONS_ID);
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  reactions: '{REACTIONS_ID}'\n  port: 8443\nnats:\n  cluster:\n    url: tls://cluster.example.test:4222\nfeedback:\n  curation:\n    enabled: true\n"
            ),
        );
        let curation = inspect_global_feedback_curation(&home).unwrap();
        assert!(
            matches!(curation, FeedbackAdmission::Withheld(ref f) if f.len() >= 3),
            "expected withheld curation missing screening/runtime/notify, got: {curation:?}"
        );
    }

    #[test]
    fn curation_withheld_when_notify_is_off() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, REACTIONS_ID);
        write_secret(&home, "LLM_KEY=token\n");
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  reactions: '{REACTIONS_ID}'\n  port: 8443\nnats:\n  cluster:\n    url: tls://cluster.example.test:4222\nllm:\n  screening:\n    - url: https://screen.example.test/v1\n      model: m\n      api_key: '${{LLM_KEY}}'\nrunner:\n  runtime: t3\n  notify: 'off'\nfeedback:\n  curation:\n    enabled: true\n"
            ),
        );
        assert!(matches!(
            inspect_global_feedback_curation(&home).unwrap(),
            FeedbackAdmission::Withheld(_)
        ));
    }

    #[test]
    fn curation_admitted_with_explicit_notify_command() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, REACTIONS_ID);
        write_secret(&home, "LLM_KEY=token\n");
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  reactions: '{REACTIONS_ID}'\n  port: 8443\nnats:\n  cluster:\n    url: tls://cluster.example.test:4222\nllm:\n  screening:\n    - url: https://screen.example.test/v1\n      model: m\n      api_key: '${{LLM_KEY}}'\nrunner:\n  runtime: t3\n  notify: 'echo alert'\nfeedback:\n  curation:\n    enabled: true\n"
            ),
        );
        assert!(matches!(
            inspect_global_feedback_curation(&home).unwrap(),
            FeedbackAdmission::Admitted(_)
        ));
    }

    #[test]
    fn destination_accepts_off_upstream_and_literal_https_with_query() {
        assert_eq!(parse_destination_str(FEEDBACK_OFF).unwrap(), None);
        assert_eq!(
            parse_destination_str(FEEDBACK_UPSTREAM)
                .unwrap()
                .unwrap()
                .as_str(),
            UPSTREAM_FEEDBACK_URL
        );
        let custom = parse_destination_str("https://collector.example.test:8443/ingest?v=1&k=abc")
            .unwrap()
            .unwrap();
        assert_eq!(
            custom.as_str(),
            "https://collector.example.test:8443/ingest?v=1&k=abc"
        );
    }

    #[test]
    fn destination_rejects_non_https_and_uppercase_scheme() {
        assert!(parse_destination_str("http://127.0.0.1:8080/feedback").is_err());
        assert!(parse_destination_str("HTTPS://collector.example.test/feedback").is_err());
    }

    #[test]
    fn destination_rejects_userinfo_and_fragments() {
        assert!(
            parse_destination_str("https://user:pass@collector.example.test/feedback").is_err()
        );
        assert!(parse_destination_str("https://@collector.example.test/feedback").is_err());
        assert!(parse_destination_str("https://collector.example.test/feedback#frag").is_err());
    }

    #[test]
    fn destination_rejects_interpolation_whitespace_and_missing_host() {
        assert!(parse_destination_str("https://collector.example.test/${PATH}").is_err());
        assert!(parse_destination_str("https://collector.example.test/{project}").is_err());
        assert!(parse_destination_str("https://collector.example.test/a b").is_err());
        assert!(parse_destination_str("https://collector.example.test/a\nb").is_err());
        assert!(parse_destination_str("https:///no-host").is_err());
    }

    fn load_redaction_fixture() -> (tempfile::TempDir, crate::config::Configuration) {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, INGRESS_ID);
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  port: 8443\nfeedback:\n  destination: 'https://alice:top-secret-pw@collector.example.test/feedback'\n  secret: 'literal-sender-bearer'\n  receiver:\n    enabled: true\n    secret: 'literal-receiver-bearer'\n"
            ),
        );
        let config = crate::config::Configuration::load_global(&home).unwrap();
        (dir, config)
    }

    #[test]
    fn redacts_literal_secrets_and_destination_userinfo_in_full_config() {
        let (_dir, config) = load_redaction_fixture();
        let env = crate::config::Env::from_pairs::<_, &str, &str>([]);
        let full = serde_yaml_ng::to_string(&config.get(None, &env).unwrap()).unwrap();
        assert!(!full.contains("literal-sender-bearer"));
        assert!(!full.contains("literal-receiver-bearer"));
        assert!(!full.contains("top-secret-pw"));
    }

    #[test]
    fn redacts_literal_sender_secret_at_leaf() {
        let (_dir, config) = load_redaction_fixture();
        let env = crate::config::Env::from_pairs::<_, &str, &str>([]);
        let path = feedback_path(&[KEY_SECRET]);
        assert_eq!(
            config.get(Some(&path), &env).unwrap(),
            Value::String(REDACTED_SECRET_PLACEHOLDER.into())
        );
    }

    #[test]
    fn redacts_literal_receiver_secret_at_leaf() {
        let (_dir, config) = load_redaction_fixture();
        let env = crate::config::Env::from_pairs::<_, &str, &str>([]);
        let path = feedback_path(&[KEY_RECEIVER, KEY_SECRET]);
        assert_eq!(
            config.get(Some(&path), &env).unwrap(),
            Value::String(REDACTED_SECRET_PLACEHOLDER.into())
        );
    }

    #[test]
    fn redacts_destination_userinfo_at_leaf() {
        let (_dir, config) = load_redaction_fixture();
        let env = crate::config::Env::from_pairs::<_, &str, &str>([]);
        let path = feedback_path(&[KEY_DESTINATION]);
        assert_eq!(
            config.get(Some(&path), &env).unwrap(),
            Value::String("https://collector.example.test/feedback".into())
        );
    }

    #[test]
    fn preserves_valid_secret_reference_on_read() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, INGRESS_ID);
        write_secret(&home, "FB_SEND=ok\n");
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  port: 8443\nfeedback:\n  destination: upstream\n  secret: '${{FB_SEND}}'\n"
            ),
        );
        let config = crate::config::Configuration::load_global(&home).unwrap();
        let env = crate::config::Env::from_pairs::<_, &str, &str>([]);
        let path = feedback_path(&[KEY_SECRET]);
        assert_eq!(
            config.get(Some(&path), &env).unwrap(),
            Value::String("${FB_SEND}".into())
        );
    }

    #[test]
    fn broken_receiver_withholds_only_receiver_and_keeps_sender_admitted() {
        crate::config::install_runtime_fixture();
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        set_machine_id(&home, INGRESS_ID);
        write_secret(&home, "FB_SEND=ok\n");
        write_file(
            &home.global_config(),
            &format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\ningress:\n  computer: '{INGRESS_ID}'\n  port: 8443\nfeedback:\n  destination: upstream\n  secret: '${{FB_SEND}}'\n  receiver:\n    enabled: true\n"
            ),
        );
        let candidate = crate::config::Admitted::load(&home).unwrap();
        assert!(candidate.generation.feedback_withheld());
        assert!(!candidate.findings.is_empty());
        assert!(matches!(
            inspect_global_feedback_sender(&home).unwrap(),
            FeedbackAdmission::Admitted(_)
        ));
        assert!(matches!(
            inspect_global_feedback_receiver(&home).unwrap(),
            FeedbackAdmission::Withheld(_)
        ));
    }
}
