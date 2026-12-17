//! GitHub App authentication: the test Apps' keys, App JWT validation, and
//! the clock GitHub judges tokens by. Installation tokens are looked up,
//! checked for expiry and authorized per endpoint where requests are served
//! (`_serve`).

use serde_json::{Value, json};

use super::_model::actor;
use super::{FixtureError, Result, failure};
use std::path::Path;

pub(super) fn app_login(id: u64) -> &'static str {
    match id {
        2 => "instruktai-author[bot]",
        3 => "instruktai-reviewer[bot]",
        _ => "instruktai[bot]",
    }
}

/// Publicly committed RSA fixtures used only by the isolated fake App.
fn test_keys() -> (&'static str, &'static str) {
    (
        include_str!("fixtures/test-app-private.pem"),
        include_str!("fixtures/test-app-public.pem"),
    )
}
pub(super) fn jwt_app(authorization: &str, now: jiff::Timestamp) -> Option<u64> {
    let jwt = authorization.strip_prefix("Bearer ")?;
    let mut validation = jsonwebtoken::Validation::new(jsonwebtoken::Algorithm::RS256);
    validation.validate_exp = false;
    let claims = jsonwebtoken::decode::<Value>(
        jwt,
        &jsonwebtoken::DecodingKey::from_rsa_pem(test_keys().1.as_bytes()).ok()?,
        &validation,
    )
    .ok()?
    .claims;
    let issued = claims["iat"].as_i64()?;
    let expires = claims["exp"].as_i64()?;
    let within = |base: i64| {
        issued <= base
            && issued >= base - 660
            && expires > base
            && expires <= base + 600
            && expires > issued
            && expires - issued <= 660
    };
    let system = jiff::Timestamp::now().as_second();
    if !within(now.as_second()) && !within(system) {
        return None;
    }
    claims["iss"]
        .as_u64()
        .or_else(|| claims["iss"].as_str()?.parse::<u64>().ok())
        .filter(|id| (1..=3).contains(id))
}

pub fn configure_apps_at(
    user_home: &Path,
    instrukt_home: &Path,
    api: &str,
    clock: &Path,
) -> Result<()> {
    instrukt_core::fsx::write(
        user_home.join(".fake-github-clock"),
        clock
            .to_str()
            .ok_or(FixtureError::Invalid("non-UTF8 clock path"))?,
    )
    .map_err(failure("write clock pointer"))?;
    let file = instrukt_home.join("instrukt.yaml");
    let mut layer: serde_yaml_ng::Value = match std::fs::read_to_string(&file) {
        Ok(contents) => serde_yaml_ng::from_str(&contents).map_err(failure("read global YAML"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_yaml_ng::to_value(
            json!({"schema_version": instrukt_core::config::GLOBAL_SCHEMA_VERSION}),
        )
        .map_err(failure("initialize global YAML"))?,
        Err(error) => return Err(failure("read global config")(error)),
    };
    let mut profiles = serde_json::Map::new();
    for (id, name) in [(1, "project"), (2, "author"), (3, "reviewer")] {
        let login = app_login(id);
        let mut bot = actor(login);
        bot.as_object_mut()
            .ok_or(FixtureError::Invalid("expected App actor object"))?
            .remove("type");
        profiles.insert(name.into(),json!({"app_id":id,"slug":login.trim_end_matches("[bot]"),"bot":bot,"private_key":"${TEST_APP_KEY}"}));
    }
    let global = layer
        .as_mapping_mut()
        .ok_or(FixtureError::Invalid("expected global mapping"))?;
    let github = global
        .entry("github".into())
        .or_insert_with(|| serde_yaml_ng::Value::Mapping(Default::default()))
        .as_mapping_mut()
        .ok_or(FixtureError::Invalid("expected github mapping"))?;
    github.insert("api_url".into(), api.into());
    github.insert("project_app".into(), "project".into());
    github.insert(
        "apps".into(),
        serde_yaml_ng::to_value(profiles).map_err(failure("serialize App profiles"))?,
    );
    instrukt_core::fsx::write(
        file,
        serde_yaml_ng::to_string(&layer).map_err(failure("serialize global config"))?,
    )
    .map_err(failure("write global config"))?;
    let home = instrukt_core::home::Home::at_user_home(
        instrukt_home
            .parent()
            .ok_or(FixtureError::Invalid("missing home parent"))?
            .to_path_buf(),
    );
    instrukt_core::config::set_secret(&home, "TEST_APP_KEY", test_keys().0)
        .map_err(failure("set fixture key"))
}

/// Resolve the same clock reference as the client on every request.
pub(super) fn auth_time(file: &Path) -> Result<jiff::Timestamp> {
    let value = std::fs::read_to_string(file).map_err(failure("read App clock"))?;
    if value == "system" {
        Ok(jiff::Timestamp::now())
    } else if let Some(clock) = value.strip_prefix('@') {
        std::fs::read_to_string(clock)
            .map_err(failure("read referenced clock"))?
            .trim()
            .parse()
            .map_err(failure("parse referenced clock"))
    } else {
        value.parse().map_err(failure("parse App clock"))
    }
}
pub fn sync_auth_clock(home: &Path, now: Option<&str>) -> Result<()> {
    let file = match std::fs::read_to_string(home.join(".fake-github-clock")) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(failure("read clock pointer")(error)),
    };
    if Path::new(&file)
        .try_exists()
        .map_err(failure("locate App clock"))?
    {
        // Replaced whole, so the fake's reader never finds it half written.
        let next = format!("{file}.next");
        instrukt_core::fsx::write(&next, now.unwrap_or("system"))
            .map_err(failure("write App clock"))?;
        instrukt_core::fsx::rename(&next, &file).map_err(failure("replace App clock"))?;
    }
    Ok(())
}
