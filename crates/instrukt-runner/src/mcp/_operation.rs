//! Resolve one caller and target for a logical operation, including any renewal.
use instrukt_core::{
    home::Home,
    ids::{ProjectSlug, SessionRef},
};
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde_json::Value;

use super::{
    self as mcp, CALL_TOOL, Caller, LIST_TOOLS, McpError, OboContext, Scrub,
    ServerRegistrationHint, SignInMode, Speaker, Target, Tool, View, Visible,
};

// Preserve the command audit target for existing log filters across both attempts.
const AUDIT_TARGET: &str = "instrukt::commands::mcp";

/// A tool operation either completed or needs the caller to finish sign-in.
pub enum Operation<T> {
    Done(T),
    Consent(mcp::Consent),
}

pub struct Access<'a> {
    pub home: &'a Home,
    pub caller: &'a Caller,
    pub company: Option<&'a ProjectSlug>,
    pub meter: &'a CallMeter,
    pub speaker: &'a dyn Fn(&SessionRef) -> Result<Option<Speaker>, McpError>,
}

impl Access<'_> {
    pub fn servers(&self) -> Result<Vec<(Visible, Option<ServerRegistrationHint>)>, McpError> {
        mcp::view(self.home, self.caller, self.company)?
            .servers
            .into_values()
            .map(|visible| {
                let hint = mcp::server_registration_hint(self.home, &visible)?;
                Ok((visible, hint))
            })
            .collect()
    }

    fn active_view(&self) -> Result<View, McpError> {
        let mut view = mcp::view(self.home, self.caller, self.company)?;
        if let (Some(session), Some(_)) = (&self.caller.session, &self.caller.company) {
            view.speaker = (self.speaker)(session)?;
        }
        Ok(view)
    }

    pub fn sign_out(
        &self,
        server: Option<&ProjectSlug>,
        email: Option<String>,
    ) -> Result<(), McpError> {
        if self.caller.session.is_some() && email.is_some() {
            return Err(McpError::Operation(
                "only the local operator outside a session can use --email".into(),
            ));
        }
        // Local withdrawal must work even after the company home disappears.
        let session_view = self
            .caller
            .session
            .as_ref()
            .map(|_| self.active_view())
            .transpose()?;
        let company = match &session_view {
            Some(view) => view.company.as_ref(),
            None => self.company,
        };
        let target = match company {
            None => {
                if email.is_some() {
                    return Err(McpError::Operation(
                        "machine sign-out does not take --email".into(),
                    ));
                }
                mcp::SignOut::Operator(server.ok_or_else(|| {
                    McpError::Operation("machine sign-out requires a server name".into())
                })?)
            }
            Some(company) => {
                let email = match &session_view {
                    Some(view) => view
                        .speaker
                        .as_ref()
                        .ok_or_else(|| {
                            McpError::Operation(
                                "sign-out is refused in a session with no speaker".into(),
                            )
                        })?
                        .email
                        .as_deref()
                        .ok_or_else(|| {
                            McpError::Operation(
                                "speaker has no recorded email address to sign out".into(),
                            )
                        })?,
                    None => email.as_deref().ok_or_else(|| {
                        McpError::Operation(
                            "company sign-out outside a session requires --email <address>".into(),
                        )
                    })?,
                };
                mcp::SignOut::Speaker {
                    company,
                    email,
                    server,
                }
            }
        };
        mcp::sign_out(self.home, target, Timestamp::now(), Some(self.meter))?;
        Ok(())
    }

    pub fn list_tools(
        &self,
        name: &str,
        obo: Option<&str>,
    ) -> Result<Operation<(Scrub, Vec<Tool>)>, McpError> {
        self.execute(name, obo, None, mcp::list_tools)
    }

    pub fn call(
        &self,
        name: &str,
        obo: Option<&str>,
        tool: &str,
        arguments: Value,
    ) -> Result<Operation<Value>, McpError> {
        match self.execute(name, obo, Some(tool), |target| {
            mcp::call(target, tool, arguments.clone())
        })? {
            Operation::Done((scrub, result)) => Ok(Operation::Done(scrub.json(result))),
            Operation::Consent(consent) => Ok(Operation::Consent(consent)),
        }
    }

    fn execute<T>(
        &self,
        name: &str,
        obo: Option<&str>,
        tool: Option<&str>,
        operation: impl Fn(&Target<'_>) -> Result<T, McpError>,
    ) -> Result<Operation<(Scrub, T)>, McpError> {
        let (method, caller) = match tool {
            Some(_) => (CALL_TOOL, "mcp.call"),
            None => (LIST_TOOLS, "mcp.list-tools"),
        };
        let view = self.active_view()?.with_meter(self.meter.clone(), caller);
        let delegated = resolve_obo(self.caller, &view, obo, name, method, tool)?;
        let visible = view.server(name)?;
        let started = std::time::Instant::now();
        let (speaker, mode) = match &delegated {
            Some((_, speaker)) => (Some(speaker), SignInMode::ExistingOnly),
            None => (view.speaker.as_ref(), SignInMode::Interactive),
        };
        let attribution = delegated.as_ref().map(|(ctx, _)| ctx);
        let attempt = with_sign_in_retry(
            |login| Ok((login.authorization(self.home)?, login.signed_in())),
            |rejected| {
                view.resolve_call_login_for(
                    self.home,
                    visible,
                    speaker,
                    mode,
                    rejected,
                    Timestamp::now(),
                )
            },
            |authorization| {
                operation(&Target {
                    name: visible.server.name.as_str(),
                    url: &visible.server.url,
                    authorization,
                    meter: Some(self.meter),
                    caller,
                })
            },
        )
        .inspect_err(|error| {
            if let Some(ctx) = attribution {
                audit_obo_refusal(
                    ctx.company.as_str(),
                    visible.server.name.as_str(),
                    method,
                    tool,
                    &ctx.caller_id,
                    &ctx.target_email,
                    &error.to_string(),
                );
            }
        })?;
        let (scrub, outcome) = match attempt {
            Operation::Done(value) => value,
            Operation::Consent(consent) => return Ok(Operation::Consent(consent)),
        };
        completed(visible, method, tool, attribution, started, outcome.is_ok());
        let value = outcome.map_err(|error| McpError::Operation(scrub.text(&error.to_string())))?;
        Ok(Operation::Done((scrub, value)))
    }
}

// A completed request carries the redaction set even when the server refused it.
type Attempt<T> = Operation<(Scrub, Result<T, McpError>)>;

/// A rejected credential participates in the resolver's single-flight check.
/// Keep both sets of secrets out of the replay's response.
fn with_sign_in_retry<T>(
    authorize: impl Fn(&mcp::ReadyLogin) -> Result<(Option<&str>, bool), McpError>,
    resolve: impl Fn(Option<&mcp::ReadyLogin>) -> Result<mcp::CallLogin, McpError>,
    mut send: impl FnMut(Option<&str>) -> Result<T, McpError>,
) -> Result<Attempt<T>, McpError> {
    let ready = match resolve(None)? {
        mcp::CallLogin::Consent(c) => return Ok(Operation::Consent(c)),
        mcp::CallLogin::Ready(r) => r,
    };
    let (header, signed_in) = authorize(&ready)?;
    let outcome = send(header);
    if signed_in && matches!(outcome, Err(McpError::Unauthorized { .. })) {
        let retry = match resolve(Some(&ready))? {
            mcp::CallLogin::Consent(c) => return Ok(Operation::Consent(c)),
            mcp::CallLogin::Ready(r) => r,
        };
        let (next, renewed) = authorize(&retry)?;
        if renewed && next != header {
            let result = send(next);
            return Ok(Operation::Done((ready.scrub.merge(retry.scrub), result)));
        }
    }
    Ok(Operation::Done((ready.scrub, outcome)))
}

fn resolve_obo(
    caller: &Caller,
    view: &View,
    obo: Option<&str>,
    server: &str,
    operation: &str,
    tool: Option<&str>,
) -> Result<Option<(OboContext, Speaker)>, McpError> {
    let Some(raw_email) = obo else {
        return Ok(None);
    };
    match mcp::authorize_obo(caller, view, raw_email) {
        Ok(pair) => Ok(Some(pair)),
        Err(error) => {
            let caller_label = view
                .speaker
                .as_ref()
                .and_then(|s| s.email.as_deref())
                .map(|e| e.trim().to_lowercase())
                .filter(|e| !e.is_empty())
                .or_else(|| view.speaker.as_ref().map(|s| s.name.clone()))
                .or_else(|| caller.session.as_ref().map(ToString::to_string))
                .unwrap_or_else(|| "local-operator".into());
            let company = view.company.as_ref().map(ProjectSlug::as_str).unwrap_or("");
            audit_obo_refusal(
                company,
                server,
                operation,
                tool,
                &caller_label,
                &raw_email.trim().to_lowercase(),
                &error.to_string(),
            );
            Err(error)
        }
    }
}

fn audit_obo_refusal(
    company: &str,
    server: &str,
    operation: &str,
    tool: Option<&str>,
    caller: &str,
    on_behalf_of: &str,
    reason: &str,
) {
    tracing::warn!(target: AUDIT_TARGET,
        event = "mcp_obo_refused",
        company,
        server,
        operation,
        tool = tool.unwrap_or_default(),
        caller,
        on_behalf_of,
        reason,
    );
}

/// One completion record per catalog or tool operation, naming no credential
/// value. On-behalf-of operations emit at production `INFO` level with dual
/// attribution (`caller` and `on_behalf_of`); non-OBO operations stay `DEBUG`.
fn completed(
    visible: &Visible,
    operation: &str,
    tool: Option<&str>,
    obo: Option<&OboContext>,
    started: std::time::Instant,
    succeeded: bool,
) {
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Some(obo) = obo {
        tracing::info!(target: AUDIT_TARGET,
            event = "mcp_operation_completed",
            company = obo.company.as_str(),
            server = visible.server.name.as_str(),
            operation,
            tool = tool.unwrap_or_default(),
            caller = obo.caller_id.as_str(),
            on_behalf_of = obo.target_email.as_str(),
            succeeded,
            duration_ms,
        );
    } else {
        tracing::debug!(target: AUDIT_TARGET,
            event = "mcp_operation_completed",
            server = visible.server.name.as_str(),
            operation,
            tool = tool.unwrap_or_default(),
            succeeded,
            duration_ms,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{McpError, Operation, Scrub, mcp, with_sign_in_retry};

    fn login(value: &str) -> mcp::CallLogin {
        mcp::CallLogin::Ready(mcp::ReadyLogin {
            scrub: Scrub::default(),
            authorization: Some(value.into()),
            grant: None,
        })
    }

    #[test]
    fn the_replay_returns_a_second_rejection() -> Result<(), McpError> {
        let mut attempt = 0;
        let outcome = with_sign_in_retry(
            |login| Ok((login.authorization.as_deref(), true)),
            |old| Ok(login(old.map_or("original", |_| "replacement"))),
            |_| {
                attempt += 1;
                if attempt > 2 {
                    return Ok(());
                }
                Err(McpError::Unauthorized {
                    server: "docs".into(),
                    cause: String::new(),
                })
            },
        )?;
        assert!(matches!(
            outcome,
            Operation::Done((_, Err(McpError::Unauthorized { .. })))
        ));
        assert_eq!(attempt, 2);
        Ok(())
    }

    #[test]
    fn a_server_failure_is_final_even_with_a_renewable_login() -> Result<(), McpError> {
        let mut refusal = Some(McpError::Server {
            server: "docs".into(),
            cause: "forbidden".into(),
        });
        let outcome = with_sign_in_retry(
            |login| Ok((login.authorization.as_deref(), true)),
            |_| Ok(login("login")),
            |_| refusal.take().map_or(Ok(()), Err),
        )?;
        assert!(matches!(
            outcome,
            Operation::Done((_, Err(McpError::Server { .. })))
        ));
        Ok(())
    }
}
