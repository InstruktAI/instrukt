//! Deliver recorded approvals to the current live claimant after work transactions.
use crate::inputs::{self, Entry, InputKind, Intent};
use crate::keyed::RuntimeInvocation;
use crate::runtime::RuntimeAdapter;
use crate::sessions::{SessionState, SessionsError};
use crate::state::{self, RunnerState, StateError};
use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::Timestamp;

pub(crate) fn approvals(
    invocation: &RuntimeInvocation,
    adapter: &dyn RuntimeAdapter,
    now: Timestamp,
) -> Result<(), SessionsError> {
    let state = RunnerState::new(invocation.home());
    let machine = instrukt_core::machine::machine_id(invocation.home())
        .map_err(|e| SessionsError::Refused(e.to_string()))?;
    let notices=state.read(|conn,path|{
        let mut q=conn.prepare("SELECT a.todo_id,a.decision_sequence,a.content,CASE WHEN (a.target IS NOT NULL AND a.target != t.claim_session) OR julianday(t.claim_at)>julianday(json_extract(a.content,'$.at')) OR EXISTS (SELECT 1 FROM session_bindings b WHERE b.todo_id=t.id AND b.session=t.claim_session AND b.released_at IS NULL AND json_extract(b.evidence,'$.assignment')='task') THEN NULL ELSE t.claim_session END FROM approval_attention a LEFT JOIN todos t ON t.id=a.todo_id WHERE a.state='pending' AND (t.claim_machine IS NULL OR t.claim_machine=?1)").map_err(state::sql(path))?;
        q.query_map([machine.to_string()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?))).map_err(state::sql(path))?.collect::<Result<Vec<_>,_>>().map_err(state::sql(path))
    })?.unwrap_or_default();
    for (todo, seq, content, claim) in notices {
        let result = (|| -> Result<(), SessionsError> {
            let Some(claim) = claim else {
                return finish_approval(&state, &todo, seq, "no-live-claim", None)
                    .map_err(Into::into);
            };
            let target =
                SessionRef::parse(&claim).map_err(|e| SessionsError::Refused(e.to_string()))?;
            if adapter.read_state(&target)?.state() == SessionState::Gone {
                return finish_approval(&state, &todo, seq, "no-live-claim", None)
                    .map_err(Into::into);
            }
            let id = format!("approval:{todo}:{seq}");
            let notice: serde_json::Value = serde_json::from_str(&content).map_err(|e| {
                SessionsError::Refused(format!(
                    "approval attention {todo}/{seq} is unreadable: {e}"
                ))
            })?;
            let arrived_at = notice
                .get("arrived_at")
                .and_then(|v| v.as_str())
                .map(str::parse::<Timestamp>)
                .transpose()
                .map_err(|e| SessionsError::Refused(e.to_string()))?
                .unwrap_or(now);
            state.write::<_,StateError>(|tx|{
                // Revalidate the claim in the transaction that binds the queued input.
                let current=tx.query_row("SELECT t.claim_session FROM todos t JOIN approval_attention a ON a.todo_id=t.id WHERE t.id=?1 AND a.decision_sequence=?2 AND t.claim_machine=?3 AND (a.target IS NULL OR a.target=t.claim_session) AND julianday(t.claim_at)<=julianday(json_extract(a.content,'$.at'))",params![todo,seq,machine.to_string()],|r|r.get::<_,Option<String>>(0)).optional().map_err(state::sql(&state::db_path(tx)))?.flatten();
                if current.as_deref()!=Some(&claim){return Ok(());}
                inputs::retain(tx,&target,&Entry{id:&id,kind:InputKind::Approval, assignment:None,source_at:notice.get("source_at").or_else(||notice.get("at")).and_then(|v|v.as_str()),arrived_at,intent:Intent::Asap,content:&content})?;
                tx.execute("UPDATE approval_attention SET target=?3,input_id=?4,failure=NULL WHERE todo_id=?1 AND decision_sequence=?2",params![todo,seq,claim,id]).map_err(state::sql(&state::db_path(tx)))?;Ok(())
            })?;
            match inputs::outcome(&state, &target, &id)? {
                inputs::InputOutcome::Accepted | inputs::InputOutcome::Entered => {
                    finish_approval(&state, &todo, seq, "accepted", None)?;
                }
                inputs::InputOutcome::Pending
                | inputs::InputOutcome::Unconfirmed
                | inputs::InputOutcome::SetAside
                | inputs::InputOutcome::Failed => {}
            }
            Ok(())
        })();
        if let Err(error) = result {
            finish_approval(&state, &todo, seq, "pending", Some(&error.to_string()))?;
            tracing::warn!(event="approval_attention_failed",todo=%todo,error=%error);
        }
    }
    Ok(())
}
fn finish_approval(
    state: &RunnerState,
    todo: &str,
    seq: u64,
    outcome: &str,
    failure: Option<&str>,
) -> Result<(), StateError> {
    state.write(|tx|{tx.execute("UPDATE approval_attention SET state=?3,failure=?4 WHERE todo_id=?1 AND decision_sequence=?2",params![todo,seq,outcome,failure]).map_err(state::sql(&state::db_path(tx)))?;Ok(())})
}

fn has_pending_approval_work(state: &RunnerState) -> Result<bool, StateError> {
    Ok(state
        .read(|conn, path| {
            conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM approval_attention WHERE state='pending') \
                 OR EXISTS(SELECT 1 FROM runtime_inputs WHERE kind='approval' \
                 AND (state IN ('pending','selected','accepted') OR (state='entered' AND watch_run=1)))",
                [],
                |r| r.get::<_, bool>(0),
            )
            .map_err(state::sql(path))
        })?
        .unwrap_or(false))
}

/// A synchronous work command attempts attention only after its work transaction closed.
pub fn deliver_approval_attention(
    home: &instrukt_core::home::Home,
    env: &instrukt_core::config::Env,
    runtimes: &crate::runtime::RuntimeRegistry,
    work: Option<&dyn crate::interfaces::SessionBindings>,
    now: Timestamp,
) -> Result<(), SessionsError> {
    let state = RunnerState::new(home);
    if !has_pending_approval_work(&state)? {
        return Ok(());
    }
    let runtime = instrukt_core::config::Configuration::load_global(home)?.runner_runtime()?;
    let Some(invocation) = RuntimeInvocation::try_acquire(home)? else {
        return Ok(());
    };
    let adapter = runtimes.adapter(runtime.name(), env)?;
    approvals(&invocation, adapter.as_ref(), now)?;
    inputs::pump_all(
        &invocation,
        adapter.as_ref(),
        work,
        inputs::PumpGates::default(),
        now,
    )?;
    settle_approvals(&state)?;
    Ok(())
}

pub(crate) fn settle_terminal_approvals(
    tx: &instrukt_core::state_db::rusqlite::Transaction<'_>,
) -> Result<(), StateError> {
    tx.execute("UPDATE approval_attention AS a SET (state,failure,content)=(SELECT i.state,i.failure,CASE WHEN i.state='set_aside' THEN i.content ELSE a.content END FROM runtime_inputs i WHERE i.input_id=a.input_id AND (i.runtime || ':' || i.session)=a.target) WHERE a.state IN ('pending','accepted') AND EXISTS (SELECT 1 FROM runtime_inputs i WHERE i.input_id=a.input_id AND (i.runtime || ':' || i.session)=a.target AND i.state IN ('unconfirmed','set_aside'))",[]).map_err(state::sql(&state::db_path(tx)))?;
    Ok(())
}

pub(crate) fn settle_approvals(state: &RunnerState) -> Result<(), StateError> {
    state.write(|tx|{
        settle_terminal_approvals(tx)?;
        tx.execute("UPDATE approval_attention SET failure=(SELECT i.failure FROM runtime_inputs i WHERE i.input_id=approval_attention.input_id AND (i.runtime || ':' || i.session)=approval_attention.target), state=CASE WHEN EXISTS (SELECT 1 FROM runtime_inputs i WHERE i.input_id=approval_attention.input_id AND (i.runtime || ':' || i.session)=approval_attention.target AND i.state IN ('accepted','entered')) THEN 'accepted' ELSE state END WHERE state='pending'",[]).map_err(state::sql(&state::db_path(tx)))?;Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::config::Env;
    use instrukt_core::home::Home;

    #[test]
    fn deliver_approval_attention_skips_runtime_when_only_github_mentions_exist() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().join("home"));
        let state = RunnerState::new(&home);
        let session = SessionRef::parse("t3:mention-only").unwrap();
        let now: Timestamp = "2026-11-27T10:00:00Z".parse().unwrap();

        state
            .write::<_, StateError>(|tx| {
                inputs::retain(
                    tx,
                    &session,
                    &Entry {
                        id: "github-mention:todo-1:issue-comment:1",
                        kind: InputKind::GitHubMention,
                        assignment: None,
                        source_at: None,
                        arrived_at: now,
                        intent: Intent::Asap,
                        content: r#"{"mention":true}"#,
                    },
                )
            })
            .unwrap();

        let empty_registry = crate::runtime::RuntimeRegistry::new();
        deliver_approval_attention(&home, &Env::default(), &empty_registry, None, now).unwrap();

        // Once an active approval input exists, the pre-check lets delivery proceed
        // into runtime lookup (which fails against the empty registry).
        state
            .write::<_, StateError>(|tx| {
                inputs::retain(
                    tx,
                    &session,
                    &Entry {
                        id: "approval:todo-1:1",
                        kind: InputKind::Approval,
                        assignment: None,
                        source_at: None,
                        arrived_at: now,
                        intent: Intent::Asap,
                        content: r#"{"approval":true}"#,
                    },
                )
            })
            .unwrap();
        assert!(
            deliver_approval_attention(&home, &Env::default(), &empty_registry, None, now).is_err()
        );
    }
}
