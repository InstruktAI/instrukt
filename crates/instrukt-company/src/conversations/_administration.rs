//! What the environment's administrator types into a company conversation's
//! thread (`conversations` spec, "Administrative requests typed into the
//! thread"): it admits a single operation under their access there, and is
//! carried to a private thread of its own when they choose one. The
//! conversation keeps its assignment and its members' logins either way.
use std::time::Duration;

use instrukt_core::config::Admitted;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef};
use instrukt_runner::keyed::{self, RuntimeInvocation};
use instrukt_runner::runtime::{
    DispatchError, FollowupAssignment, RuntimeAdapter, RuntimeAssignment, RuntimeStart, Thread,
    TypedInput,
};
use instrukt_runner::sessions::SessionsError;
use instrukt_runner::state::StateError;
use jiff::Timestamp;
use serde::Serialize;

use super::_delivery::{LOCK_WAIT, role_choices};
use super::_speaker::{ConversationBinding, conversation_binding};
use super::{ConversationError, LOG_TARGET};

/// The procedure the private thread works by.
const PROCEDURE: &str = "company/procedure/administration";
/// Maximum wait for the live observation of the caller's own turn.
const OBSERVATION_TIMEOUT: Duration = Duration::from_secs(5);

/// The private thread that took over, and nothing of what it does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdministrationThread {
    pub session: SessionRef,
    /// Where the administrator opens it, when the runtime names an address.
    pub link: Option<String>,
    /// How many typed messages of the running turn it holds.
    pub messages: usize,
}

/// What a person typed into `caller`'s company conversation in the running
/// work, never empty. The caller supplies no text and no identity: the
/// runtime's own record of who typed what decides, read afresh each time. Work
/// without a typed message, and work that cannot be read, is refused.
fn typed_by_administrator(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    caller: &SessionRef,
) -> Result<(ConversationBinding, Vec<TypedInput>), ConversationError> {
    let binding = conversation_binding(home, caller)
        .map_err(StateError::from)?
        .ok_or_else(|| {
            ConversationError::Refused(
                "this session is not bound to an active company conversation".into(),
            )
        })?;
    let typed = adapter
        .read_state_within(caller, OBSERVATION_TIMEOUT)?
        .active_turn()
        .map_or_else(Vec::new, |turn| turn.typed.clone());
    if typed.is_empty() {
        return Err(ConversationError::Refused(
            "nobody typed a message into this thread during the running turn; its work keeps the access it has".into(),
        ));
    }
    Ok((binding, typed))
}

/// Admit one operation of `caller` under the administrator's access, and name
/// the company whose conversation asks for it. Nothing of it is kept.
pub fn admit_administrators_access(
    home: &Home,
    adapter: &dyn RuntimeAdapter,
    caller: &SessionRef,
) -> Result<ProjectSlug, ConversationError> {
    let (binding, typed) = typed_by_administrator(home, adapter, caller)?;
    let inputs = typed
        .iter()
        .map(|input| input.input_id.as_str())
        .collect::<Vec<_>>()
        .join(",");
    tracing::info!(
        target: LOG_TARGET,
        event = "conversation_administrators_access_admitted",
        company = %binding.company,
        session = %caller,
        inputs
    );
    Ok(binding.company)
}

/// Hand every message a person typed during `caller`'s running turn to the
/// conversation's private administrative thread, each word for word and once.
pub fn hand_to_administration(
    home: &Home,
    admitted: &Admitted,
    adapter: &dyn RuntimeAdapter,
    caller: &SessionRef,
    now: Timestamp,
) -> Result<AdministrationThread, ConversationError> {
    let (binding, typed) = typed_by_administrator(home, adapter, caller)?;
    let invocation = RuntimeInvocation::acquire(home, LOCK_WAIT)?;
    let thread = private_thread(&invocation, admitted, adapter, &binding, caller, now)?;
    for input in &typed {
        send_once(adapter, &thread.session, input)?;
    }
    tracing::info!(
        target: LOG_TARGET,
        event = "conversation_administration_opened",
        company = %binding.company,
        source = %caller,
        session = %thread.session,
        messages = typed.len()
    );
    Ok(AdministrationThread {
        link: instrukt_runner::anomaly::best_effort_thread_link(adapter, &thread.session),
        session: thread.session,
        messages: typed.len(),
    })
}

/// Start, find or replace the private thread of `caller`'s thread. Its opening
/// is the assignment alone, so a successor repeats no request.
fn private_thread(
    invocation: &RuntimeInvocation,
    admitted: &Admitted,
    adapter: &dyn RuntimeAdapter,
    binding: &ConversationBinding,
    caller: &SessionRef,
    now: Timestamp,
) -> Result<Thread, ConversationError> {
    let request = RuntimeStart {
        place: None,
        selection: None,
        selection_evidence: None,
        checkout: invocation.home().company_dir(&binding.company),
        title: format!("{} · administration", binding.title),
        key: format!(
            "instrukt:administration:{}",
            keyed::encode(&caller.to_string())
        ),
        brief: assignment(&binding.company, caller),
        worktree: None,
        launch_modes: None,
        native_launch: None,
        candidates: Some(role_choices(admitted, &binding.company, &binding.role)?),
    };
    let started = keyed::start(
        adapter,
        &RuntimeAssignment {
            bindings: None,
            invocation,
            project: None,
            request: &request,
            existing_worktree: None,
            turn_files: &[],
            now,
        },
    );
    let launch = match started {
        Err(SessionsError::Gone(session)) => keyed::succeed(
            adapter,
            &FollowupAssignment {
                bindings: None,
                original_request: Some(&request),
                invocation,
                request: &request,
                session: &session,
                worktree_path: None,
                project: None,
                now,
            },
        )?,
        started => started?,
    };
    Ok(launch.thread)
}

fn assignment(company: &ProjectSlug, source: &SessionRef) -> String {
    instrukt_runner::control::Control::Assignment.frame(&format!(
        "instrukt administration assignment\nProcedure: {PROCEDURE}\nCompany: {company}\nSource conversation: {source}\nLoad `instrukt docs get {PROCEDURE} --closure` before handling the first message.\n"
    ))
}

/// The command identity comes from the typed message itself, and the runtime
/// answers a repeated one with its first outcome: handing over again, also
/// from a turn that continues this one, sends only what is new.
fn send_once(
    adapter: &dyn RuntimeAdapter,
    session: &SessionRef,
    input: &TypedInput,
) -> Result<(), ConversationError> {
    let command = format!("instrukt:administration:{}", input.input_id);
    adapter
        .dispatch_send(session, &command, input.text.as_str(), &[], &mut || Ok(()))
        .map_err(DispatchError::into_inner)?;
    Ok(())
}
