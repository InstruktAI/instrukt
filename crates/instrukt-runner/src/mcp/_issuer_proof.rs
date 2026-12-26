//! Issuer-proof profile selection, pending-sign-in pinning, and authorization
//! URL rewriting for MCP speaker OAuth sign-in (`mcp-access`, "The return path
//! and the issuer" / "The signed return").

use jiff::Timestamp;
use jsonwebtoken::jwk::JwkSet;

use super::_discover::SignedReturnOffer;
use super::_http;
use super::_id_token::{
    self, CAUSE_MISSING_ID_TOKEN, CAUSE_NONCE_MISMATCH, SignedReturnExpectation, VerifiedIdToken,
    parse_supported_asymmetric_alg,
};
use super::_sign_in_store::{SignInResponseMode, SignInReturnEntry};

/// Keep only a bounded OAuth error code for company callers and private messages.
pub fn sanitize_oauth_error_code(raw: Option<&str>) -> &str {
    match raw.map(str::trim) {
        Some(code)
            if !code.is_empty()
                && code.len() <= 64
                && code
                    .bytes()
                    .all(|b| (0x21..=0x7E).contains(&b) && b != b'"' && b != b'\\') =>
        {
            code
        }
        _ => "unknown",
    }
}

/// Which issuer-proof mechanism was selected when a sign-in started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IssuerProofKind {
    NamedReturn,
    SignedReturn,
    Accepted,
}

impl IssuerProofKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NamedReturn => "named_return",
            Self::SignedReturn => "signed_return",
            Self::Accepted => "accepted",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "named_return" => Some(Self::NamedReturn),
            "signed_return" => Some(Self::SignedReturn),
            "accepted" => Some(Self::Accepted),
            _ => None,
        }
    }

    pub(crate) fn expected_response_mode(self) -> SignInResponseMode {
        match self {
            Self::SignedReturn => SignInResponseMode::Fragment,
            Self::NamedReturn | Self::Accepted => SignInResponseMode::Query,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum IssuerProofDetail {
    NamedReturn,
    Accepted,
    SignedReturn {
        key_set: String,
        id_token_algorithms: Vec<String>,
    },
}

/// Immutable issuer-proof contract pinned on `mcp_sign_ins` at sign-in start.
///
/// The kind-to-fields coupling is enforced structurally: only `SignedReturn`
/// carries a non-empty admitted `key_set` and non-empty supported
/// `id_token_algorithms`; `NamedReturn` and `Accepted` cannot carry them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IssuerProofPin {
    issuer: String,
    proof: IssuerProofDetail,
}

impl IssuerProofPin {
    pub(crate) fn named_return(issuer: impl Into<String>) -> Self {
        Self {
            issuer: issuer.into(),
            proof: IssuerProofDetail::NamedReturn,
        }
    }

    pub(crate) fn accepted(issuer: impl Into<String>) -> Self {
        Self {
            issuer: issuer.into(),
            proof: IssuerProofDetail::Accepted,
        }
    }

    pub(crate) fn signed_return(issuer: impl Into<String>, offer: SignedReturnOffer) -> Self {
        let (key_set, id_token_algorithms) = offer.into_parts();
        Self {
            issuer: issuer.into(),
            proof: IssuerProofDetail::SignedReturn {
                key_set,
                id_token_algorithms,
            },
        }
    }

    pub(crate) fn kind(&self) -> IssuerProofKind {
        match self.proof {
            IssuerProofDetail::NamedReturn => IssuerProofKind::NamedReturn,
            IssuerProofDetail::Accepted => IssuerProofKind::Accepted,
            IssuerProofDetail::SignedReturn { .. } => IssuerProofKind::SignedReturn,
        }
    }

    pub(crate) fn issuer(&self) -> &str {
        &self.issuer
    }

    pub(crate) fn key_set(&self) -> Option<&str> {
        match &self.proof {
            IssuerProofDetail::SignedReturn { key_set, .. } => Some(key_set.as_str()),
            IssuerProofDetail::NamedReturn | IssuerProofDetail::Accepted => None,
        }
    }

    fn signed_return_params(&self) -> Option<(&str, &[String])> {
        match &self.proof {
            IssuerProofDetail::SignedReturn {
                key_set,
                id_token_algorithms,
            } => Some((key_set.as_str(), id_token_algorithms.as_slice())),
            IssuerProofDetail::NamedReturn | IssuerProofDetail::Accepted => None,
        }
    }

    /// Encodes `id_token_algorithms` for the SQLite `mcp_sign_ins` column
    /// (`NULL` for non-signed-return profiles; space-separated names otherwise).
    pub(crate) fn algorithms_column(&self) -> Option<String> {
        match &self.proof {
            IssuerProofDetail::SignedReturn {
                id_token_algorithms,
                ..
            } => Some(id_token_algorithms.join(" ")),
            IssuerProofDetail::NamedReturn | IssuerProofDetail::Accepted => None,
        }
    }

    /// Reconstructs and fail-closed-validates a persisted pin from `mcp_sign_ins`.
    pub(crate) fn from_row(
        kind_raw: &str,
        issuer: String,
        key_set: Option<String>,
        algorithms_raw: Option<String>,
    ) -> Result<Self, String> {
        let kind = IssuerProofKind::parse(kind_raw)
            .ok_or_else(|| "pending sign-in has an unrecognized issuer_proof value".to_owned())?;
        if issuer.trim().is_empty() {
            return Err("pending sign-in has an empty pinned issuer".into());
        }
        match kind {
            IssuerProofKind::SignedReturn => {
                let key_set = key_set
                    .filter(|s| {
                        !s.trim().is_empty() && instrukt_core::config::mcp_address_admitted(s)
                    })
                    .ok_or_else(|| {
                        "signed-return sign-in is missing a valid pinned key set address".to_owned()
                    })?;
                let raw_algs =
                    algorithms_raw
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            "signed-return sign-in is missing pinned ID-token algorithms".to_owned()
                        })?;
                let mut id_token_algorithms = Vec::new();
                for token in raw_algs.split_ascii_whitespace() {
                    if parse_supported_asymmetric_alg(token).is_none() {
                        return Err(
                            "signed-return sign-in pins an unsupported ID-token algorithm".into(),
                        );
                    }
                    id_token_algorithms.push(token.to_owned());
                }
                if id_token_algorithms.is_empty() {
                    return Err(
                        "signed-return sign-in is missing pinned ID-token algorithms".into(),
                    );
                }
                Ok(Self {
                    issuer,
                    proof: IssuerProofDetail::SignedReturn {
                        key_set,
                        id_token_algorithms,
                    },
                })
            }
            IssuerProofKind::NamedReturn => {
                if key_set.is_some() || algorithms_raw.is_some() {
                    return Err(
                        "non-signed-return sign-in unexpectedly carries signed-return pin fields"
                            .into(),
                    );
                }
                Ok(Self {
                    issuer,
                    proof: IssuerProofDetail::NamedReturn,
                })
            }
            IssuerProofKind::Accepted => {
                if key_set.is_some() || algorithms_raw.is_some() {
                    return Err(
                        "non-signed-return sign-in unexpectedly carries signed-return pin fields"
                            .into(),
                    );
                }
                Ok(Self {
                    issuer,
                    proof: IssuerProofDetail::Accepted,
                })
            }
        }
    }
}

/// Pre-registration issuer-proof decision made from discovery metadata and
/// declared configuration before dynamic client registration runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PreRegistrationPlan {
    Pinned(IssuerProofPin),
    AskDynamicSignedReturn(SignedReturnOffer),
}

/// Decide issuer-proof profile before dynamic registration using the strict
/// four-level precedence order:
///
/// 1. RFC 9207 `authorization_response_iss_parameter_supported: true` -> `named_return`
/// 2. Declared `sign_in.accept_return_without_issuer: true` -> `accepted`
/// 3. Provider offers signed return AND client registration permits it -> `signed_return`
///    (for a dynamic client, defers final confirmation until DCR reports its grant)
/// 4. Refusal naming the server, missing `sign_in.accept_return_without_issuer: true`,
///    and which half of signed return is missing.
pub(crate) fn pre_registration_decision(
    server: &str,
    issuer: &str,
    iss_parameter_supported: bool,
    accept_return_without_issuer: bool,
    offer: Option<&SignedReturnOffer>,
    declared_client_signed_return: Option<bool>,
) -> Result<PreRegistrationPlan, String> {
    if iss_parameter_supported {
        return Ok(PreRegistrationPlan::Pinned(IssuerProofPin::named_return(
            issuer,
        )));
    }
    if accept_return_without_issuer {
        return Ok(PreRegistrationPlan::Pinned(IssuerProofPin::accepted(
            issuer,
        )));
    }
    match (declared_client_signed_return, offer) {
        (Some(true), Some(offer)) => Ok(PreRegistrationPlan::Pinned(
            IssuerProofPin::signed_return(issuer, offer.clone()),
        )),
        (Some(false), Some(_)) => Err(format!(
            "MCP server `{server}` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and the declared client does not permit signed returns (`signed_return: true`)"
        )),
        (None, Some(offer)) => Ok(PreRegistrationPlan::AskDynamicSignedReturn(offer.clone())),
        (_, None) => Err(format!(
            "MCP server `{server}` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and the authorization server does not offer a supported OIDC signed return (`code id_token`)"
        )),
    }
}

/// Finalize the issuer-proof pin after client registration has resolved.
pub(crate) fn finalize_pin(
    server: &str,
    issuer: &str,
    plan: PreRegistrationPlan,
    registration_signed_return: Option<bool>,
) -> Result<IssuerProofPin, String> {
    match plan {
        PreRegistrationPlan::Pinned(pin) => Ok(pin),
        PreRegistrationPlan::AskDynamicSignedReturn(offer) => {
            if registration_signed_return == Some(true) {
                Ok(IssuerProofPin::signed_return(issuer, offer))
            } else {
                Err(format!(
                    "MCP server `{server}` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and dynamic client registration did not grant signed returns (`code id_token` with `implicit`)"
                ))
            }
        }
    }
}

/// Rewrites the single `response_type` query parameter of an authorization URL
/// from `code` to `code id_token`, adding no `response_mode` parameter so OIDC
/// default fragment encoding applies.
pub(crate) fn rewrite_response_type_for_signed_return(url: &mut url::Url) -> Result<(), String> {
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let count = existing
        .iter()
        .filter(|(k, _)| k == "response_type")
        .count();
    if count != 1 {
        return Err("authorization URL must carry exactly one `response_type` parameter".into());
    }
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (k, v) in existing {
            if k == "response_type" {
                pairs.append_pair("response_type", "code id_token");
            } else {
                pairs.append_pair(&k, &v);
            }
        }
    }
    Ok(())
}

/// Active pending sign-in row loaded or created in `mcp_sign_ins`, carrying its
/// immutable issuer-proof pin.
#[derive(Debug, Clone)]
pub(crate) struct PendingSignIn {
    pub resource: String,
    pub exchanging: bool,
    pub state_digest: String,
    pub return_id: String,
    pub generation: i64,
    pub connector: String,
    pub conversation: String,
    pub recipient: String,
    /// The account a company's own link was made for.
    pub account: Option<String>,
    pub code_verifier: Option<String>,
    pub nonce: Option<String>,
    pub created_at: Timestamp,
    pub pin: IssuerProofPin,
}

/// Outcome of validating a claimed return's envelope against a pending sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClaimedReturnAction {
    Declined(String),
    Proceed {
        code: String,
        id_token: Option<String>,
    },
}

/// Fields required to persist a brand-new `open` sign-in row in `mcp_sign_ins`.
pub(crate) struct NewSignInRow<'a> {
    pub state_digest: &'a str,
    pub company: &'a str,
    pub person: &'a str,
    pub server: &'a str,
    pub return_id: &'a str,
    pub resource: &'a str,
    pub scopes: &'a str,
    pub generation: i64,
    pub speaker: Option<&'a super::Speaker>,
    /// The account a company's own link is for.
    pub account: Option<&'a str>,
    pub code_verifier: &'a str,
    pub encrypted_code_verifier: &'a str,
    pub nonce: Option<&'a str>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub pin: IssuerProofPin,
}

impl PendingSignIn {
    /// Insert a new `open` sign-in row with its immutable issuer-proof pin.
    pub(crate) fn insert_new(
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        path: &std::path::Path,
        row: NewSignInRow<'_>,
    ) -> Result<Self, instrukt_core::state_db::StateDbError> {
        use instrukt_core::state_db::StateDbError;
        use instrukt_core::state_db::rusqlite::params;

        let connector = row
            .speaker
            .and_then(|s| s.connector.as_deref())
            .unwrap_or_default();
        let conversation = row
            .speaker
            .and_then(|s| s.conversation.as_deref())
            .unwrap_or_default();
        let message = row
            .speaker
            .and_then(|s| s.message.as_deref())
            .unwrap_or_default();
        let recipient = row
            .speaker
            .map(|s| s.identity.as_deref().unwrap_or(row.person))
            .unwrap_or_default();

        tx.execute(
            "INSERT INTO mcp_sign_ins
             (state_digest, company, person, server, return_id, resource, scopes, generation,
              connector, conversation, message, recipient, code_verifier, nonce,
              created_at, expires_at, state, issuer_proof, issuer, key_set, id_token_algorithms, account)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'open', ?17, ?18, ?19, ?20, ?21)",
            params![
                row.state_digest,
                row.company,
                row.person,
                row.server,
                row.return_id,
                row.resource,
                row.scopes,
                row.generation,
                connector,
                conversation,
                message,
                recipient,
                row.encrypted_code_verifier,
                row.nonce,
                row.created_at.to_string(),
                row.expires_at.to_string(),
                row.pin.kind().as_str(),
                row.pin.issuer(),
                row.pin.key_set(),
                row.pin.algorithms_column(),
                row.account,
            ],
        )
        .map_err(StateDbError::sqlite(path))?;
        Ok(Self {
            resource: row.resource.to_owned(),
            exchanging: false,
            state_digest: row.state_digest.to_owned(),
            return_id: row.return_id.to_owned(),
            generation: row.generation,
            connector: connector.to_owned(),
            conversation: conversation.to_owned(),
            recipient: recipient.to_owned(),
            account: row.account.map(str::to_owned),
            code_verifier: Some(row.code_verifier.to_owned()),
            nonce: row.nonce.map(str::to_owned),
            created_at: row.created_at,
            pin: row.pin,
        })
    }

    /// Load an active (`open` or `exchanging`) pending sign-in row for
    /// `(company, person, server)`, decrypt its PKCE verifier in memory with
    /// `key`, and validate its pinned issuer proof.
    pub(crate) fn load_existing(
        tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
        path: &std::path::Path,
        company: &str,
        person: &str,
        server: &str,
        key: &instrukt_core::state_db::StateCredentialKey,
    ) -> Result<Option<Result<Self, String>>, instrukt_core::state_db::StateDbError> {
        use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
        use instrukt_core::state_db::{CredentialAad, StateDbError};

        type Row = (
            String,
            String,
            i64,
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            bool,
            Option<String>,
        );
        let row: Option<Row> = tx
            .query_row(
                "SELECT state_digest, return_id, generation, connector, conversation, recipient,
                        code_verifier, nonce, created_at,
                        issuer_proof, issuer, key_set, id_token_algorithms, resource, state = 'exchanging', account
                 FROM mcp_sign_ins
                 WHERE company = ?1 AND person = ?2 AND server = ?3 AND state IN ('open', 'exchanging')
                 LIMIT 1",
                params![company, person, server],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                        r.get(14)?,
                        r.get(15)?,
                    ))
                },
            )
            .optional()
            .map_err(StateDbError::sqlite(path))?;

        let Some((
            state_digest,
            return_id,
            generation,
            connector,
            conversation,
            recipient,
            raw_code_verifier,
            nonce,
            created_at_raw,
            kind_raw,
            issuer_raw,
            key_set,
            algorithms_raw,
            resource,
            exchanging,
            account,
        )) = row
        else {
            return Ok(None);
        };
        let code_verifier = raw_code_verifier
            .as_deref()
            .map(|raw| {
                key.decrypt(
                    CredentialAad::McpSignInCodeVerifier {
                        state_digest: &state_digest,
                    },
                    raw,
                )
            })
            .transpose()?;
        let parsed = (|| -> Result<Self, String> {
            let created_at = created_at_raw
                .parse::<Timestamp>()
                .map_err(|_| "pending sign-in has an invalid created_at timestamp".to_owned())?;
            let kind_str = kind_raw
                .as_deref()
                .ok_or_else(|| "pending sign-in is missing issuer_proof".to_owned())?;
            let issuer =
                issuer_raw.ok_or_else(|| "pending sign-in is missing pinned issuer".to_owned())?;
            let pin = IssuerProofPin::from_row(kind_str, issuer, key_set, algorithms_raw)?;
            Ok(Self {
                resource,
                exchanging,
                state_digest,
                return_id,
                generation,
                connector,
                conversation,
                recipient,
                account,
                code_verifier,
                nonce,
                created_at,
                pin,
            })
        })();
        Ok(Some(parsed))
    }

    /// Enforce the spec's exact claim-time envelope order:
    /// 1. `return_id` matches both pending sign-in and registration
    /// 2. `response_mode` matches `pin.kind` (`Fragment` for signed return, `Query` otherwise)
    /// 3. Error return closes `declined` (no code, no exchange)
    /// 4. Outer `iss` check (required + exact for `named_return`, exact when present otherwise)
    /// 5. Authorization `code` present
    pub(crate) fn check_claimed_return_envelope(
        &self,
        registration_return_id: &str,
        entry: &SignInReturnEntry,
    ) -> Result<ClaimedReturnAction, String> {
        if entry.return_id != self.return_id || self.return_id != registration_return_id {
            return Err("return_id did not match the sign-in's registration".into());
        }
        if entry.response_mode != self.pin.kind().expected_response_mode() {
            return Err("sign-in return used an unexpected response mode".into());
        }
        if let Some(ref err_code) = entry.error {
            return Ok(ClaimedReturnAction::Declined(
                sanitize_oauth_error_code(Some(err_code)).to_owned(),
            ));
        }
        match (self.pin.kind(), entry.iss.as_deref()) {
            (IssuerProofKind::NamedReturn, None) => {
                return Err("authorization server response missing required issuer".into());
            }
            (_, Some(received_iss)) if received_iss != self.pin.issuer() => {
                return Err("authorization server issuer mismatch".into());
            }
            _ => {}
        }
        let Some(ref code) = entry.code else {
            return Err("return carried neither code nor error".into());
        };
        Ok(ClaimedReturnAction::Proceed {
            code: code.clone(),
            id_token: entry.id_token.clone(),
        })
    }

    /// For a `signed_return` sign-in, fetch the pinned JWKS and verify the
    /// front-channel ID token before any authorization-code exchange.
    pub(crate) fn verify_pre_exchange_signed_return(
        &self,
        client_id: &str,
        code: &str,
        id_token: Option<&str>,
        counting: _http::CallCounting<'_>,
    ) -> Result<Option<(VerifiedIdToken, JwkSet)>, String> {
        let Some((key_set, allowed_algorithms)) = self.pin.signed_return_params() else {
            return Ok(None);
        };
        let id_token = id_token.ok_or_else(|| CAUSE_MISSING_ID_TOKEN.to_owned())?;
        let expected_nonce = self
            .nonce
            .as_deref()
            .ok_or_else(|| CAUSE_NONCE_MISMATCH.to_owned())?;
        let expect = SignedReturnExpectation {
            issuer: self.pin.issuer(),
            client_id,
            allowed_algorithms,
            expected_nonce,
            code,
            sign_in_started_at: self.created_at.as_second(),
        };
        let verified = _http::run_async(key_set, async {
            _id_token::fetch_and_verify_signed_return(id_token, key_set, &expect, counting).await
        })
        .map_err(|err| err.to_string())??;
        Ok(Some(verified))
    }

    /// Verify a token-endpoint ID token once against the already-fetched JWKS
    /// and confirm its `iss` and `sub` match the front-channel signed return.
    pub(crate) fn verify_post_exchange_id_token(
        &self,
        client_id: &str,
        token_id_raw: Option<&str>,
        front_id: &VerifiedIdToken,
        jwks: &JwkSet,
    ) -> Result<Option<VerifiedIdToken>, String> {
        let Some((_, allowed_algorithms)) = self.pin.signed_return_params() else {
            return Ok(None);
        };
        let Some(tok) = token_id_raw else {
            return Ok(None);
        };
        let token_id = _id_token::verify_token_endpoint_with_jwks(
            tok,
            self.pin.issuer(),
            client_id,
            Some(allowed_algorithms),
            self.nonce.as_deref(),
            jwks,
        )
        .map_err(str::to_owned)?;
        if token_id.iss != front_id.iss || token_id.sub != front_id.sub {
            return Err(
                "token response id_token issuer or subject did not match signed return".into(),
            );
        }
        Ok(Some(token_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_offer() -> SignedReturnOffer {
        let mut metadata = rmcp::transport::auth::AuthorizationMetadata::default();
        metadata.issuer = Some("https://id.example".into());
        metadata.response_types_supported = Some(vec!["code id_token".into()]);
        metadata.jwks_uri = Some("https://id.example/jwks.json".into());
        metadata.additional_fields.insert(
            "id_token_signing_alg_values_supported".into(),
            serde_json::json!(["RS256", "ES256"]),
        );
        crate::mcp::_discover::signed_return_offer(&metadata)
            .expect("sample metadata yields a signed-return offer")
    }

    #[test]
    fn precedence_prefers_named_return_over_accepted_and_signed_return() {
        let offer = sample_offer();
        let plan = pre_registration_decision(
            "crm",
            "https://id.example",
            true,
            true,
            Some(&offer),
            Some(true),
        )
        .unwrap();
        assert_eq!(
            plan,
            PreRegistrationPlan::Pinned(IssuerProofPin::named_return("https://id.example"))
        );
    }

    #[test]
    fn precedence_prefers_declared_acceptance_over_signed_return() {
        let offer = sample_offer();
        let plan = pre_registration_decision(
            "crm",
            "https://id.example",
            false,
            true,
            Some(&offer),
            Some(true),
        )
        .unwrap();
        assert_eq!(
            plan,
            PreRegistrationPlan::Pinned(IssuerProofPin::accepted("https://id.example"))
        );
    }

    #[test]
    fn declared_client_with_signed_return_true_pins_signed_return_when_offered() {
        let offer = sample_offer();
        let plan = pre_registration_decision(
            "crm",
            "https://id.example",
            false,
            false,
            Some(&offer),
            Some(true),
        )
        .unwrap();
        assert_eq!(
            plan,
            PreRegistrationPlan::Pinned(IssuerProofPin::signed_return("https://id.example", offer))
        );
    }

    #[test]
    fn declared_client_without_signed_return_refuses_even_when_provider_offers_it() {
        let offer = sample_offer();
        let err = pre_registration_decision(
            "crm",
            "https://id.example",
            false,
            false,
            Some(&offer),
            Some(false),
        )
        .unwrap_err();
        insta::assert_snapshot!(
            err,
            @"MCP server `crm` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and the declared client does not permit signed returns (`signed_return: true`)"
        );
    }

    #[test]
    fn dynamic_client_defers_to_dcr_and_finalize_pin_accepts_granted_registration() {
        let offer = sample_offer();
        let plan = pre_registration_decision(
            "crm",
            "https://id.example",
            false,
            false,
            Some(&offer),
            None,
        )
        .unwrap();
        assert_eq!(plan, PreRegistrationPlan::AskDynamicSignedReturn(offer));

        let pin = finalize_pin("crm", "https://id.example", plan, Some(true)).unwrap();
        assert_eq!(pin.kind(), IssuerProofKind::SignedReturn);
        assert_eq!(pin.algorithms_column().as_deref(), Some("RS256 ES256"));
    }

    #[test]
    fn finalize_pin_refuses_when_dynamic_registration_does_not_grant_signed_return() {
        let offer = sample_offer();
        let plan = PreRegistrationPlan::AskDynamicSignedReturn(offer);
        let err = finalize_pin("crm", "https://id.example", plan, Some(false)).unwrap_err();
        insta::assert_snapshot!(
            err,
            @"MCP server `crm` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and dynamic client registration did not grant signed returns (`code id_token` with `implicit`)"
        );
    }

    #[test]
    fn missing_provider_offer_refuses_naming_server_and_missing_offer() {
        let err = pre_registration_decision("erp", "https://id.example", false, false, None, None)
            .unwrap_err();
        insta::assert_snapshot!(
            err,
            @"MCP server `erp` authorization server does not advertise RFC 9207 `iss` on returns, `sign_in.accept_return_without_issuer: true` is not set, and the authorization server does not offer a supported OIDC signed return (`code id_token`)"
        );
    }

    #[test]
    fn pin_from_row_round_trips_signed_return() {
        let pin = IssuerProofPin::signed_return("https://id.example", sample_offer());
        let restored = IssuerProofPin::from_row(
            pin.kind().as_str(),
            pin.issuer().to_owned(),
            pin.key_set().map(str::to_owned),
            pin.algorithms_column(),
        )
        .unwrap();
        assert_eq!(restored, pin);
    }

    #[test]
    fn pin_from_row_rejects_unsupported_algorithm_in_pinned_column() {
        assert!(
            IssuerProofPin::from_row(
                "signed_return",
                "https://id.example".into(),
                Some("https://id.example/jwks.json".into()),
                Some("RS256 EdDSA".into()),
            )
            .is_err()
        );
    }

    #[test]
    fn pin_from_row_rejects_unadmitted_non_https_key_set() {
        assert!(
            IssuerProofPin::from_row(
                "signed_return",
                "https://id.example".into(),
                Some("http://id.example/jwks.json".into()),
                Some("RS256".into()),
            )
            .is_err()
        );
    }

    #[test]
    fn pin_from_row_rejects_non_signed_return_carrying_key_set() {
        assert!(
            IssuerProofPin::from_row(
                "named_return",
                "https://id.example".into(),
                Some("https://id.example/jwks.json".into()),
                None,
            )
            .is_err()
        );
    }

    #[test]
    fn rewrite_response_type_sets_code_id_token_without_adding_response_mode() {
        let mut url = url::Url::parse(
            "https://id.example/authorize?response_type=code&client_id=c1&scope=openid+email&state=s1&nonce=n1",
        )
        .unwrap();
        rewrite_response_type_for_signed_return(&mut url).unwrap();
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(pairs.contains(&("response_type".into(), "code id_token".into())));
        assert!(!pairs.iter().any(|(k, _)| k == "response_mode"));
        assert!(pairs.contains(&("nonce".into(), "n1".into())));
    }

    fn pending_with_pin(pin: IssuerProofPin) -> PendingSignIn {
        PendingSignIn {
            resource: "https://files.example".into(),
            exchanging: false,
            state_digest: "digest-1".into(),
            return_id: "0123456789abcdef0123456789abcdef".into(),
            generation: 0,
            connector: String::new(),
            conversation: String::new(),
            recipient: String::new(),
            account: None,
            code_verifier: Some("verifier".into()),
            nonce: Some("nonce-1".into()),
            created_at: Timestamp::now(),
            pin,
        }
    }

    #[test]
    fn envelope_check_rejects_query_return_for_signed_return_pin() {
        let signed = pending_with_pin(IssuerProofPin::signed_return(
            "https://id.example",
            sample_offer(),
        ));
        let query_entry = SignInReturnEntry {
            return_id: signed.return_id.clone(),
            response_mode: SignInResponseMode::Query,
            code: Some("c1".into()),
            error: None,
            iss: None,
            id_token: Some("tok".into()),
        };
        assert!(
            signed
                .check_claimed_return_envelope(&signed.return_id, &query_entry)
                .is_err()
        );
    }

    #[test]
    fn envelope_check_rejects_fragment_return_for_named_return_pin() {
        let named = pending_with_pin(IssuerProofPin::named_return("https://id.example"));
        let fragment_entry = SignInReturnEntry {
            return_id: named.return_id.clone(),
            response_mode: SignInResponseMode::Fragment,
            code: Some("c1".into()),
            error: None,
            iss: Some("https://id.example".into()),
            id_token: None,
        };
        assert!(
            named
                .check_claimed_return_envelope(&named.return_id, &fragment_entry)
                .is_err()
        );
    }

    #[test]
    fn envelope_check_rejects_mismatched_return_id_before_error_handling() {
        let signed = pending_with_pin(IssuerProofPin::signed_return(
            "https://id.example",
            sample_offer(),
        ));
        let wrong_return_id = SignInReturnEntry {
            return_id: "ffffffffffffffffffffffffffffffff".into(),
            response_mode: SignInResponseMode::Fragment,
            code: None,
            error: Some("access_denied".into()),
            iss: None,
            id_token: None,
        };
        assert!(
            signed
                .check_claimed_return_envelope(&signed.return_id, &wrong_return_id)
                .is_err()
        );
    }

    #[test]
    fn envelope_check_closes_declined_on_matching_fragment_error() {
        let signed = pending_with_pin(IssuerProofPin::signed_return(
            "https://id.example",
            sample_offer(),
        ));
        let err_entry = SignInReturnEntry {
            return_id: signed.return_id.clone(),
            response_mode: SignInResponseMode::Fragment,
            code: None,
            error: Some("access_denied".into()),
            iss: None,
            id_token: None,
        };
        assert_eq!(
            signed
                .check_claimed_return_envelope(&signed.return_id, &err_entry)
                .unwrap(),
            ClaimedReturnAction::Declined("access_denied".into())
        );
    }

    fn declined_code(error: &str) -> String {
        let pending = pending_with_pin(IssuerProofPin::named_return("https://id.example"));
        let entry = SignInReturnEntry {
            return_id: pending.return_id.clone(),
            response_mode: SignInResponseMode::Query,
            error: Some(error.into()),
            code: None,
            iss: None,
            id_token: None,
        };
        match pending
            .check_claimed_return_envelope(&pending.return_id, &entry)
            .unwrap()
        {
            ClaimedReturnAction::Declined(code) => code,
            ClaimedReturnAction::Proceed { .. } => unreachable!(),
        }
    }

    #[test]
    fn a_provider_failure_retains_the_authorization_error_code() {
        insta::assert_snapshot!(declined_code("server_error"), @"server_error");
    }

    #[test]
    fn a_decline_cannot_forward_free_form_provider_details() {
        insta::assert_snapshot!(declined_code("server_error: private details"), @"unknown");
    }

    #[test]
    fn envelope_check_rejects_mismatched_outer_iss_on_signed_return() {
        let signed = pending_with_pin(IssuerProofPin::signed_return(
            "https://id.example",
            sample_offer(),
        ));
        let wrong_iss_entry = SignInReturnEntry {
            return_id: signed.return_id.clone(),
            response_mode: SignInResponseMode::Fragment,
            code: Some("c1".into()),
            error: None,
            iss: Some("https://attacker.example".into()),
            id_token: Some("tok".into()),
        };
        assert!(
            signed
                .check_claimed_return_envelope(&signed.return_id, &wrong_iss_entry)
                .is_err()
        );
    }
}
