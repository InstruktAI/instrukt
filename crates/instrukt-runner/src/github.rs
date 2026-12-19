//! Shared GitHub / `octocrab` transport helpers.

/// Whether an [`octocrab::Error`] indicates the request could have reached the
/// wire rather than failing while building the request, authenticating locally,
/// or opening the transport connection.
pub fn octocrab_error_reached_wire(error: &octocrab::Error) -> bool {
    match error {
        octocrab::Error::JWT { .. }
        | octocrab::Error::UriParse { .. }
        | octocrab::Error::Uri { .. }
        | octocrab::Error::Installation { .. }
        | octocrab::Error::InstallationTokenInvalidAuth { .. }
        | octocrab::Error::InvalidHeaderValue { .. }
        | octocrab::Error::Http { .. }
        | octocrab::Error::Encoder { .. } => false,
        octocrab::Error::Reqwest { source, .. } => {
            instrukt_outside::http::reqwest_error_reached_wire(source)
        }
        octocrab::Error::Service { source, .. } => {
            instrukt_outside::http::error_chain_reached_wire(source.as_ref())
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octocrab_invalid_base_uri_did_not_reach_wire() {
        let Err(err) = octocrab::Octocrab::builder().base_uri("://bad uri") else {
            panic!("invalid base_uri should fail");
        };
        assert!(!octocrab_error_reached_wire(&err));
    }
}
