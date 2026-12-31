//! Runner-owned start boundary for nightly product feedback curation.
//!
//! Feedback curator starts live under the home's platform root with keys
//! prefixed by [`FEEDBACK_KEY_PREFIX`] and no project or worktree scope.
//! Generic keyed-start and manual-remember paths refuse [`FEEDBACK_KIND`] so
//! caller-controlled keys can neither mint nor replace a curator binding.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use instrukt_core::config::Env;
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_core::state_db::rusqlite::{OptionalExtension, params};
use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

use super::{KeyGuard, Launch, native_identity, note, start_with_work, try_acquire_key_os_lock};
use crate::runtime::{Presence, RuntimeAdapter, RuntimeAssignment, RuntimeRegistry, RuntimeStart};
use crate::sessions::SessionsError;
use crate::state::{self, RunnerState, StateError};

/// Semantic key prefix for runner-owned feedback curation starts.
pub use instrukt_core::capabilities::{FEEDBACK_KEY_PREFIX, is_valid_feedback_key};

/// Binding kind reserved for runner-owned feedback curation starts.
pub(crate) const FEEDBACK_KIND: &str = "feedback";

/// Delivered procedure executed by the feedback curator thread.
pub const FEEDBACK_CURATION_PROCEDURE: &str = "general/procedure/feedback-curation";

/// Construct a validated `instrukt:feedback:<digest>` semantic key.
pub fn feedback_key(digest_hex: &str) -> Result<String, SessionsError> {
    let key = format!("{FEEDBACK_KEY_PREFIX}{digest_hex}");
    if !is_valid_feedback_key(&key) {
        return Err(SessionsError::Refused(
            "feedback start key requires a 64-character lowercase SHA-256 hex digest".into(),
        ));
    }
    Ok(key)
}

/// Private proof that a `kind = 'feedback'` binding was admitted through
/// [`start_feedback`] under the registered platform root.
pub(crate) struct FeedbackStartOwner {
    key: String,
    platform_root: PathBuf,
    attempt_at: Timestamp,
}

impl FeedbackStartOwner {
    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn attempt_at(&self) -> Timestamp {
        self.attempt_at
    }

    pub(super) fn verify(
        home: &Home,
        request: &RuntimeStart,
        project: Option<&str>,
        attempt_at: Timestamp,
    ) -> Result<Self, SessionsError> {
        if !is_valid_feedback_key(&request.key) {
            return Err(SessionsError::Refused(format!(
                "invalid feedback start key `{}`",
                request.key
            )));
        }
        if project.is_some() {
            return Err(SessionsError::Refused(
                "feedback curation starts cannot carry project scope".into(),
            ));
        }
        if request.worktree.is_some() {
            return Err(SessionsError::Refused(
                "feedback curation starts cannot request a git worktree".into(),
            ));
        }
        let platform_root = home.platform_dir();
        if request.checkout != platform_root {
            return Err(SessionsError::Refused(format!(
                "feedback curation starts must run under the platform home `{}`",
                platform_root.display()
            )));
        }
        Ok(Self {
            key: request.key.clone(),
            platform_root,
            attempt_at,
        })
    }

    pub(super) fn verify_binding(
        &self,
        input: &RuntimeStart,
        project: Option<&str>,
    ) -> Result<(), SessionsError> {
        if input.key != self.key
            || project.is_some()
            || input.worktree.is_some()
            || input.checkout != self.platform_root
        {
            return Err(SessionsError::Refused(format!(
                "feedback start `{}` contradicts its platform owner boundary",
                input.key
            )));
        }
        Ok(())
    }

    pub(super) fn verify_state_binding(
        &self,
        path: &Path,
        input: &RuntimeStart,
        project: Option<&str>,
    ) -> Result<(), StateError> {
        if input.key != self.key
            || project.is_some()
            || input.worktree.is_some()
            || input.checkout != self.platform_root
        {
            return Err(state::invalid(
                path,
                format!(
                    "feedback start `{}` contradicts its platform owner boundary",
                    input.key
                ),
            ));
        }
        Ok(())
    }
}

/// Refuse any `kind = 'feedback'` key on generic start, recovery or succession
/// paths so only [`start_feedback`] can mint or update a curator binding.
pub(super) fn reject_feedback_key(key: &str) -> Result<(), SessionsError> {
    if super::kind(key) == FEEDBACK_KIND {
        return Err(SessionsError::Refused(format!(
            "`{key}` is reserved for runner-owned feedback curation starts"
        )));
    }
    Ok(())
}

/// Start or reuse a verified runner-owned feedback curation thread under the
/// machine's registered platform checkout.
pub fn start_feedback(
    adapter: &dyn RuntimeAdapter,
    assignment: &RuntimeAssignment<'_>,
) -> Result<Launch, SessionsError> {
    let owner = FeedbackStartOwner::verify(
        assignment.invocation.home(),
        assignment.request,
        assignment.project,
        assignment.now,
    )?;
    let guard = KeyGuard::claim_feedback(assignment.invocation, adapter, owner)?;
    // Refresh `last_start_attempt_at` on any already-recorded feedback binding
    // under the exact key OS lock so genuine start retries (including re-entering
    // an accepted binding before `persist_in`) preserve accurate retirement age,
    // while maintenance sweeps never touch it.
    guard.state.write::<_, StateError>(|tx| {
        tx.execute(
            "UPDATE runtime_bindings
             SET last_start_attempt_at = ?3
             WHERE runtime = ?1 AND semantic_key = ?2 AND kind = ?4",
            params![
                adapter.runtime_name(),
                assignment.request.key,
                assignment.now.to_string(),
                FEEDBACK_KIND,
            ],
        )
        .map_err(state::sql(&state::db_path(tx)))?;
        Ok(())
    })?;
    let result = start_with_work(adapter, assignment, &guard, None);
    note(
        &guard.state,
        adapter.runtime_name(),
        &assignment.request.key,
        assignment.now,
        result.as_ref().map(|_| ()),
    );
    result
}

const RETIREMENT_PAGE_LIMIT: usize = 8;
const RETIREMENT_PASS_BUDGET: Duration = Duration::from_secs(10);
const RETIREMENT_NATIVE_WAIT: Duration = Duration::from_secs(3);

struct FeedbackBindingCandidate {
    runtime: String,
    semantic_key: String,
    session_raw: String,
    accepted: bool,
    generation: u64,
    request_raw: Option<String>,
    checkout: String,
}

/// How one obsolete-feedback-start sweep chooses its starting key in the digest
/// space without persisting any durable cursor.
pub(crate) enum FeedbackRetirementSeek<'a> {
    /// Long-lived `run` mode rotates an in-memory `(semantic_key, runtime)` cursor.
    Cursor(&'a mut Option<(String, String)>),
    /// One-shot `tick` mode derives a uniform digest-space seek key from `now`
    /// so leading preserved bindings cannot starve later eligible keys.
    TimeHashed(Timestamp),
}

fn time_hashed_seek_key(now: Timestamp) -> String {
    let digest = hex::encode(Sha256::digest(now.as_second().to_be_bytes()));
    format!("{FEEDBACK_KEY_PREFIX}{digest}")
}

fn load_retirement_page(
    state: &RunnerState,
    after: Option<(&str, &str)>,
    limit: usize,
) -> Result<Vec<FeedbackBindingCandidate>, StateError> {
    let limit_i64 = i64::try_from(limit).unwrap_or(8);
    let map_row = |r: &instrukt_core::state_db::rusqlite::Row<'_>| {
        Ok(FeedbackBindingCandidate {
            runtime: r.get(0)?,
            semantic_key: r.get(1)?,
            session_raw: r.get(2)?,
            accepted: r.get(3)?,
            generation: r.get(4)?,
            request_raw: r.get(5)?,
            checkout: r.get(6)?,
        })
    };
    state
        .read(|conn, path| {
            let mut rows = Vec::new();
            if let Some((last_key, last_rt)) = after {
                let mut after_stmt = conn
                    .prepare(
                        "SELECT runtime, semantic_key, session, accepted, generation, request, checkout
                         FROM runtime_bindings
                         WHERE kind=?1
                           AND (semantic_key > ?2 OR (semantic_key = ?2 AND runtime > ?3))
                         ORDER BY semantic_key, runtime
                         LIMIT ?4",
                    )
                    .map_err(state::sql(path))?;
                for row in after_stmt
                    .query_map(params![FEEDBACK_KIND, last_key, last_rt, limit_i64], map_row)
                    .map_err(state::sql(path))?
                {
                    rows.push(row.map_err(state::sql(path))?);
                }
                if rows.len() < limit {
                    let rem = i64::try_from(limit - rows.len()).unwrap_or(0);
                    let mut wrap = conn
                        .prepare(
                            "SELECT runtime, semantic_key, session, accepted, generation, request, checkout
                             FROM runtime_bindings
                             WHERE kind=?1
                               AND (semantic_key < ?2 OR (semantic_key = ?2 AND runtime <= ?3))
                             ORDER BY semantic_key, runtime
                             LIMIT ?4",
                        )
                        .map_err(state::sql(path))?;
                    for row in wrap
                        .query_map(params![FEEDBACK_KIND, last_key, last_rt, rem], map_row)
                        .map_err(state::sql(path))?
                    {
                        rows.push(row.map_err(state::sql(path))?);
                    }
                }
            } else {
                let mut stmt = conn
                    .prepare(
                        "SELECT runtime, semantic_key, session, accepted, generation, request, checkout
                         FROM runtime_bindings
                         WHERE kind=?1
                         ORDER BY semantic_key, runtime
                         LIMIT ?2",
                    )
                    .map_err(state::sql(path))?;
                for row in stmt
                    .query_map(params![FEEDBACK_KIND, limit_i64], map_row)
                    .map_err(state::sql(path))?
                {
                    rows.push(row.map_err(state::sql(path))?);
                }
            }
            Ok(rows)
        })
        .map(Option::unwrap_or_default)
}

fn check_age_on(
    conn: &instrukt_core::state_db::rusqlite::Connection,
    path: &Path,
    runtime: &str,
    semantic_key: &str,
    session: &SessionRef,
    now: Timestamp,
    min_age: SignedDuration,
) -> Result<bool, StateError> {
    let attempted_raw: Option<String> = conn
        .query_row(
            "SELECT last_start_attempt_at FROM runtime_bindings
             WHERE runtime=?1 AND semantic_key=?2 AND kind=?3",
            params![runtime, semantic_key, FEEDBACK_KIND],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(state::sql(path))?
        .flatten();
    let Some(attempted_raw) = attempted_raw else {
        return Ok(false);
    };
    let attempted = match attempted_raw.parse::<Timestamp>() {
        Ok(attempted) => attempted,
        Err(error) => {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime,
                key = semantic_key,
                reason = "corrupt_last_start_attempt_at",
                %error,
            );
            return Ok(false);
        }
    };
    if now.duration_since(attempted) < min_age {
        return Ok(false);
    }
    if let Some(arrived) = crate::inputs::latest_arrived_at_on(conn, path, session)?
        && now.duration_since(arrived) < min_age
    {
        return Ok(false);
    }
    Ok(true)
}

fn is_old_enough(
    state: &RunnerState,
    runtime: &str,
    semantic_key: &str,
    session: &SessionRef,
    now: Timestamp,
    min_age: SignedDuration,
) -> Result<bool, StateError> {
    Ok(state
        .read(|conn, path| check_age_on(conn, path, runtime, semantic_key, session, now, min_age))?
        .unwrap_or(false))
}

/// Retire only provably obsolete local feedback curator starts whose native
/// thread is conclusively absent, whose attempt and receipt are at least stream
/// `MaxAge` old, and whose input receipts are completely settled.
///
/// Runs on the existing sweep cadence even after `feedback.curation.enabled: false`
/// while the original runtime adapter is available. Never copies retired rows to
/// `runtime_generations`, never deletes native threads, and never refreshes
/// `runtime_bindings.last_start_attempt_at`.
pub(crate) fn maintain_obsolete_feedback_starts(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    now: Timestamp,
    seek: FeedbackRetirementSeek<'_>,
) -> usize {
    maintain_obsolete_feedback_starts_with_limit(
        home,
        env,
        runtimes,
        now,
        seek,
        RETIREMENT_PAGE_LIMIT,
    )
}

fn maintain_obsolete_feedback_starts_with_limit(
    home: &Home,
    env: &Env,
    runtimes: &RuntimeRegistry,
    now: Timestamp,
    mut seek: FeedbackRetirementSeek<'_>,
    page_limit: usize,
) -> usize {
    let state = RunnerState::new(home);
    let owned_seek = match &seek {
        FeedbackRetirementSeek::Cursor(cursor) => cursor.as_ref().cloned(),
        FeedbackRetirementSeek::TimeHashed(ts) => Some((time_hashed_seek_key(*ts), String::new())),
    };
    let page = match load_retirement_page(
        &state,
        owned_seek.as_ref().map(|(k, rt)| (k.as_str(), rt.as_str())),
        page_limit,
    ) {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(event = "feedback_retirement_page_failed", %error);
            return 0;
        }
    };
    if page.is_empty() {
        if let FeedbackRetirementSeek::Cursor(cursor) = &mut seek {
            **cursor = None;
        }
        return 0;
    }
    let min_age = SignedDuration::try_from(crate::feedback::FEEDBACK_MAX_AGE)
        .unwrap_or(SignedDuration::from_hours(7 * 24));
    let platform_dir = home.platform_dir();
    let deadline = Instant::now() + RETIREMENT_PASS_BUDGET;
    let mut retired = 0usize;

    for row in page {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if let FeedbackRetirementSeek::Cursor(cursor) = &mut seek {
            **cursor = Some((row.semantic_key.clone(), row.runtime.clone()));
        }

        if !is_valid_feedback_key(&row.semantic_key) || Path::new(&row.checkout) != platform_dir {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "invalid_key_or_checkout",
            );
            continue;
        }
        let session = match SessionRef::parse(&row.session_raw) {
            Ok(session) => session,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "invalid_session_ref",
                    %error,
                );
                continue;
            }
        };
        if session.runtime.as_str() != row.runtime {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "session_runtime_mismatch",
            );
            continue;
        }
        let Some(request_raw) = row.request_raw.as_deref() else {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "missing_request_record",
            );
            continue;
        };
        let request = match serde_json::from_str::<RuntimeStart>(request_raw) {
            Ok(request) => request,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "invalid_request_json",
                    %error,
                );
                continue;
            }
        };
        let Some(native) = request.native_launch.as_ref() else {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "missing_native_launch",
            );
            continue;
        };
        if request.key != row.semantic_key
            || request.checkout != platform_dir
            || request.worktree.is_some()
            || native.thread_id != session.id.as_str()
        {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "contradictory_binding_record",
            );
            continue;
        }

        // Pre-claim age check before acquiring any OS lock.
        match is_old_enough(
            &state,
            &row.runtime,
            &row.semantic_key,
            &session,
            now,
            min_age,
        ) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "age_check_failed",
                    %error,
                );
                continue;
            }
        }

        // Acquire the exact start OS lock directly without mutating acquired_at.
        let _start_lock = match try_acquire_key_os_lock(home, &row.runtime, &row.semantic_key) {
            Ok(Some(lock)) => lock,
            Ok(None) => {
                tracing::debug!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "start_lock_busy",
                );
                continue;
            }
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "start_lock_failed",
                    %error,
                );
                continue;
            }
        };

        // Recheck age under the exact start OS lock.
        match is_old_enough(
            &state,
            &row.runtime,
            &row.semantic_key,
            &session,
            now,
            min_age,
        ) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "locked_age_check_failed",
                    %error,
                );
                continue;
            }
        }

        // Verify original runtime adapter and native_identity scope.
        let adapter = match runtimes.adapter(&row.runtime, env) {
            Ok(adapter) => adapter,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "adapter_unavailable",
                    %error,
                );
                continue;
            }
        };
        let expected_native =
            match native_identity(home, adapter.as_ref(), &request, row.generation, None) {
                Ok(expected) => expected,
                Err(error) => {
                    tracing::warn!(
                        event = "feedback_retirement_deferred",
                        runtime = %row.runtime,
                        key = %row.semantic_key,
                        reason = "native_identity_failed",
                        %error,
                    );
                    continue;
                }
            };
        if expected_native.thread_id != native.thread_id
            || expected_native.command_id != native.command_id
        {
            tracing::warn!(
                event = "feedback_retirement_deferred",
                runtime = %row.runtime,
                key = %row.semantic_key,
                reason = "native_identity_mismatch",
            );
            continue;
        }

        // Observe native state outside any SQLite writer lock.
        let wait = rem.min(RETIREMENT_NATIVE_WAIT);
        let thread = match adapter.read_state_within(&session, wait) {
            Ok(thread) => thread,
            Err(error) => {
                tracing::warn!(
                    event = "feedback_retirement_deferred",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    reason = "runtime_read_failed",
                    %error,
                );
                continue;
            }
        };
        if thread.presence() != Presence::Absent {
            continue;
        }
        if !row.accepted {
            match adapter.accepted_start(&request) {
                Ok(false) => {}
                Ok(true) => continue,
                Err(error) => {
                    tracing::warn!(
                        event = "feedback_retirement_deferred",
                        runtime = %row.runtime,
                        key = %row.semantic_key,
                        reason = "accepted_start_check_failed",
                        %error,
                    );
                    continue;
                }
            }
        }

        // Acquire input OS lock AFTER start OS lock, matching runtime lock order.
        let _input_lock =
            match try_acquire_key_os_lock(home, &row.runtime, &format!("input:{session}")) {
                Ok(Some(lock)) => lock,
                Ok(None) => {
                    tracing::debug!(
                        event = "feedback_retirement_deferred",
                        runtime = %row.runtime,
                        key = %row.semantic_key,
                        reason = "input_lock_busy",
                    );
                    continue;
                }
                Err(error) => {
                    tracing::warn!(
                        event = "feedback_retirement_deferred",
                        runtime = %row.runtime,
                        key = %row.semantic_key,
                        reason = "input_lock_failed",
                        %error,
                    );
                    continue;
                }
            };

        // Short writer transaction: recheck binding, age, and all inputs before deleting.
        let outcome = state.write::<bool, StateError>(|tx| {
            let path = state::db_path(tx);
            let current = tx
                .query_row(
                    "SELECT session, accepted, generation, checkout
                     FROM runtime_bindings
                     WHERE runtime=?1 AND semantic_key=?2 AND kind=?3",
                    params![row.runtime, row.semantic_key, FEEDBACK_KIND],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, bool>(1)?,
                            r.get::<_, u64>(2)?,
                            r.get::<_, String>(3)?,
                        ))
                    },
                )
                .optional()
                .map_err(state::sql(&path))?;
            let Some((cur_session, cur_accepted, cur_gen, cur_checkout)) = current else {
                return Ok(false);
            };
            if cur_session != row.session_raw
                || cur_accepted != row.accepted
                || cur_gen != row.generation
                || cur_checkout != row.checkout
            {
                return Ok(false);
            }
            if !check_age_on(
                tx,
                &path,
                &row.runtime,
                &row.semantic_key,
                &session,
                now,
                min_age,
            )? {
                return Ok(false);
            }
            if !crate::inputs::retire_feedback_receipt_in(
                tx,
                &session,
                &row.semantic_key,
                cur_accepted,
            )? {
                return Ok(false);
            }
            tx.execute(
                "DELETE FROM runtime_bindings
                 WHERE runtime=?1 AND semantic_key=?2 AND kind=?3 AND generation=?4",
                params![row.runtime, row.semantic_key, FEEDBACK_KIND, cur_gen],
            )
            .map_err(state::sql(&path))?;
            Ok(true)
        });
        match outcome {
            Ok(true) => {
                retired += 1;
                tracing::info!(
                    event = "feedback_start_retired",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                );
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(
                    event = "feedback_start_retirement_failed",
                    runtime = %row.runtime,
                    key = %row.semantic_key,
                    %error,
                );
            }
        }
    }
    retired
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;

    use super::{feedback_key, is_valid_feedback_key, time_hashed_seek_key};

    #[test]
    fn feedback_key_requires_exact_64_lowercase_hex() {
        let valid = "a".repeat(64);
        assert!(feedback_key(&valid).is_ok());
        assert!(is_valid_feedback_key(&format!("instrukt:feedback:{valid}")));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}",
            "A".repeat(64)
        )));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}",
            "a".repeat(63)
        )));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}:extra",
            "a".repeat(64)
        )));
        assert!(feedback_key("not-hex").is_err());
    }

    #[test]
    fn time_hashed_seek_key_is_valid_and_varies_with_timestamp() {
        let first: Timestamp = "2026-04-20T02:00:00Z".parse().expect("ts");
        let second: Timestamp = "2026-04-20T02:00:01Z".parse().expect("ts");
        let k1 = time_hashed_seek_key(first);
        let k2 = time_hashed_seek_key(second);
        assert!(is_valid_feedback_key(&k1));
        assert!(is_valid_feedback_key(&k2));
        assert_eq!(k1, time_hashed_seek_key(first));
        assert_ne!(k1, k2);
    }
}
