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

/// A server as `instrukt mcp list` shows it.
pub struct Listed {
    pub visible: Visible,
    pub registration: Option<ServerRegistrationHint>,
    /// The company's own login, shown to a caller who may settle it.
    pub company_login: Option<mcp::CompanyLoginStatus>,
}

impl Access<'_> {
    pub fn servers(&self) -> Result<Vec<Listed>, McpError> {
        let administered = self.assigned_or_asked().is_some();
        let view = if administered {
            self.company_view()?
        } else {
            mcp::view(self.home, self.caller, self.company)?
        };
        let company = view.company.clone().filter(|_| {
            view.servers
                .values()
                .any(|visible| visible.server.company_account().is_some())
                && self.administered_company().is_ok()
        });
        view.servers
            .into_values()
            .map(|visible| {
                Ok(Listed {
                    registration: mcp::server_registration_hint(self.home, &visible)?,
                    company_login: match (&company, &visible.origin) {
                        (Some(company), mcp::Origin::Company(_)) => {
                            mcp::_oauth::company_login_status(
                                self.home,
                                company,
                                &visible.server,
                                Timestamp::now(),
                            )?
                        }
                        _ => None,
                    },
                    visible,
                })
            })
            .collect()
    }

    fn assigned_or_asked(&self) -> Option<&ProjectSlug> {
        self.caller.company.as_ref().or(self.company)
    }

    /// The servers of the company this caller works for or, without a company
    /// assignment, names. Grants no login: a call resolves its own view.
    fn company_view(&self) -> Result<View, McpError> {
        let unassigned = Caller::default();
        let caller = match &self.caller.company {
            Some(_) => self.caller,
            None => &unassigned,
        };
        mcp::view(self.home, caller, self.company)
    }

    /// The company whose own login this caller requests and ends: the
    /// administrator of this environment, never on behalf of a member.
    fn administered_company(&self) -> Result<&ProjectSlug, McpError> {
        if let (Some(own), Some(asked)) = (&self.caller.company, self.company)
            && own != asked
        {
            return Err(McpError::OtherCompany {
                asked: asked.to_string(),
                own: own.to_string(),
            });
        }
        let company = self.assigned_or_asked().ok_or_else(|| {
            McpError::Operation(
                "name the company whose own login it is with --company <name>".into(),
            )
        })?;
        if let Some(session) = &self.caller.session
            && let Some(speaker) = (self.speaker)(session)?
        {
            return Err(McpError::Operation(format!(
                "this session is serving {speaker}; company {company}'s own login is requested and ended by the administrator of this computer, outside a member's conversation"
            )));
        }
        Ok(company)
    }

    /// Make a link for the account a company designates for `name`. `recipient`
    /// is looked up only once the caller is known to administer the company.
    pub fn company_sign_in<E: From<McpError>>(
        &self,
        name: &str,
        recipient: impl FnOnce(&ProjectSlug) -> Result<Option<Speaker>, E>,
    ) -> Result<(ProjectSlug, SignInLink), E> {
        let company = self.administered_company()?;
        let view = self
            .company_view()?
            .with_meter(self.meter.clone(), "mcp.sign-in");
        let visible = view.server(name)?;
        let recipient = recipient(company)?;
        let link = view.make_company_sign_in_link(
            self.home,
            visible,
            recipient.as_ref(),
            self.sign_in_dm,
            Timestamp::now(),
        )?;
        Ok((company.clone(), link))
    }

    /// End a company's own login, for one server or all, declared or not.
    pub fn company_sign_out(
        &self,
        server: Option<&ProjectSlug>,
    ) -> Result<mcp::SignedOut, McpError> {
        let company = self.administered_company()?;
        mcp::sign_out(
            self.home,
            mcp::SignOut::CompanyItself { company, server },
            Timestamp::now(),
            Some(self.meter),
        )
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
    ) -> Result<mcp::SignedOut, McpError> {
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
        mcp::sign_out(self.home, target, Timestamp::now(), Some(self.meter))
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

    /// Nobody is present to act on this refusal, so the operator hears of it.
    fn report_needed_sign_in(&self, view: &View, error: &McpError) {
        let (McpError::CompanySignInNeeded { server, .. }, Some(company), Some(_)) =
            (error, &view.company, &self.caller.session)
        else {
            return;
        };
        if let Err(error) = mcp::_oauth::request_company_sign_in_attention(
            self.home,
            company,
            server,
            Timestamp::now(),
        ) {
            tracing::warn!(target: AUDIT_TARGET,
                event = "mcp_company_sign_in_attention_failed",
                %company,
                server,
                %error,
            );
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
        )
        .inspect_err(|error| self.report_needed_sign_in(&view, error))?;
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
