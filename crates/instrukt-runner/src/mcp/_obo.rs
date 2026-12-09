//! Code-enforced administrator on-behalf-of (`--obo <email>`) authorization
//! and target speaker isolation for MCP access
//! (`project/instrukt/spec/feature/runner/mcp-access`, UC-MA16).
//!
//! Invariants:
//! - Only a verified active company conversation speaker with `is_admin == true`
//!   (from company's fail-closed `conversations::speaker` lookup, in either a
//!   direct message or a channel) may invoke `--obo <email>`.
//! - Authorization runs strictly before any credential lookup or server contact.
//! - The synthesized target [`Speaker`] carries only `company` and canonical
//!   `target_email` (with `is_admin: false`, `is_direct: false`, and `None`
//!   connector/conversation/message/identity) so no caller identity leaks into
//!   credential lookups or sign-in DM delivery.
use instrukt_core::ids::ProjectSlug;

use super::{Caller, McpError, Speaker, View};

/// Verified on-behalf-of attribution context for dual auditing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OboContext {
    pub company: ProjectSlug,
    pub caller_id: String,
    pub target_email: String,
}

/// Whether `speaker_login: sign-in` resolution may start a new interactive
/// browser sign-in or must strictly use an existing login (refreshing if
/// refreshable, refusing otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInMode {
    Interactive,
    ExistingOnly,
}

/// Authorize a `--obo <email>` request against the caller and resolved view.
///
/// Fails closed before any credential read or server contact whenever the
/// session is unbound, outside a company conversation turn, a direct operator
/// turn (`speaker == None`), or spoken by a non-administrator.
pub fn authorize_obo(
    caller: &Caller,
    view: &View,
    raw_email: &str,
) -> Result<(OboContext, Speaker), McpError> {
    if let Some(company) = &view.unbound {
        return Err(McpError::Unbound {
            company: company.to_string(),
        });
    }
    if caller.session.is_none() {
        return Err(McpError::OboUnauthorized {
            cause: "`--obo` requires an active company conversation session".into(),
        });
    }
    let Some(company) = view.company.as_ref() else {
        return Err(McpError::OboUnauthorized {
            cause: "`--obo` requires a company conversation session".into(),
        });
    };
    let Some(speaker) = view.speaker.as_ref() else {
        return Err(McpError::OboUnauthorized {
            cause: "`--obo` requires an addressed company member speaker turn".into(),
        });
    };
    if !speaker.is_admin {
        return Err(McpError::OboUnauthorized {
            cause: format!("speaker {speaker} is not a workspace administrator"),
        });
    }
    let target_email = canonicalize_email(raw_email)?;
    let caller_id = speaker
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_lowercase)
        .or_else(|| {
            speaker
                .identity
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| speaker.name.clone());
    let target_speaker = Speaker {
        company: company.clone(),
        identity: None,
        name: target_email.clone(),
        email: Some(target_email.clone()),
        is_admin: false,
        is_direct: false,
        connector: None,
        conversation: None,
        message: None,
    };
    Ok((
        OboContext {
            company: company.clone(),
            caller_id,
            target_email,
        },
        target_speaker,
    ))
}

fn canonicalize_email(raw: &str) -> Result<String, McpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(char::is_whitespace)
        || trimmed.contains(':')
        || trimmed.contains('/')
    {
        return Err(McpError::OboInvalidEmail {
            raw: raw.to_owned(),
        });
    }
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err(McpError::OboInvalidEmail {
            raw: raw.to_owned(),
        });
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return Err(McpError::OboInvalidEmail {
            raw: raw.to_owned(),
        });
    }
    Ok(trimmed.to_lowercase())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use instrukt_core::ids::{ProjectSlug, SessionRef};

    use super::{Caller, McpError, Speaker, View, authorize_obo};

    fn company() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn session() -> SessionRef {
        SessionRef::parse("t3:conv-1").unwrap()
    }

    fn admin_speaker(is_direct: bool) -> Speaker {
        Speaker {
            company: company(),
            identity: Some("USTEVEN".into()),
            name: "Steven".into(),
            email: Some("Steven@Example.COM".into()),
            is_admin: true,
            is_direct,
            connector: Some("slack".into()),
            conversation: Some("C1/1.0".into()),
            message: Some("1.0".into()),
        }
    }

    fn base_view(speaker: Option<Speaker>) -> View {
        View {
            company: Some(company()),
            servers: BTreeMap::new(),
            unbound: None,
            speaker,
            meter: None,
            caller: "mcp.oauth".to_owned(),
        }
    }

    #[test]
    fn authorize_obo_admits_verified_admin_in_channel_and_dm_and_isolates_target_speaker() {
        let caller = Caller {
            session: Some(session()),
            company: Some(company()),
            working_in: None,
        };
        for is_direct in [false, true] {
            let view = base_view(Some(admin_speaker(is_direct)));
            let (obo, target) = authorize_obo(&caller, &view, "  Anna@Example.COM ").unwrap();
            assert_eq!(obo.company, company());
            assert_eq!(obo.caller_id, "steven@example.com");
            assert_eq!(obo.target_email, "anna@example.com");
            assert_eq!(target.company, company());
            assert_eq!(target.email.as_deref(), Some("anna@example.com"));
            assert_eq!(target.name, "anna@example.com");
            assert!(!target.is_admin);
            assert!(!target.is_direct);
            assert!(target.identity.is_none());
            assert!(target.connector.is_none());
            assert!(target.conversation.is_none());
            assert!(target.message.is_none());
        }
    }

    #[test]
    fn authorize_obo_refuses_non_admin_direct_operator_unbound_outside_and_invalid_email() {
        let caller = Caller {
            session: Some(session()),
            company: Some(company()),
            working_in: None,
        };
        // Non-admin speaker
        let mut non_admin = admin_speaker(true);
        non_admin.is_admin = false;
        assert!(matches!(
            authorize_obo(&caller, &base_view(Some(non_admin)), "anna@example.com"),
            Err(McpError::OboUnauthorized { .. })
        ));
        // Direct operator turn (no addressed speaker)
        assert!(matches!(
            authorize_obo(&caller, &base_view(None), "anna@example.com"),
            Err(McpError::OboUnauthorized { .. })
        ));
        // Unbound session
        let unbound_view = View {
            company: None,
            servers: BTreeMap::new(),
            unbound: Some(company()),
            speaker: None,
            meter: None,
            caller: "mcp.oauth".to_owned(),
        };
        assert!(matches!(
            authorize_obo(&caller, &unbound_view, "anna@example.com"),
            Err(McpError::Unbound { .. })
        ));
        // Outside-session operator
        let operator = Caller::default();
        assert!(matches!(
            authorize_obo(
                &operator,
                &base_view(Some(admin_speaker(true))),
                "anna@example.com"
            ),
            Err(McpError::OboUnauthorized { .. })
        ));
        // Invalid emails
        for bad in [
            "",
            "   ",
            "alice",
            "@example.com",
            "alice@",
            "a@b@c",
            "a b@c.com",
            "a:b@c.com",
        ] {
            assert!(
                matches!(
                    authorize_obo(&caller, &base_view(Some(admin_speaker(false))), bad),
                    Err(McpError::OboInvalidEmail { .. })
                ),
                "expected OboInvalidEmail for `{bad}`"
            );
        }
    }
}
