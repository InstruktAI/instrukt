//! Reads and commits one cold-source batch without retaining a source transaction.
use instrukt_core::{
    config::Env,
    home::Home,
    state_db::{
        StoreDb,
        rusqlite::{OptionalExtension, params},
    },
};

use super::{
    _capture::SelectionRevision, _db, _projection, _selection, Extraction, HistoryError, Sources,
};
use crate::runtime::cold_text::{ColdTextSource, SourcePosition, TextChanges};

/// Bounds work between atomic batches; individual existing schema/reclaim steps
/// retain their established transaction boundary.
pub(super) struct Budget {
    until: Option<std::time::Instant>,
    stopped: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}
impl Budget {
    pub fn new() -> Self {
        Self {
            until: Some(std::time::Instant::now() + std::time::Duration::from_secs(120)),
            stopped: None,
        }
    }
    pub fn unbounded() -> Self {
        Self {
            until: None,
            stopped: None,
        }
    }
    fn cancelled(&self) -> bool {
        self.stopped
            .as_ref()
            .is_some_and(|stopped| stopped.load(std::sync::atomic::Ordering::Acquire))
    }
    pub(super) fn with_stop(stopped: std::sync::Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            stopped: Some(stopped),
            ..Self::new()
        }
    }
    pub fn check(&self) -> Result<(), HistoryError> {
        if self
            .until
            .is_some_and(|until| std::time::Instant::now() >= until)
            || self.cancelled()
        {
            Err(HistoryError::Pending)
        } else {
            Ok(())
        }
    }
}

pub(super) const EXTRACTION: &str = "history-extraction";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maintenance {
    Settled,
    Pending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// An extraction pass executed and completed.
    Executed,
    /// `modules.history` is disabled; no extraction is demanded.
    Disabled,
    /// Skipped because `next_due` had not arrived.
    Skipped,
    /// Another maintainer holds the history writer lock.
    Contended,
    /// Budget expired or cancellation was requested before extraction finished.
    Pending,
}

impl Outcome {
    fn into_maintenance(self) -> Maintenance {
        match self {
            Self::Pending => Maintenance::Pending,
            Self::Executed | Self::Disabled | Self::Skipped | Self::Contended => {
                Maintenance::Settled
            }
        }
    }

    /// Whether this outcome may clear a recorded `history-extraction` worker failure.
    pub(super) fn clears_failure(self) -> bool {
        matches!(self, Self::Executed | Self::Disabled)
    }
}

/// Runs cold history extraction synchronously under `state/history.lock` with
/// no durable request queue or receipt protocol.
///
/// Before waiting on `state/history.lock`, `StoreDb::open` checks the stored
/// schema version so behind/newer/older/symlink stores fail immediately with
/// the `instrukt install` door. Lock contention (`error.contended()`) is
/// separated from real extraction failures so `worker_state` and `next_due`
/// stay untouched while another maintainer holds the lock.
pub fn extract(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
) -> Result<Extraction, HistoryError> {
    if !super::enabled(home)? {
        return Err(HistoryError::Disabled);
    }
    let mut db = match StoreDb::open(&_db::store(home)) {
        Ok(db) => db,
        Err(error) => return Err(finish_extract_error(home, error.into())),
    };
    if let Err(error) = _db::reclaim(&mut db) {
        return Err(finish_extract_error(home, error));
    }
    let source = match super::source(home, env, &sources.runtimes) {
        Ok(source) => source,
        Err(error) => return Err(finish_extract_error(home, error)),
    };
    let result = drain(
        home,
        env,
        sources,
        source.as_ref(),
        &mut db,
        &Budget::unbounded(),
    );
    let delay = match &result {
        Ok(_) => 600,
        Err(error) => {
            tracing::warn!(
                event = "history_extract_failed",
                source = source.identity(),
                %error
            );
            60
        }
    };
    if let Err(error) = db.write(|tx| -> Result<(), HistoryError> {
        tx.execute(
            "INSERT INTO history_maintenance VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET next_due=excluded.next_due",
            params![source.identity(), now.as_second() + delay],
        )?;
        Ok(())
    }) {
        return Err(finish_extract_error(home, error));
    }
    match result {
        Ok(report) => {
            crate::state::worker_state(home, EXTRACTION, None);
            Ok(report)
        }
        Err(error) => Err(finish_extract_error(home, error)),
    }
}

fn finish_extract_error(home: &Home, error: HistoryError) -> HistoryError {
    if error.contended() {
        tracing::debug!(event = "history_extract_contended", %error);
        return error;
    }
    crate::state::worker_state(home, EXTRACTION, Some(&error.to_string()));
    error
}

/// Sole periodic history writer entry, shared by periodic supervision and private workers.
pub fn maintain(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
) -> Result<Maintenance, HistoryError> {
    supervised(home, env, sources, now, Budget::new()).map(Outcome::into_maintenance)
}

pub(super) fn supervised(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
    budget: Budget,
) -> Result<Outcome, HistoryError> {
    let result = match super::enabled(home) {
        Ok(false) => Ok(Outcome::Disabled),
        Ok(true) => pass(home, env, sources, now, &budget),
        Err(error) => Err(error),
    };
    record_pass_outcome(home, result, budget.cancelled())
}

fn record_pass_outcome(
    home: &Home,
    result: Result<Outcome, HistoryError>,
    cancelled: bool,
) -> Result<Outcome, HistoryError> {
    let result = match result {
        Err(HistoryError::Pending) => Ok(Outcome::Pending),
        Err(error) if error.contended() => {
            tracing::debug!(event="history_maintenance_contended",%error);
            Ok(Outcome::Contended)
        }
        other => other,
    };
    if cancelled {
        return result;
    }
    match &result {
        Ok(outcome) if outcome.clears_failure() => {
            crate::state::worker_state(home, EXTRACTION, None);
        }
        Ok(_) => {}
        Err(error) => {
            crate::state::worker_state(home, EXTRACTION, Some(&error.to_string()));
        }
    }
    result
}

fn pass(
    home: &Home,
    env: &Env,
    sources: &Sources,
    now: jiff::Timestamp,
    budget: &Budget,
) -> Result<Outcome, HistoryError> {
    let mut db = match _db::open_with_budget(home, budget) {
        Ok(db) => db,
        Err(HistoryError::Pending) => return Ok(Outcome::Pending),
        Err(error) => return Err(error),
    };
    budget.check()?;
    if !super::enabled(home)? {
        return Ok(Outcome::Disabled);
    }
    let source = super::source(home, env, &sources.runtimes)?;
    let due: Option<i64> = db
        .conn()
        .query_row(
            "SELECT next_due FROM history_maintenance WHERE source=?1",
            [source.identity()],
            |r| r.get(0),
        )
        .optional()?;
    if due.is_some_and(|due| due > now.as_second()) {
        return Ok(Outcome::Skipped);
    }
    let result = drain(home, env, sources, source.as_ref(), &mut db, budget);
    let delay = match &result {
        Ok(_) => 600,
        Err(HistoryError::Pending) => 0,
        Err(error) => {
            tracing::warn!(event="history_maintenance_failed",source=source.identity(),%error);
            60
        }
    };
    db.write(|tx| -> Result<(), HistoryError> {
        tx.execute(
            "INSERT INTO history_maintenance VALUES(?1,?2) ON CONFLICT(source) DO UPDATE SET next_due=excluded.next_due",
            params![source.identity(), now.as_second() + delay],
        )?;
        Ok(())
    })?;
    match result {
        Err(HistoryError::Pending) => Ok(Outcome::Pending),
        other => other.map(|_| Outcome::Executed),
    }
}

fn drain(
    home: &Home,
    env: &Env,
    sources: &Sources,
    source: &dyn ColdTextSource,
    db: &mut StoreDb,
    budget: &Budget,
) -> Result<Extraction, HistoryError> {
    let membership = sources
        .company
        .cold_membership(home)
        .map_err(|error| HistoryError::Source(error.to_string()))?;
    if membership.home() != home.root() {
        return Err(HistoryError::Source(
            "company membership belongs to another home".into(),
        ));
    }
    _selection::migrate(
        &_selection::Context {
            home,
            env,
            runtimes: &sources.runtimes,
            membership: membership.as_ref(),
            budget,
        },
        db,
    )?;
    let mut position = _projection::position(
        db,
        source.identity(),
        &SelectionRevision::current(membership.revision()),
    )?;
    let mut report = Extraction::default();
    loop {
        budget.check()?;
        let batch = ingest(
            home,
            db,
            source,
            position.as_ref(),
            membership.as_ref(),
            budget,
        )?;
        report.loaded += batch.loaded;
        report.position = serde_json::to_value(&batch.position)?;
        position = Some(batch.position);
        if !batch.has_more {
            return Ok(report);
        }
    }
}

pub(super) struct Batch {
    pub loaded: usize,
    pub position: SourcePosition,
    pub has_more: bool,
}

pub(super) fn ingest(
    home: &Home,
    db: &mut StoreDb,
    source: &dyn ColdTextSource,
    position: Option<&SourcePosition>,
    membership: &dyn crate::interfaces::ColdMembership,
    budget: &Budget,
) -> Result<Batch, HistoryError> {
    let started = std::time::Instant::now();
    let TextChanges {
        conversations,
        position: next,
        has_more,
    } = source.text_since(position)?;
    budget.check()?;
    let changed = position != Some(&next);
    let loaded = _projection::apply(
        home,
        db,
        source.identity(),
        conversations,
        &next,
        membership,
    )?;
    if changed || loaded > 0 {
        tracing::debug!(event="history_extract_completed",source=source.identity(),loaded,position_reference=%next.reference(),duration_ms=started.elapsed().as_millis() as u64);
    }
    Ok(Batch {
        loaded,
        position: next,
        has_more,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::interfaces::{
        ColdMembership, CompanyError, CompanyPorts, CompanyRelayPass, CompanyStart,
        CompanySupervision, HistoryScope, Membership, MembershipRevision, ProposalStoreCondition,
        UnestablishedProposal,
    };
    use crate::runtime::{
        Capability, Conversation, DeliveryRealization, DispatchError, ExecutionRootMode,
        ExecutionRootStatus, ProviderSnapshot, RuntimeAdapter, RuntimeError, RuntimeFactory,
        RuntimeRegistry, RuntimeStart, SelectionOperation, SendEvidence, Thread,
        cold_text::SourceError,
    };
    use instrukt_core::{
        config::{AgentSelection, GLOBAL_SCHEMA_VERSION},
        fsx::FsError,
        ids::{CommitSha, InputId, RunId, SessionRef},
        interfaces::CallerIdentityLookup,
        state_db::StoreError,
    };
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    struct TestSource {
        fail: Arc<AtomicBool>,
    }

    impl ColdTextSource for TestSource {
        fn identity(&self) -> &str {
            "t3:test-source"
        }

        fn text_since(
            &self,
            _position: Option<&SourcePosition>,
        ) -> Result<TextChanges, SourceError> {
            if self.fail.load(Ordering::Acquire) {
                return Err(SourceError::Shape("missing cold text source"));
            }
            Ok(TextChanges {
                conversations: Vec::new(),
                position: SourcePosition::new(serde_json::json!({"seq": 1})),
                has_more: false,
            })
        }
    }

    struct TestAdapter {
        fail: Arc<AtomicBool>,
    }

    impl CallerIdentityLookup for TestAdapter {
        fn lookup_caller(&self, _env: &Env) -> Option<instrukt_core::interfaces::CallerIdentity> {
            None
        }

        fn caller_variables(&self) -> &'static [&'static str] {
            &[]
        }
    }

    impl RuntimeAdapter for TestAdapter {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }

        fn cold_text_source(
            &self,
            _home: &Home,
            _env: &Env,
        ) -> Result<Box<dyn ColdTextSource>, RuntimeError> {
            Ok(Box::new(TestSource {
                fail: Arc::clone(&self.fail),
            }))
        }

        fn provider_snapshot(&self, _home: &Home) -> Result<ProviderSnapshot, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }

        fn selection_realization(&self, _operation: SelectionOperation) -> String {
            String::new()
        }

        fn native_selection(&self, selection: &AgentSelection) -> AgentSelection {
            selection.clone()
        }

        fn launch_scope(&self, _home: &Home) -> String {
            String::new()
        }

        fn resolve_launch(
            &self,
            request: &RuntimeStart,
            _existing: Option<&SessionRef>,
        ) -> Result<RuntimeStart, RuntimeError> {
            Ok(request.clone())
        }

        fn accepted_start(&self, _request: &RuntimeStart) -> Result<bool, RuntimeError> {
            Ok(false)
        }

        fn create_thread(&self, _request: &RuntimeStart) -> Result<SessionRef, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }

        fn verify_start(
            &self,
            _request: &RuntimeStart,
            _thread: &Thread,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn verify_placement(
            &self,
            _request: &RuntimeStart,
            _thread: &Thread,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn verify_thread_project(
            &self,
            _checkout: &Path,
            _thread: &Thread,
            _key: Option<&str>,
        ) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn execution_root(
            &self,
            _root: &Path,
            _mode: ExecutionRootMode,
        ) -> Result<ExecutionRootStatus, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }

        fn delivery_realization(&self) -> DeliveryRealization {
            DeliveryRealization::Queued
        }

        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::ColdTextSource
        }

        fn observe_send(
            &self,
            _session: &SessionRef,
            _text: &str,
            _command_id: Option<&str>,
        ) -> Result<SendEvidence, RuntimeError> {
            Ok(SendEvidence::Unresolved)
        }

        fn list(&self, _checkout: &Path) -> Result<Vec<Thread>, RuntimeError> {
            Ok(Vec::new())
        }

        fn dispatch_send(
            &self,
            _session: &SessionRef,
            _command_id: &str,
            _text: &str,
            _before_write: &mut (dyn FnMut() -> Result<(), RuntimeError> + Send),
        ) -> Result<(), DispatchError> {
            Ok(())
        }

        fn send(&self, _session: &SessionRef, _text: &str) -> Result<(), RuntimeError> {
            Ok(())
        }

        fn read_state(&self, _session: &SessionRef) -> Result<Thread, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }

        fn read_conversation(&self, _session: &SessionRef) -> Result<Conversation, RuntimeError> {
            Err(RuntimeError::Refused("unused".into()))
        }
    }

    struct TestFactory {
        fail: Arc<AtomicBool>,
    }

    impl RuntimeFactory for TestFactory {
        fn runtime_name(&self) -> &'static str {
            "t3"
        }

        fn create(&self, _env: &Env) -> Arc<dyn RuntimeAdapter> {
            Arc::new(TestAdapter {
                fail: Arc::clone(&self.fail),
            })
        }
    }

    struct TestMembership {
        home: PathBuf,
        scope: HistoryScope,
        revision: MembershipRevision,
    }

    impl ColdMembership for TestMembership {
        fn home(&self) -> &Path {
            &self.home
        }

        fn scope(&self) -> &HistoryScope {
            &self.scope
        }

        fn revision(&self) -> &MembershipRevision {
            &self.revision
        }

        fn session(&self, _session: &SessionRef) -> Membership {
            Membership::NotMember
        }

        fn input(
            &self,
            _session: &SessionRef,
            _input: Option<&InputId>,
            _run: Option<&RunId>,
        ) -> Membership {
            Membership::NotMember
        }

        fn input_text<'a>(
            &self,
            _session: &SessionRef,
            _input: Option<&InputId>,
            _run: Option<&RunId>,
            _source_text: &'a str,
        ) -> Option<&'a str> {
            None
        }
    }

    struct TestCompany;

    impl CompanyPorts for TestCompany {
        fn history_scope(&self, _home: &Home) -> Result<HistoryScope, CompanyError> {
            Ok(HistoryScope::Operator)
        }

        fn cold_membership(&self, home: &Home) -> Result<Arc<dyn ColdMembership>, CompanyError> {
            Ok(Arc::new(TestMembership {
                home: home.root().to_path_buf(),
                scope: HistoryScope::Operator,
                revision: MembershipRevision::new("operator".into()),
            }))
        }

        fn demand(&self, _admitted: &instrukt_core::config::Admitted) -> bool {
            false
        }

        fn start(
            &self,
            _start: CompanyStart<'_>,
        ) -> Result<Box<dyn CompanySupervision>, CompanyError> {
            Err(CompanyError("unused".into()))
        }

        fn relay(
            &self,
            _home: &Home,
            _admitted: &instrukt_core::config::Admitted,
            _adapter: Arc<dyn RuntimeAdapter>,
            _pass: CompanyRelayPass,
        ) -> Result<(), CompanyError> {
            Ok(())
        }

        fn outstanding(&self, _home: &Home) -> Result<bool, CompanyError> {
            Ok(false)
        }

        fn relay_state(&self, _home: &Home, _failure: Option<&str>) {}

        fn status(
            &self,
            _home: &Home,
            _now: jiff::Timestamp,
        ) -> Result<serde_json::Value, CompanyError> {
            Ok(serde_json::Value::Null)
        }

        fn admitted_proposal(
            &self,
            _home: &Home,
            _root: &Path,
            _head: &CommitSha,
        ) -> Result<bool, CompanyError> {
            Ok(false)
        }

        fn unestablished_proposals(
            &self,
            _home: &Home,
            _root: &Path,
        ) -> Result<Vec<UnestablishedProposal>, CompanyError> {
            Ok(Vec::new())
        }

        fn proposal_store(
            &self,
            _home: &Home,
            _root: &Path,
        ) -> Result<ProposalStoreCondition, CompanyError> {
            Ok(ProposalStoreCondition::Usable)
        }
    }

    pub(in crate::history) struct Fixture {
        _dir: tempfile::TempDir,
        pub home: Home,
        pub env: Env,
        pub sources: Sources,
        pub fail: Arc<AtomicBool>,
    }

    impl Fixture {
        pub fn new() -> Self {
            _db::tests::install_test_runtime();
            let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
            let home = Home::at_user_home(dir.path().to_path_buf());
            std::fs::create_dir_all(home.state_dir()).unwrap();
            let fail = Arc::new(AtomicBool::new(true));
            let fixture = Self {
                _dir: dir,
                home,
                env: Env::default(),
                sources: Sources {
                    runtimes: RuntimeRegistry::new().with(Arc::new(TestFactory {
                        fail: Arc::clone(&fail),
                    })),
                    company: Arc::new(TestCompany),
                },
                fail,
            };
            fixture.set_history_enabled(true);
            fixture
        }

        pub fn set_history_enabled(&self, enabled: bool) {
            std::fs::write(
                self.home.global_config(),
                format!(
                    "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nmodules: {{history: {enabled}}}\n"
                ),
            )
            .unwrap();
        }

        pub fn extraction_failed(&self) -> bool {
            crate::state::read_worker_failures(&self.home)
                .unwrap()
                .iter()
                .any(|entry| entry.worker == EXTRACTION && !entry.failure.is_empty())
        }
    }

    #[test]
    fn failure_persists_across_skipped_pending_and_contended_passes_and_clears_on_execution_or_disable()
     {
        let fixture = Fixture::new();
        let t0: jiff::Timestamp = "2026-12-01T13:00:00Z".parse().unwrap();

        assert!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t0,
                Budget::new()
            )
            .is_err()
        );
        assert!(fixture.extraction_failed());

        // Inside the 60s failure backoff window, maintenance skips without clearing failure.
        let t_backoff: jiff::Timestamp = "2026-12-01T13:00:05Z".parse().unwrap();
        assert_eq!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t_backoff,
                Budget::new()
            )
            .unwrap(),
            Outcome::Skipped
        );
        assert!(fixture.extraction_failed());

        // A budget-exhausted partial pass (not cancelled) yields Pending without clearing failure.
        let t_due: jiff::Timestamp = "2026-12-01T13:01:05Z".parse().unwrap();
        let expired = Budget {
            until: Some(Instant::now() - Duration::from_secs(1)),
            stopped: None,
        };
        assert_eq!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t_due,
                expired
            )
            .unwrap(),
            Outcome::Pending
        );
        assert!(fixture.extraction_failed());
        assert_eq!(
            record_pass_outcome(&fixture.home, Err(HistoryError::Pending), false).unwrap(),
            Outcome::Pending
        );
        assert!(fixture.extraction_failed());

        // Lock contention yields Contended without clearing failure.
        let contended = HistoryError::Store(StoreError::Lock(FsError::LockTimeout {
            path: fixture.home.history_lock_file(),
            waited: Duration::from_secs(30),
        }));
        assert_eq!(
            record_pass_outcome(&fixture.home, Err(contended), false).unwrap(),
            Outcome::Contended
        );
        assert!(fixture.extraction_failed());

        // A cancelled pass never alters recorded worker state.
        assert_eq!(
            record_pass_outcome(&fixture.home, Ok(Outcome::Executed), true).unwrap(),
            Outcome::Executed
        );
        assert!(fixture.extraction_failed());

        // Only a genuinely executed successful pass clears the recorded failure.
        fixture.fail.store(false, Ordering::Release);
        assert_eq!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t_due,
                Budget::new()
            )
            .unwrap(),
            Outcome::Executed
        );
        assert!(!fixture.extraction_failed());

        // Turning modules.history off also clears a recorded failure.
        fixture.fail.store(true, Ordering::Release);
        let t_later: jiff::Timestamp = "2026-12-01T13:15:00Z".parse().unwrap();
        assert!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t_later,
                Budget::new()
            )
            .is_err()
        );
        assert!(fixture.extraction_failed());

        fixture.set_history_enabled(false);
        assert_eq!(
            supervised(
                &fixture.home,
                &fixture.env,
                &fixture.sources,
                t_later,
                Budget::new()
            )
            .unwrap(),
            Outcome::Disabled
        );
        assert!(!fixture.extraction_failed());
    }

    #[test]
    fn synchronous_extract_isolates_contention_from_worker_failure_and_completes_cleanly() {
        let fixture = Fixture::new();
        let t0: jiff::Timestamp = "2026-12-01T14:00:00Z".parse().unwrap();

        // Contended open returns the sanitized retry message without poisoning worker_state.
        let contended = finish_extract_error(
            &fixture.home,
            HistoryError::Store(StoreError::Lock(FsError::LockTimeout {
                path: fixture.home.history_lock_file(),
                waited: Duration::from_secs(30),
            })),
        );
        assert!(contended.contended());
        assert_eq!(
            contended.public_message(),
            "history extraction is already running in another process; retry shortly"
        );
        assert!(!fixture.extraction_failed());

        // Real source failure records worker_state and returns an error.
        assert!(extract(&fixture.home, &fixture.env, &fixture.sources, t0).is_err());
        assert!(fixture.extraction_failed());

        // Successful synchronous extract clears worker_state and returns Extraction.
        fixture.fail.store(false, Ordering::Release);
        let report = extract(&fixture.home, &fixture.env, &fixture.sources, t0).unwrap();
        assert_eq!(report.loaded, 0);
        assert_eq!(report.position, serde_json::json!({"seq": 1}));
        assert!(!fixture.extraction_failed());
    }
}
