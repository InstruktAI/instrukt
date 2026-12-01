//! The identity of one logical Redis database, never its credentials.

use redis::{ConnectionAddr, IntoConnectionInfo};

use super::TransportError;

pub(crate) fn endpoint_identity_from_url(
    url: &str,
    scope: &'static str,
) -> Result<String, TransportError> {
    let invalid = || TransportError::Url { scope };
    let info = url.into_connection_info().map_err(|_| invalid())?;
    let redis = info.redis_settings();
    if redis.username().is_some() || redis.password().is_some() {
        return Err(invalid());
    }
    let address = match info.addr() {
        ConnectionAddr::Unix(path) => {
            let absolute = if path.is_absolute() {
                path.clone()
            } else {
                return Err(invalid());
            };
            let resolved = absolute
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(absolute.file_name())
                .map_or_else(|| absolute.clone(), |(parent, name)| parent.join(name));
            format!("unix:{}", resolved.display())
        }
        ConnectionAddr::Tcp(host, port) | ConnectionAddr::TcpTls { host, port, .. } => {
            let host = if host.eq_ignore_ascii_case("localhost") {
                "127.0.0.1".into()
            } else {
                host.to_ascii_lowercase()
            };
            format!("tcp:{host}:{port}")
        }
        _ => return Err(invalid()),
    };
    Ok(crate::events::occurrence_id(&[
        &address,
        &redis.db().to_string(),
    ]))
}
