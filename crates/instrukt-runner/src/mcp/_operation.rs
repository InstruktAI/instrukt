//! Resolve one caller and target for a logical operation, including any renewal.
use instrukt_core::{
    home::Home,
    ids::{ProjectSlug, SessionRef},
};
use instrukt_outside::CallMeter;
use jiff::Timestamp;
use serde_json::Value;

use super::{
    self as mcp, CALL_TOOL, Caller, LIST_TOOLS, McpError, Scrub, ServerRegistrationHint,
    SignInLink, Speaker, Target, Tool, View, Visible,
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
    pub sign_in_dm: &'a dyn Fn(mcp::SignInDirectMessage<'_>) -> Result<(), String>,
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

    /// Send `person`, or the speaker when none is given, their own sign-in link.
    pub fn sign_in(&self, name: &str, person: Option<Speaker>) -> Result<SignInLink, McpError> {
        let mut view = match person {
            None => self.active_view()?,
            Some(_) => mcp::view(self.home, self.caller, self.company)?,
        };
        if person.is_some() {
            view.speaker = person;
        }
        let view = view.with_meter(self.meter.clone(), "mcp.sign-in");
        view.send_sign_in_link(
            self.home,
            view.server(name)?,
            self.sign_in_dm,
            Timestamp::now(),
        )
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

    pub fn list_tools(&self, name: &str) -> Result<Operation<(Scrub, Vec<Tool>)>, McpError> {
        self.execute(name, None, mcp::list_tools)
    }

    pub fn call(
        &self,
        name: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Operation<Value>, McpError> {
        match self.execute(name, Some(tool), |target| {
            mcp::call(target, tool, arguments.clone())
        })? {
            Operation::Done((scrub, result)) => Ok(Operation::Done(scrub.json(result))),
            Operation::Consent(consent) => Ok(Operation::Consent(consent)),
        }
    }

    fn execute<T>(
        &self,
        name: &str,
        tool: Option<&str>,
        operation: impl Fn(&Target<'_>) -> Result<T, McpError>,
    ) -> Result<Operation<(Scrub, T)>, McpError> {
        let (method, caller) = match tool {
            Some(_) => (CALL_TOOL, "mcp.call"),
            None => (LIST_TOOLS, "mcp.list-tools"),
        };
        let view = self.active_view()?.with_meter(self.meter.clone(), caller);
        let visible = view.server(name)?;
        let started = std::time::Instant::now();
        let attempt = with_sign_in_retry(
            |login| Ok((login.authorization(self.home)?, login.signed_in())),
            |rejected| {
                view.resolve_call_login(
                    self.home,
                    visible,
                    rejected,
                    self.sign_in_dm,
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
        )?;
        let (scrub, outcome) = match attempt {
            Operation::Done(value) => value,
            Operation::Consent(consent) => return Ok(Operation::Consent(consent)),
        };
        completed(visible, method, tool, started, outcome.is_ok());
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

/// One completion record per catalog or tool operation, naming no credential
/// value.
fn completed(
    visible: &Visible,
    operation: &str,
    tool: Option<&str>,
    started: std::time::Instant,
    succeeded: bool,
) {
    let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    tracing::debug!(target: AUDIT_TARGET,
        event = "mcp_operation_completed",
        server = visible.server.name.as_str(),
        operation,
        tool = tool.unwrap_or_default(),
        succeeded,
        duration_ms,
    );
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
