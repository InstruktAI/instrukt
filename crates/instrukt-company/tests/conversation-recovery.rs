//! What the conversation handler does when the runtime cannot be read, loses a
//! send or no longer has the thread, and which profile a start is made on: its
//! own decisions, on a real state database.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use instrukt_core::home::Home;
use instrukt_core::ids::{ProfileName, SessionRef};
use instrukt_core::state_db::StateDb;
use instrukt_runner::agents::{Availability, AvailabilityStatus, mark_availability};
use instrukt_runner::consumers::KeyedOutcome;
use instrukt_runner::runtime::{DispatchError, RuntimeError, Thread, ThreadLifecycle};
use jiff::Timestamp;

#[path = "support/handler.rs"]
mod handler;
#[path = "support/index.rs"]
mod index;
#[path = "support/publisher.rs"]
mod publisher;
#[path = "support/runtime.rs"]
mod runtime;

use handler::{Hosted, Result, company_home, delivery, handle_until, host, until};
use runtime::{FakeRuntimeAdapter, FakeRuntimeConfig};

const AT: Timestamp = Timestamp::constant(1_893_492_000, 0);
const LATER: Timestamp = Timestamp::constant(1_893_495_600, 0);

/// What the state database holds of a message's turn.
#[derive(Debug)]
struct Turn {
    command: Option<String>,
    failure: Option<String>,
}

/// The turn of `message`, once there is one.
fn turn(home: &Home, message: &str) -> Option<Turn> {
    let db = StateDb::open(home).ok()?;
    db.conn()
        .query_row(
            "SELECT dispatch_command_id, failure FROM conversation_turns WHERE message=?1",
            [message],
            |row| {
                Ok(Turn {
                    command: row.get(0)?,
                    failure: row.get(1)?,
                })
            },
        )
        .ok()
}

fn failed(home: &Home, message: &str) -> bool {
    turn(home, message).is_some_and(|turn| turn.failure.is_some())
}

/// The thread `session`, deleted at T3.
fn gone(session: &SessionRef) -> Thread {
    Thread {
        session: session.clone(),
        project_id: None,
        title: None,
        lifecycle: ThreadLifecycle::Absent,
        branch: None,
        worktree: None,
        provider: None,
        model: None,
        interrupted: false,
        settled: false,
        settled_at: None,
        native_status: "gone".to_owned(),
        run_id: None,
        recent_turns: Vec::new(),
        activity: None,
    }
}

/// A company whose runtime is a double.
struct Company {
    _root: tempfile::TempDir,
    home: Home,
    runtime: Arc<FakeRuntimeAdapter>,
    hosted: Hosted,
}

/// A gate that reads wait at while it is shut. It opens when dropped, so a
/// failing test leaves no read waiting.
struct Shut(Arc<AtomicBool>);

impl Shut {
    fn new(gate: &Arc<AtomicBool>) -> Self {
        gate.store(true, Ordering::SeqCst);
        Self(Arc::clone(gate))
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Company {
    /// `acme` with the direct message `D1` bound to the session its first
    /// message started, returned beside it.
    async fn conversing() -> Result<(Self, SessionRef)> {
        let (root, home) = company_home("")?;
        let company = Self::hosting(root, home, Arc::new(|| AT))?;
        let session = company.start("D1", "opening").await?;
        Ok((company, session))
    }

    fn hosting(
        root: tempfile::TempDir,
        home: Home,
        clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    ) -> Result<Self> {
        let runtime = Arc::new(FakeRuntimeAdapter::new(FakeRuntimeConfig::default()));
        let hosted = host(&home, &runtime, clock)?;
        Ok(Self {
            _root: root,
            home,
            runtime,
            hosted,
        })
    }

    /// From now on `hook` answers reads of a session.
    fn reads(
        &self,
        hook: impl Fn(&SessionRef) -> Option<Result<Thread, RuntimeError>> + Send + Sync + 'static,
    ) {
        *locked(&self.runtime.on_read) = Some(Arc::new(hook));
    }

    /// From now on `hook` decides which sends fail, and how.
    fn sends(&self, hook: impl Fn(&SessionRef) -> Option<DispatchError> + Send + Sync + 'static) {
        *locked(&self.runtime.on_send) = Some(Arc::new(hook));
    }

    /// The sessions started so far.
    fn sessions(&self) -> Vec<SessionRef> {
        locked(&self.runtime.created).clone()
    }

    /// How many messages `session` received.
    fn received(&self, session: &SessionRef) -> usize {
        locked(&self.runtime.sent)
            .iter()
            .filter(|(to, _)| to == session)
            .count()
    }

    /// Hands over the first message of `conversation`, which starts a session.
    async fn start(&self, conversation: &str, message: &str) -> Result<SessionRef> {
        let before = self.sessions().len();
        self.hand_over(
            conversation,
            message,
            1,
            "the conversation's session",
            || self.sessions().len() > before,
        )
        .await?;
        let started = self.sessions().pop();
        Ok(started.ok_or("no session was started")?)
    }

    /// Hands over the `delivered`th delivery of `message` until `reached`.
    async fn hand_over(
        &self,
        conversation: &str,
        message: &str,
        delivered: u64,
        what: &str,
        reached: impl Fn() -> bool,
    ) -> Result<KeyedOutcome> {
        handle_until(
            &self.hosted.handler,
            delivery(conversation, message, delivered, AT)?,
            what,
            reached,
        )
        .await
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[tokio::test]
async fn a_send_that_never_left_keeps_no_identity_and_is_sent_once_later() -> Result {
    let (company, session) = Company::conversing().await?;
    company.sends(|_| {
        Some(DispatchError::BeforeFrame(RuntimeError::Refused(
            "no local server".into(),
        )))
    });

    let outcome = company
        .hand_over("D1", "m1", 1, "the refused send's failure", || {
            failed(&company.home, "m1")
        })
        .await?;

    assert_eq!(outcome, KeyedOutcome::Interrupted);
    let refused = turn(&company.home, "m1").ok_or("no turn")?;
    assert_eq!(refused.command, None);
    assert_eq!(company.received(&session), 0);

    company.sends(|_| None);
    company
        .hand_over("D1", "m1", 2, "the later send", || {
            turn(&company.home, "m1").is_some_and(|turn| turn.command.is_some())
                && company.received(&session) > 0
        })
        .await?;
    assert_eq!(company.received(&session), 1);
    Ok(())
}

#[tokio::test]
async fn a_thread_that_cannot_be_read_is_replaced_only_once_t3_says_it_is_gone() -> Result {
    let (company, old) = Company::conversing().await?;
    company.reads(|_| Some(Err(RuntimeError::Refused("unreachable".into()))));

    company
        .hand_over("D1", "m1", 1, "the failed read", || {
            failed(&company.home, "m1")
        })
        .await?;
    assert_eq!(company.sessions(), std::slice::from_ref(&old));

    let deleted = old.clone();
    company.reads(move |read| (*read == deleted).then(|| Ok(gone(read))));
    assert_reaches_one_successor(&company, &old).await
}

#[tokio::test]
async fn a_question_whose_send_was_lost_moves_to_the_successor_of_a_deleted_thread() -> Result {
    let (company, old) = Company::conversing().await?;
    // T3's answer to the send is lost, and the thread is deleted before it can
    // be asked what it received.
    let deleted = Arc::new(AtomicBool::new(false));
    let (lost, of) = (Arc::clone(&deleted), old.clone());
    company.sends(move |to| {
        (*to == of).then(|| {
            lost.store(true, Ordering::SeqCst);
            DispatchError::AfterFrame(RuntimeError::Refused("acknowledgment lost".into()))
        })
    });
    let of = old.clone();
    company
        .reads(move |read| (*read == of && deleted.load(Ordering::SeqCst)).then(|| Ok(gone(read))));

    company
        .hand_over("D1", "m1", 1, "the lost send", || {
            failed(&company.home, "m1")
        })
        .await?;
    let lost = turn(&company.home, "m1").ok_or("no turn")?;
    assert!(lost.command.is_some());

    assert_reaches_one_successor(&company, &old).await
}

/// `m1`, handed over again, goes once to one successor of `old`.
async fn assert_reaches_one_successor(company: &Company, old: &SessionRef) -> Result {
    company
        .hand_over("D1", "m1", 2, "the question at a successor", || {
            company
                .sessions()
                .iter()
                .any(|session| company.received(session) > 0)
        })
        .await?;
    let sessions = company.sessions();
    assert_eq!(sessions.len(), 2);
    assert_eq!(company.received(&sessions[1]), 1);
    assert_eq!(company.received(old), 0);
    Ok(())
}

#[tokio::test]
async fn a_held_read_of_one_conversation_leaves_another_free() -> Result {
    let (company, first) = Company::conversing().await?;
    // Every read of the first conversation's thread waits while `gate` is shut.
    let gate = Arc::new(AtomicBool::new(false));
    let reading = Arc::new(AtomicBool::new(false));
    let (closed, seen, of) = (Arc::clone(&gate), Arc::clone(&reading), first.clone());
    company.reads(move |read| {
        if *read == of {
            seen.store(true, Ordering::SeqCst);
            while closed.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        None
    });
    let ask = |delivered| -> Result<_> {
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let handler = Arc::clone(&company.hosted.handler);
        let question = delivery("D1", "m1", delivered, AT)?;
        let asked = tokio::spawn(async move { handler.handle(question, stopped).await });
        Ok((stop, asked))
    };

    // The check before a send.
    let shut = Shut::new(&gate);
    let (stop, asked) = ask(1)?;
    until("the held check", || reading.load(Ordering::SeqCst)).await?;
    let second = company.start("D2", "other").await?;
    assert_eq!(company.received(&first), 0);

    // The look back after a send whose answer was lost.
    let of = first.clone();
    company.sends(move |to| {
        (*to == of).then(|| DispatchError::AfterFrame(RuntimeError::Refused("lost".into())))
    });
    drop(shut);
    until("the lost send", || {
        turn(&company.home, "m1")
            .is_some_and(|turn| turn.command.is_some() && turn.failure.is_some())
    })
    .await?;
    stop.send_replace(true);
    assert_eq!(asked.await?, KeyedOutcome::Interrupted);
    let shut = Shut::new(&gate);
    reading.store(false, Ordering::SeqCst);
    let (stop, asked) = ask(2)?;
    until("the held look back", || reading.load(Ordering::SeqCst)).await?;
    company
        .hand_over(
            "D2",
            "next",
            1,
            "the other conversation's next question",
            || company.received(&second) == 1,
        )
        .await?;
    stop.send_replace(true);
    drop(shut);
    assert_eq!(asked.await?, KeyedOutcome::Interrupted);
    Ok(())
}

#[tokio::test]
async fn a_start_reads_a_quota_restriction_on_the_operators_clock() -> Result {
    let (root, home) = company_home("profiles: [claude, codex]\n")?;
    instrukt_core::fsx::write(
        home.agents_file(),
        "schema_version: 5\nroles: {company-agent: {candidates: [{profile: codex, model: gpt-6.1-sol, effort: high}, {profile: claude, model: claude-opus-5-5, effort: high}]}}\n",
    )?;
    mark_availability(
        &home,
        &Availability {
            profile: ProfileName::parse("claude")?,
            model: Some("claude-opus-5-5".to_owned()),
            status: AvailabilityStatus::Unavailable,
            until: Some(LATER),
            reason: Some("quota".into()),
        },
        AT,
    )?;
    let clock = Arc::new(Mutex::new(AT));
    let read = Arc::clone(&clock);
    let company = Company::hosting(root, home, Arc::new(move || *locked(&read)))?;

    company.start("D1", "during").await?;
    *locked(&clock) = LATER;
    company.start("D2", "after").await?;

    let profiles: Vec<Option<String>> = locked(&company.runtime.started)
        .iter()
        .map(|start| Some(start.selection.as_ref()?.profile.to_string()))
        .collect();
    assert_eq!(
        profiles,
        [Some("codex".to_owned()), Some("claude".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn a_company_none_of_whose_profiles_fits_the_role_keeps_its_question_waiting() -> Result {
    let (root, home) = company_home("profiles: [claude]\n")?;
    instrukt_core::fsx::write(
        home.agents_file(),
        "schema_version: 5\ndefault: {candidates: [{profile: codex, model: gpt-6.1-sol}]}\nroles: {company-agent: {candidates: [{profile: codex, model: gpt-6.1-sol}]}}\n",
    )?;
    let company = Company::hosting(root, home, Arc::new(|| AT))?;

    let outcome = company
        .hand_over("D1", "m1", 1, "the operator's cause", || {
            failed(&company.home, "m1")
        })
        .await?;

    assert_eq!(outcome, KeyedOutcome::Interrupted);
    assert!(company.sessions().is_empty());
    let waiting = turn(&company.home, "m1").ok_or("no turn")?;
    assert_eq!(waiting.command, None);
    // The status that the operator's command prints names the waiting question
    // and why it waits.
    let admitted = instrukt_core::config::Admitted::load(&company.home)?.generation;
    let shown = instrukt_company::conversations::status_at(&company.home, AT, Some(&admitted))?
        .conversations
        .ok_or("the state database is not readable")?;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].pending_messages, 1);
    insta::assert_snapshot!(shown[0].failures.join("\n"), @"no model candidate for this role matches the company's allowed profiles. Check the role in agents.yaml and the profiles in company.yaml");
    Ok(())
}
