//! The cached sign-in token rules every `speaker_login: sign-in` call shares:
//! when an access token may be sent as it is, and the login a call carries.

use instrukt_core::ids::ProjectSlug;
use jiff::Timestamp;

use super::Login;

/// Renew cached access tokens when fewer than 60 seconds remain.
const RENEW_MARGIN_SECS: i64 = 60;

pub(super) fn is_token_fresh(expires_at: Option<&str>, now: Timestamp) -> bool {
    let Some(expires_at) = expires_at else {
        // Unknown lifetime: usable until the server answers 401.
        return true;
    };
    let Ok(expiry) = expires_at.parse::<Timestamp>() else {
        return false;
    };
    expiry.as_second() > now.as_second() + RENEW_MARGIN_SECS
}

/// Whether a cached sign-in access token may be sent as it is: its identity
/// was checked, it is fresh, and it is not the token the server just refused.
/// A different token on a retry is one another call already renewed.
pub(super) fn cached_login_usable(
    access_token: &str,
    checked: i32,
    expires_at: Option<&str>,
    rejected_access_token: Option<&str>,
    now: Timestamp,
) -> bool {
    checked != 0
        && rejected_access_token.is_none_or(|rejected| rejected != access_token)
        && is_token_fresh(expires_at, now)
}

pub(super) fn bearer_logins(server: &ProjectSlug, access_token: String) -> (Login, Vec<Login>) {
    let label = format!("<{server} sign-in login>");
    let header = Login {
        value: format!("Bearer {access_token}"),
        label: label.clone(),
    };
    let scrub_entries = vec![
        header.clone(),
        Login {
            value: access_token,
            label,
        },
    ];
    (header, scrub_entries)
}

#[cfg(test)]
mod tests {
    use super::cached_login_usable;
    use jiff::Timestamp;

    #[test]
    fn a_retry_reuses_a_checked_fresh_token_other_than_the_one_refused() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let expires = Timestamp::from_second(1_800_003_600).unwrap().to_string();

        assert!(cached_login_usable(
            "renewed",
            1,
            Some(&expires),
            Some("refused"),
            now
        ));
    }

    #[test]
    fn a_retry_does_not_reuse_the_token_the_server_refused() {
        let now = Timestamp::from_second(1_800_000_000).unwrap();
        let expires = Timestamp::from_second(1_800_003_600).unwrap().to_string();

        assert!(!cached_login_usable(
            "refused",
            1,
            Some(&expires),
            Some("refused"),
            now
        ));
    }
}
