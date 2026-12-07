//! Per-connection supervision workers of the connector host: listener,
//! watermark read-back scanning, working status, in-memory unavailable
//! notices, and private MCP sign-in DM delivery, together with outside-gate
//! pacing for status updates.
mod _read_back;
mod _sign_in;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use tokio::task::{AbortHandle, JoinSet};

use instrukt_connector::{Connector, PermissionCheck, Place, Status};
use instrukt_core::ids::ProjectSlug;
use instrukt_outside::Wait;

use crate::conversations;

use super::{
    AdmittedPermission, Connection, LOG_TARGET, after_failure, listen, sleep_until, stopped,
};

/// How often the working pass looks at what is unfinished.
const STATUS_TICK: Duration = Duration::from_secs(1);

/// The calls the outside gate answered with a wait, each owed until that
/// wait's moment: the part that made a call honours the wait it was handed,
/// also when a pass is woken early, whatever the wait's extent.
struct Owed<K>(HashMap<K, Wait>);

impl<K> Default for Owed<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Eq + std::hash::Hash> Owed<K> {
    /// The wait `call` is still owed at `now`, if any; a passed wait is
    /// forgotten.
    fn pending(&mut self, call: &K, now: Instant) -> Option<Wait> {
        match self.0.get(call) {
            Some(wait) if now < wait.until() => Some(wait.clone()),
            Some(_) => {
                self.0.remove(call);
                None
            }
            None => None,
        }
    }

    /// What the outside gate answered `call` with: its wait, or none.
    fn answered(&mut self, call: K, wait: Option<&Wait>) {
        match wait {
            Some(wait) => {
                self.0.insert(call, wait.clone());
            }
            None => {
                self.0.remove(&call);
            }
        }
    }
}

/// Let active calls report their results before aborting a worker that does
/// not stop. All tasks are owned by the connector generation.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(60);

pub(super) async fn supervise(
    connection: Arc<Connection>,
    admitted_permission: AdmittedPermission,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    if *stop.borrow() {
        return Ok(());
    }
    let (shutdown, stopping) = watch::channel(false);
    let scans = Arc::new(Notify::new());
    let mut workers = JoinSet::new();
    workers.spawn({
        let (connection, stopping, scans) = (
            Arc::clone(&connection),
            stopping.clone(),
            Arc::clone(&scans),
        );
        async move {
            listen(&connection, stopping, scans).await;
            "listener"
        }
    });
    workers.spawn({
        let (connection, stopping) = (Arc::clone(&connection), stopping.clone());
        async move {
            status_worker(&connection, stopping).await;
            "status"
        }
    });
    workers.spawn({
        let (connection, stopping) = (Arc::clone(&connection), stopping.clone());
        async move {
            notice_worker(&connection, stopping).await;
            "notice"
        }
    });
    workers.spawn({
        let (connection, stopping) = (Arc::clone(&connection), stopping.clone());
        async move {
            _sign_in::worker(&connection, stopping).await;
            "sign-in"
        }
    });
    if let AdmittedPermission::Degraded(initial_wait) = admitted_permission {
        let (connection, stopping) = (Arc::clone(&connection), stopping.clone());
        workers.spawn(async move {
            permission_recheck_worker(&connection, initial_wait, stopping).await;
            "permission-recheck"
        });
    }
    workers.spawn(async move {
        _read_back::worker(&connection, stopping, &scans).await;
        "read-back"
    });

    let result = tokio::select! {
        biased;
        () = stopped(&mut stop) => Ok(()),
        exit = workers.join_next() => Err(match exit {
            Some(Ok(worker)) => format!("the connector's {worker} worker stopped unexpectedly"),
            Some(Err(error)) => format!("a connector worker failed: {error}"),
            None => "the connector's workers stopped unexpectedly".into(),
        }),
    };
    shutdown.send_replace(true);
    if tokio::time::timeout(SHUTDOWN_GRACE, async {
        while let Some(exit) = workers.join_next().await {
            if let Err(error) = exit {
                tracing::error!(target: LOG_TARGET, event = "connector_worker_failed", %error);
            }
        }
    })
    .await
    .is_err()
    {
        tracing::warn!(target: LOG_TARGET, event = "connector_shutdown_timed_out");
        workers.shutdown().await;
    }
    result
}

/// Re-checks provider permissions while a degraded connector serves (for
/// example, a Slack app installed before `files:read`), clearing the standing
/// finding automatically once `PermissionCheck::Ready` returns. Parks until
/// shutdown after clearing so `supervise`'s `JoinSet` never mistakes normal
/// completion for an unexpected worker exit.
async fn permission_recheck_worker(
    connection: &Connection,
    initial_wait: Option<Wait>,
    mut stop: watch::Receiver<bool>,
) {
    let mut wait = initial_wait;
    while !*stop.borrow() {
        let until = after_failure(wait.as_ref(), Instant::now());
        tokio::select! {
            biased;
            () = stopped(&mut stop) => return,
            () = sleep_until(until) => {}
        }
        if *stop.borrow() {
            return;
        }
        let result = match connection.open() {
            Ok(connector) => connector.check_permissions().await,
            Err(error) => Err(error),
        };
        match result {
            Ok(PermissionCheck::Ready) => {
                connection.set_permission_finding(None);
                stopped(&mut stop).await;
                return;
            }
            Ok(PermissionCheck::Degraded {
                finding,
                wait: next_wait,
            }) => {
                connection.set_permission_finding(Some(finding));
                wait = next_wait;
            }
            Err(error) => {
                tracing::debug!(
                    target: LOG_TARGET,
                    event = "connector_permission_recheck_failed",
                    company = %connection.company,
                    connector = %connection.key,
                    error = %error,
                );
                wait = error.wait;
            }
        }
    }
}

/// Evaluate notice eligibility in memory on `conversations::INTAKE_INTERVAL`.
/// Each member and conversation has at most one delivery in flight.
async fn notice_worker(connection: &Arc<Connection>, mut stop: watch::Receiver<bool>) {
    let Connection { company, key, .. } = connection.as_ref();
    let mut pending = BTreeMap::<_, AbortHandle>::new();
    let mut tasks = JoinSet::new();
    while !*stop.borrow() {
        while let Some(result) = tasks.try_join_next() {
            if let Err(error) = result {
                tracing::warn!(target: LOG_TARGET, event = "conversation_notice_worker_failed", company = %company, connector = key, %error);
            }
        }
        pending.retain(|_, task| !task.is_finished());
        let now = connection.connectors.now();
        for notice in conversations::notices(&connection.ephemeral, company, key, now) {
            let member = (notice.conversation.clone(), notice.sender.clone());
            pending.entry(member).or_insert_with(|| {
                let connection = Arc::clone(connection);
                tasks.spawn(async move { deliver_notice(&connection, &notice).await })
            });
        }
        tokio::select! {
            () = stopped(&mut stop) => break,
            () = sleep_until(Instant::now() + conversations::INTAKE_INTERVAL) => {}
        }
    }
    while let Some(result) = tasks.join_next().await {
        if let Err(error) = result {
            tracing::warn!(target: LOG_TARGET, event = "conversation_notice_worker_failed", company = %company, connector = key, %error);
        }
    }
}

/// Decide in memory, then make one best-effort provider post without a lock.
async fn deliver_notice(connection: &Connection, notice: &conversations::Notice) {
    let Connection { company, key, .. } = connection;
    let connector = match connection.open() {
        Ok(connector) => connector,
        Err(error) => {
            tracing::warn!(target: LOG_TARGET, event = "conversation_notice_failed", company = %company, connector = key, error = %error);
            return;
        }
    };
    let step = conversations::notice_step(
        &connection.ephemeral,
        company,
        key,
        notice,
        connection.connectors.now(),
    );
    if step == conversations::NoticeStep::Post {
        let outcome = connector
            .unavailable_notice(&notice.conversation, &notice.sender)
            .await
            .map_err(|error| error.to_string());
        tracing::info!(
            target: LOG_TARGET,
            event = "conversation_notice_posted",
            company = %company,
            connector = key,
            accepted = outcome.is_ok()
        );
        if let Err(error) = outcome {
            tracing::warn!(target: LOG_TARGET, event = "conversation_notice_failed", company = %company, connector = key, %error);
        }
    }
}

/// What one status shows for the unfinished messages it serves: the
/// unavailable text while every one of them has its interval open;
/// otherwise the newest message the agent has written in the running turn,
/// or the working text before it has one.
fn shown(statuses: &[&Status]) -> Status {
    if !statuses.is_empty()
        && statuses
            .iter()
            .all(|status| **status == Status::Unavailable)
    {
        return Status::Unavailable;
    }
    statuses
        .iter()
        .find_map(|status| match status {
            Status::Update(update) => Some(Status::Update(update.clone())),
            _ => None,
        })
        .unwrap_or(Status::Working)
}

/// What one status pass does: the places to set (unfinished work whose
/// status was not set yet, shows something else now, or was set `refresh`
/// ago or more) and the places to clear (set by this process, with no
/// unfinished work left).
#[derive(Debug, PartialEq, Eq)]
struct StatusPass {
    set: Vec<(Place, Status)>,
    clear: Vec<Place>,
}

fn status_pass(
    wanted: &BTreeMap<Place, Status>,
    attempted: &HashMap<Place, (Instant, Status)>,
    owed: &mut Owed<Place>,
    now: Instant,
    refresh: Option<Duration>,
) -> StatusPass {
    let set = wanted
        .iter()
        .filter(|(place, _)| owed.pending(place, now).is_none())
        .filter(|(place, status)| {
            attempted.get(*place).is_none_or(|(at, shown)| {
                shown != *status
                    || refresh
                        .is_some_and(|interval| now.saturating_duration_since(*at) >= interval)
            })
        })
        .map(|(place, status)| (place.clone(), status.clone()))
        .collect();
    let mut clear: Vec<Place> = attempted
        .keys()
        .filter(|place| !wanted.contains_key(*place))
        .cloned()
        .collect();
    clear.retain(|place| owed.pending(place, now).is_none());
    clear.sort();
    StatusPass { set, clear }
}

/// The status for one company, a courtesy kept on a best-effort basis apart
/// from conversation delivery, so no status call holds a message. Reads the
/// in-memory `EphemeralTracker` and lock-free `state/company-turn-status/`
/// files on `STATUS_TICK` and on admission/state transitions.
async fn status_worker(connection: &Connection, mut stop: watch::Receiver<bool>) {
    let Connection {
        home, company, key, ..
    } = connection;
    let mut attempted: HashMap<Place, (Instant, Status)> = HashMap::new();
    let mut owed = Owed::default();
    let mut failing: Option<String> = None;
    while !*stop.borrow() {
        let pass = connection
            .open()
            .map_err(|error| error.to_string())
            .map(|connector| {
                let unfinished =
                    conversations::unfinished(&connection.ephemeral, home, company, key);
                (connector, unfinished)
            });
        match pass {
            Ok((connector, unfinished)) => {
                if let Some(cause) = failing.take() {
                    tracing::info!(target: LOG_TARGET, event = "connector_status_recovered", company = %company, cause = %cause);
                }
                keep(
                    connector.as_ref(),
                    company,
                    key,
                    &unfinished,
                    &mut attempted,
                    &mut owed,
                    &stop,
                )
                .await;
            }
            Err(cause) => {
                if failing.as_deref() != Some(cause.as_str()) {
                    tracing::warn!(target: LOG_TARGET, event = "connector_status_unprepared", company = %company, error = %cause);
                    failing = Some(cause);
                }
            }
        }
        tokio::select! {
            () = stopped(&mut stop) => break,
            () = connection.ephemeral.status_notified() => {}
            () = sleep_until(Instant::now() + STATUS_TICK) => {}
        }
    }
}

/// What each place with unfinished work shows, where `connector` places
/// each message.
fn wanted(
    connector: &dyn Connector,
    unfinished: &[conversations::Unfinished],
) -> BTreeMap<Place, Status> {
    let mut served: BTreeMap<Place, Vec<&Status>> = BTreeMap::new();
    for message in unfinished {
        served
            .entry(connector.place(&message.conversation, &message.message))
            .or_default()
            .push(&message.status);
    }
    served
        .into_iter()
        .map(|(place, statuses)| (place, shown(&statuses)))
        .collect()
}

/// One status pass on `connector`: set what stays and is due or changed,
/// clear once what no longer stays. Each call's outcome is only logged.
async fn keep(
    connector: &dyn Connector,
    company: &ProjectSlug,
    key: &str,
    unfinished: &[conversations::Unfinished],
    attempted: &mut HashMap<Place, (Instant, Status)>,
    owed: &mut Owed<Place>,
    stop: &watch::Receiver<bool>,
) {
    let wanted = wanted(connector, unfinished);
    let now = Instant::now();
    let refresh = connector.limits().working_refresh;
    let pass = status_pass(&wanted, attempted, owed, now, refresh);
    for (place, status) in pass.set {
        if *stop.borrow() {
            return;
        }
        let wait = call(connector, company, key, &place, Some(&status)).await;
        if wait.is_none() {
            attempted.insert(place.clone(), (now, status));
        }
        owed.answered(place, wait.as_ref());
    }
    for place in pass.clear {
        if *stop.borrow() {
            return;
        }
        let wait = call(connector, company, key, &place, None).await;
        if wait.is_none() {
            attempted.remove(&place);
        }
        owed.answered(place, wait.as_ref());
    }
}

/// Show `status` at `place`, best effort; the outside gate's wait when it
/// answered with one, which leaves the call owed.
async fn call(
    connector: &dyn Connector,
    company: &ProjectSlug,
    key: &str,
    place: &Place,
    status: Option<&Status>,
) -> Option<Wait> {
    match connector.status(place, status).await {
        Ok(()) => None,
        Err(error) => {
            tracing::debug!(target: LOG_TARGET, event = "connector_status_skipped", company = %company, connector = key, error = %error);
            error.wait
        }
    }
}

#[cfg(test)]
mod test_connector {
    use instrukt_connector::{
        Admission, Captured, Connector, ConnectorError, Inbox, Limits, Place, Status,
    };

    pub(super) struct TestConnector {
        pub limits: Limits,
        pub per_message: bool,
    }

    #[async_trait::async_trait]
    impl Connector for TestConnector {
        fn limits(&self) -> Limits {
            self.limits
        }
        async fn listen(
            &self,
            _: std::sync::Arc<dyn Inbox>,
            _: tokio::sync::watch::Receiver<bool>,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn admit(&self, _: &str) -> Admission {
            Admission::NotOwn
        }
        async fn capture(&self, _: &str, _: &str, text: &str) -> Result<Captured, ConnectorError> {
            Ok(Captured {
                display: None,
                text: text.to_owned(),
                accompanying: Default::default(),
            })
        }
        async fn answer(
            &self,
            _: &str,
            _: &str,
        ) -> Result<instrukt_connector::AnswerReceipt, instrukt_connector::AnswerError> {
            Ok(instrukt_connector::AnswerReceipt::default())
        }
        async fn turn_away(
            &self,
            _: &str,
            _: instrukt_connector::RefusalReason,
        ) -> Result<(), ConnectorError> {
            Ok(())
        }
        async fn unavailable_notice(&self, _: &str, _: &str) -> Result<(), ConnectorError> {
            Ok(())
        }
        fn place(&self, conversation: &str, message: &str) -> Place {
            if self.per_message {
                Place(conversation.to_owned(), message.to_owned())
            } else {
                Place(conversation.to_owned(), conversation.to_owned())
            }
        }
        async fn status(&self, _: &Place, _: Option<&Status>) -> Result<(), ConnectorError> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::time::{Duration, Instant};

    use instrukt_connector::{Connector, Limits, Place, Status};

    use crate::conversations;

    use super::super::wait_after;
    use super::test_connector::TestConnector;
    use super::{Owed, shown, status_pass, wanted};

    fn connector(per_message: bool) -> TestConnector {
        TestConnector {
            limits: Limits {
                message_chars: 100,
                working_refresh: Some(Duration::from_secs(30)),
            },
            per_message,
        }
    }

    fn unfinished(messages: &[(&str, &str, Status)]) -> Vec<conversations::Unfinished> {
        messages
            .iter()
            .map(
                |(conversation, message, status)| conversations::Unfinished {
                    conversation: (*conversation).to_owned(),
                    message: (*message).to_owned(),
                    sender: "USTEVEN".to_owned(),
                    since: None,
                    status: status.clone(),
                },
            )
            .collect()
    }

    fn place(connector: &TestConnector, conversation: &str, message: &str) -> Place {
        connector.place(conversation, message)
    }

    #[test]
    fn the_status_pass_sets_new_changed_and_due_places_and_clears_finished_ones() {
        let connector = connector(false);
        let base = Instant::now();
        let refresh = connector.limits.working_refresh;
        let wanted = wanted(
            &connector,
            &unfinished(&[
                ("C1", "1", Status::Working),
                ("C1", "2", Status::Working),
                ("C2", "3", Status::Working),
            ]),
        );
        let first = status_pass(
            &wanted,
            &HashMap::new(),
            &mut Owed::default(),
            base,
            refresh,
        );
        assert_eq!(
            first.set,
            [
                (place(&connector, "C1", "1"), Status::Working),
                (place(&connector, "C2", "3"), Status::Working)
            ]
        );
        assert!(first.clear.is_empty());
        let mut attempted: HashMap<Place, (Instant, Status)> = first
            .set
            .iter()
            .map(|(place, status)| (place.clone(), (base, status.clone())))
            .collect();
        let early = status_pass(
            &wanted,
            &attempted,
            &mut Owed::default(),
            base + Duration::from_secs(29),
            refresh,
        );
        assert!(early.set.is_empty());
        let changed = BTreeMap::from([(place(&connector, "C1", "1"), Status::Unavailable)]);
        let next = status_pass(
            &changed,
            &attempted,
            &mut Owed::default(),
            base + Duration::from_secs(1),
            refresh,
        );
        assert_eq!(
            next.set,
            [(place(&connector, "C1", "1"), Status::Unavailable)]
        );
        let later = BTreeMap::from([(place(&connector, "C1", "1"), Status::Working)]);
        let due = status_pass(
            &later,
            &attempted,
            &mut Owed::default(),
            base + Duration::from_secs(30),
            refresh,
        );
        assert_eq!(due.set, [(place(&connector, "C1", "1"), Status::Working)]);
        assert_eq!(due.clear, [place(&connector, "C2", "3")]);
        attempted.insert(place(&connector, "C1", "1"), (base, Status::Working));
        let once = status_pass(
            &later,
            &attempted,
            &mut Owed::default(),
            base + Duration::from_secs(600),
            None,
        );
        assert!(once.set.is_empty());
    }

    #[test]
    fn the_status_pass_follows_where_the_connector_places_each_message() {
        let connector = connector(true);
        let wanted = wanted(
            &connector,
            &unfinished(&[("D1", "1", Status::Working), ("D1", "2", Status::Working)]),
        );
        let pass = status_pass(
            &wanted,
            &HashMap::new(),
            &mut Owed::default(),
            Instant::now(),
            None,
        );
        assert_eq!(pass.set.len(), 2);
    }

    #[test]
    fn one_status_says_unavailable_only_while_every_message_it_serves_is() {
        let update = Status::Update("Reading the release notes.".to_owned());
        assert_eq!(
            shown(&[&Status::Unavailable, &Status::Unavailable]),
            Status::Unavailable
        );
        assert_eq!(shown(&[&Status::Unavailable, &update]), update);
        assert_eq!(
            shown(&[&Status::Unavailable, &Status::Working]),
            Status::Working
        );
        assert_eq!(shown(&[&Status::Working, &update]), update);
    }

    #[test]
    fn a_status_call_answered_with_a_wait_is_not_made_again_before_its_moment() {
        let conn = connector(true);
        let waiting = place(&conn, "C1", "1.1");
        let other = place(&conn, "C1", "1.2");
        let wanted = BTreeMap::from([
            (waiting.clone(), Status::Working),
            (other.clone(), Status::Working),
        ]);
        let base = Instant::now();
        let mut owed = Owed::default();
        owed.answered(
            waiting.clone(),
            Some(&wait_after(base, Duration::from_secs(1))),
        );
        let early = status_pass(&wanted, &HashMap::new(), &mut owed, base, None);
        assert_eq!(early.set, [(other.clone(), Status::Working)]);
        let due = status_pass(
            &wanted,
            &HashMap::new(),
            &mut owed,
            base + Duration::from_secs(1),
            None,
        );
        assert_eq!(
            due.set,
            [(waiting, Status::Working), (other, Status::Working)]
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn degraded_admission_preserves_finding_survives_recheck_error_and_clears_on_ready() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        use instrukt_connector::{
            Admission, Captured, ConnectorError, Inbox, PermissionCheck, Place, Status,
        };
        use instrukt_core::config::{Admitted, Current, Env};
        use instrukt_core::home::Home;
        use instrukt_core::ids::ProjectSlug;
        use instrukt_runner::interfaces::ConversationPublisher;
        use jiff::Timestamp;
        use tokio::sync::watch;

        use super::super::super::conversations::{ConnectionState, EphemeralTracker};
        use super::super::stopped;
        use super::super::wait_after;
        use super::super::{AdmittedPermission, Connection, Connectors, admit_connector};
        use super::supervise;

        struct NoopPublisher;
        impl ConversationPublisher for NoopPublisher {
            fn publish(&self, _msg_id: &str, _payload: Vec<u8>) -> Result<(), String> {
                Ok(())
            }
        }

        struct ScriptedConnector {
            checks: Arc<Mutex<VecDeque<Result<PermissionCheck, ConnectorError>>>>,
        }

        #[async_trait::async_trait]
        impl Connector for ScriptedConnector {
            async fn check_permissions(&self) -> Result<PermissionCheck, ConnectorError> {
                self.checks
                    .lock()
                    .unwrap()
                    .pop_front()
                    .unwrap_or(Ok(PermissionCheck::Ready))
            }
            fn limits(&self) -> Limits {
                Limits {
                    message_chars: 100,
                    working_refresh: None,
                }
            }
            async fn listen(
                &self,
                inbox: Arc<dyn Inbox>,
                mut shutdown: watch::Receiver<bool>,
            ) -> Result<(), ConnectorError> {
                inbox.connected();
                stopped(&mut shutdown).await;
                Ok(())
            }
            async fn admit(&self, _: &str) -> Admission {
                Admission::NotOwn
            }
            async fn capture(
                &self,
                _: &str,
                _: &str,
                text: &str,
            ) -> Result<Captured, ConnectorError> {
                Ok(Captured {
                    display: None,
                    text: text.to_owned(),
                    accompanying: Default::default(),
                })
            }
            async fn answer(
                &self,
                _: &str,
                _: &str,
            ) -> Result<instrukt_connector::AnswerReceipt, instrukt_connector::AnswerError>
            {
                Ok(Default::default())
            }
            async fn turn_away(
                &self,
                _: &str,
                _: instrukt_connector::RefusalReason,
            ) -> Result<(), ConnectorError> {
                Ok(())
            }
            async fn unavailable_notice(&self, _: &str, _: &str) -> Result<(), ConnectorError> {
                Ok(())
            }
            fn place(&self, conversation: &str, message: &str) -> Place {
                Place(conversation.to_owned(), message.to_owned())
            }
            async fn status(&self, _: &Place, _: Option<&Status>) -> Result<(), ConnectorError> {
                Ok(())
            }
        }

        struct ScriptedConnectors {
            checks: Arc<Mutex<VecDeque<Result<PermissionCheck, ConnectorError>>>>,
        }
        impl Connectors for ScriptedConnectors {
            fn open(
                &self,
                _: &Admitted,
                _: &ProjectSlug,
                _: &str,
            ) -> Result<Box<dyn Connector>, ConnectorError> {
                Ok(Box::new(ScriptedConnector {
                    checks: Arc::clone(&self.checks),
                }))
            }
            fn now(&self) -> Timestamp {
                "2026-11-20T10:00:00Z".parse().unwrap()
            }
        }

        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        instrukt_core::fsx::create_dir_all(home.root()).unwrap();
        let candidate = Admitted::load(&home).unwrap();
        let current = Current::new(candidate.generation);
        let company = ProjectSlug::parse("acme").unwrap();

        let now = Instant::now();
        let short_wait = wait_after(now, Duration::from_millis(30));
        let transient_wait = wait_after(now, Duration::from_millis(60));
        let checks = Arc::new(Mutex::new(VecDeque::from([
            Ok(PermissionCheck::Degraded {
                finding: "Slack bot token missing scopes: files:read".into(),
                wait: Some(short_wait),
            }),
            Err(ConnectorError::waiting("transient 503", transient_wait)),
            Ok(PermissionCheck::Ready),
        ])));

        let connection = Arc::new(Connection {
            home: home.clone(),
            current,
            connectors: Arc::new(ScriptedConnectors {
                checks: Arc::clone(&checks),
            }),
            ephemeral: Arc::new(EphemeralTracker::new()),
            publisher: Arc::new(NoopPublisher),
            env: Env::default(),
            company: company.clone(),
            key: "slack".into(),
            status_state: Default::default(),
        });

        let admitted = admit_connector(&connection).await;
        assert!(matches!(admitted, AdmittedPermission::Degraded(Some(_))));

        // Connecting / Connected transitions preserve the standing permission finding.
        connection.state(ConnectionState::Connecting, None);
        let read_failure = || -> Option<(String, Option<String>)> {
            instrukt_runner::state::RunnerState::new(&home)
                .read(|conn, path| {
                    conn.query_row(
                        "SELECT state, failure FROM connector_states WHERE company=?1 AND connector=?2",
                        instrukt_core::state_db::rusqlite::params!["acme", "slack"],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .map_err(instrukt_runner::state::sql(path))
                })
                .ok()
                .flatten()
        };
        assert_eq!(
            read_failure(),
            Some((
                "connecting".into(),
                Some("Slack bot token missing scopes: files:read".into())
            ))
        );

        let (stop_tx, stop_rx) = watch::channel(false);
        let mut supervise_task =
            tokio::spawn(supervise(Arc::clone(&connection), admitted, stop_rx));

        // Wait for `permission_recheck_worker` to survive the transient error
        // and then clear the finding on `PermissionCheck::Ready` while
        // `supervise` stays alive (`Connected`, `failure = None`).
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if read_failure() == Some(("connected".into(), None)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(read_failure(), Some(("connected".into(), None)));
        // `supervise` must still be running (parking after Ready did not exit JoinSet).
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!supervise_task.is_finished());

        stop_tx.send_replace(true);
        let res = (&mut supervise_task).await.unwrap();
        assert_eq!(res, Ok(()));
    }
}
