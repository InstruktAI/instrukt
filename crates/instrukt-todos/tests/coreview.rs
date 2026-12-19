//! Focused integration tests for pull-request co-review store, Git ancestry
//! gate-holds, pre-merge verdict revision, export/import provenance (F-2),
//! session protection, and durable co-review retirement/pruning (F-7).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use instrukt_core::config::{CONFIG_FILE_NAME, Env, GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef, TodoSlug};
use instrukt_core::state_db::rusqlite::params;
use instrukt_core::state_db::{StateDb, StateDbError, StateRead};
use instrukt_runner::events::{CoreviewSurface, GateHoldCause, HeldGateFact};
use instrukt_runner::interfaces::{
    AutomaticReview, OpenWorkSessions, ProjectRef, Reflection, TodoKind,
};
use instrukt_runner::review::{PresenceAnswer, SessionPresence};
use instrukt_runner::validators::{RequestValidators, SURFACE_REVIEW_PREFIX, surface_review_key};
use instrukt_runtime::RuntimeRegistry;
use instrukt_todos::work::review::{
    self, ExemptRequest, RecordRequest, ReviewError, ReviewWork, Verdict,
};
use instrukt_todos::work::{CreateRequest, GitHubAccess, Work};
use instrukt_todos::workflow::{GateHoldEvidence, OwnerGatedPull, gate_holds};
use jiff::Timestamp;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

#[derive(Debug, thiserror::Error)]
enum SeedError {
    #[error(transparent)]
    Db(#[from] StateDbError),
    #[error(transparent)]
    Sql(#[from] instrukt_core::state_db::rusqlite::Error),
}

struct FixedPresence(PresenceAnswer);

impl SessionPresence for FixedPresence {
    fn presence(&self, _: &str) -> PresenceAnswer {
        self.0
    }
}

struct RepoFixture {
    _dir: tempfile::TempDir,
    home: Home,
    root: PathBuf,
    slug: ProjectSlug,
    base: CommitSha,
    side: CommitSha,
}

fn new_tempdir() -> TestResult<tempfile::TempDir> {
    let builder = tempfile::Builder::new();
    Ok(fsx::temp_dir(&builder)?)
}

fn make_commit(root: &Path, file: &str, msg: &str) -> TestResult<CommitSha> {
    fsx::write(root.join(file), msg)?;
    git::run(root, ["add", "-A"])?;
    git::run(root, ["commit", "-qm", msg])?;
    Ok(CommitSha::parse(&git::run(root, ["rev-parse", "HEAD"])?)?)
}

fn merge_to_canonical(root: &Path, commit: &CommitSha) -> TestResult {
    git::run(root, ["merge", "--ff-only", commit.as_str()])?;
    git::run(root, ["update-ref", "refs/remotes/origin/main", "main"])?;
    Ok(())
}

fn setup_repo() -> TestResult<RepoFixture> {
    let dir = new_tempdir()?;
    let root = dir.path().join("repo");
    fsx::create_dir_all(&root)?;
    for args in [
        vec!["init", "-q", "-b", "main"],
        vec!["config", "user.name", "Test"],
        vec!["config", "user.email", "test@example.com"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["config", "init.defaultBranch", "main"],
    ] {
        git::run(&root, args)?;
    }
    let base = make_commit(&root, "base.txt", "base")?;
    git::run(&root, ["update-ref", "refs/remotes/origin/main", "main"])?;
    git::run(&root, ["checkout", "-qb", "side"])?;
    let side = make_commit(&root, "side.txt", "side")?;
    git::run(&root, ["checkout", "-q", "main"])?;

    let home = Home::at_user_home(dir.path().join("home"));
    fsx::create_dir_all(home.root())?;
    Ok(RepoFixture {
        _dir: dir,
        home,
        root,
        slug: ProjectSlug::parse("demo")?,
        base,
        side,
    })
}

fn at(text: &str) -> TestResult<Timestamp> {
    Ok(text.parse()?)
}

fn sha(c: char) -> TestResult<CommitSha> {
    Ok(CommitSha::parse(&c.to_string().repeat(40))?)
}

fn pr_validator_keys(pr: u64) -> BTreeSet<String> {
    CoreviewSurface::ALL
        .into_iter()
        .map(|surface| surface_review_key(pr, surface.as_str()))
        .collect()
}

fn seed_coreview_rows(
    home: &Home,
    project: &ProjectSlug,
    pull_request: u64,
    head: &CommitSha,
    recorded_at: Timestamp,
    with_approval: bool,
) -> TestResult {
    let mut db = StateDb::open(home)?;
    let ts = recorded_at.to_string();
    db.write::<_, SeedError>(|tx| {
        tx.execute(
            "INSERT INTO review_gates
                (project, pull_request, cause, asked_by, owner_actor, source_ref, head_commit, involved_at, todo_id)
             VALUES (?1, ?2, 'owner_asked', 't3:rev-1', NULL, 'issue-comment:10', ?3, ?4, 'todo-1')",
            params![project.as_str(), pull_request, head.as_str(), ts],
        )?;
        tx.execute(
            "INSERT INTO review_pull_heads (project, pull_request, head_commit, todo_id, observed_at)
             VALUES (?1, ?2, ?3, 'todo-1', ?4)",
            params![project.as_str(), pull_request, head.as_str(), ts],
        )?;
        if with_approval {
            tx.execute(
                "INSERT INTO review_owner_approvals
                    (project, pull_request, head_commit, owner_actor, source_kind, source_ref, source_url,
                     writers, decision_words, carried_from_head, carried_by_session, recorded_at)
                 VALUES (?1, ?2, ?3, '{\"login\":\"alice\"}', 'native_review', 'pr-review:20',
                         'https://github.test/acme/demo/pull/15#pullrequestreview-20',
                         '[\"alice\"]', 'Ship it', NULL, NULL, ?4)",
                params![project.as_str(), pull_request, head.as_str(), ts],
            )?;
        }
        tx.execute(
            "INSERT INTO github_surface_cursors
                (project, number, scope_key, last_comment_key, last_comment_at)
             VALUES (?1, ?2, 'review:surface:pr_reviews', 'pr-review:20', ?3)",
            params![project.as_str(), pull_request, ts],
        )?;
        Ok(())
    })?;
    Ok(())
}

#[test]
fn gate_holds_enforces_owner_gate_and_revised_change_request_release_and_fails_closed() -> TestResult
{
    struct StubGateEvidence {
        pulls: Vec<OwnerGatedPull>,
        revised: BTreeMap<CommitSha, i64>,
        approved: BTreeMap<CommitSha, i64>,
    }
    impl GateHoldEvidence for StubGateEvidence {
        fn owner_gated_pulls(&self) -> Result<Vec<OwnerGatedPull>, String> {
            Ok(self.pulls.clone())
        }
        fn revised_change_request_ms(&self, commit: &CommitSha) -> Result<Option<i64>, String> {
            Ok(self.revised.get(commit).copied())
        }
        fn approved_ms(&self, commit: &CommitSha) -> Result<Option<i64>, String> {
            Ok(self.approved.get(commit).copied())
        }
    }

    let fixture = setup_repo()?;
    git::run(&fixture.root, ["checkout", "-q", "side"])?;
    let c1 = fixture.side.clone();
    let c2 = make_commit(&fixture.root, "b.txt", "c2")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;

    // Owner-gated PR with unapproved head holds c1 and c2.
    let mut ev = StubGateEvidence {
        pulls: vec![OwnerGatedPull {
            pull_request: 7,
            heads: vec![c2.clone()],
            approved_heads: Vec::new(),
        }],
        revised: BTreeMap::new(),
        approved: BTreeMap::new(),
    };
    let holds = gate_holds(&fixture.root, &c2, "main", &ev)?;
    assert_eq!(holds.len(), 2);
    assert!(
        holds
            .iter()
            .all(|h| h.cause == GateHoldCause::OwnerGate && h.pull_request == Some(7))
    );

    // Owner approval on c1 releases c1 but still holds c2.
    ev.pulls[0].approved_heads = vec![c1.clone()];
    let holds = gate_holds(&fixture.root, &c2, "main", &ev)?;
    assert_eq!(
        holds,
        vec![HeldGateFact {
            commit: c2.clone(),
            cause: GateHoldCause::OwnerGate,
            pull_request: Some(7),
        }]
    );

    // Owner approval on c2 releases both.
    ev.pulls[0].approved_heads = vec![c2.clone()];
    assert!(gate_holds(&fixture.root, &c2, "main", &ev)?.is_empty());

    // Revised change request on c1 holds candidate until a strict descendant
    // has an approval recorded strictly after the revision.
    ev.pulls.clear();
    ev.revised.insert(c1.clone(), 2000);
    ev.approved.insert(c2.clone(), 1500);
    assert_eq!(
        gate_holds(&fixture.root, &c2, "main", &ev)?,
        vec![HeldGateFact {
            commit: c1.clone(),
            cause: GateHoldCause::RevisedChangesRequested,
            pull_request: None,
        }]
    );
    ev.approved.insert(c2.clone(), 2500);
    assert!(gate_holds(&fixture.root, &c2, "main", &ev)?.is_empty());

    // Unresolvable head of an owner-gated PR fails closed.
    ev.pulls = vec![OwnerGatedPull {
        pull_request: 9,
        heads: vec![sha('f')?],
        approved_heads: Vec::new(),
    }];
    assert!(gate_holds(&fixture.root, &c2, "main", &ev).is_err());
    Ok(())
}

#[test]
fn open_work_sessions_protects_unmerged_standing_head_verdict_reviewer_until_merged() -> TestResult
{
    let fixture = setup_repo()?;
    let review_project = review::project(fixture.slug.clone(), &fixture.root);
    let reviewer = SessionRef::parse("t3:pr-reviewer")?;
    let now = at("2026-12-06T12:00:00Z")?;

    review::record(
        &fixture.home,
        &review_project,
        &RecordRequest {
            head: fixture.side.to_string(),
            base: fixture.base.to_string(),
            verdict: Verdict::Approve,
            report: "looks good".into(),
            caller: Some(reviewer.clone()),
        },
        &FixedPresence(PresenceAnswer::NotHeld),
        &|| now,
    )?;

    let work = Work::new(
        fixture.home.clone(),
        Env::from_pairs(std::iter::empty::<(&str, &str)>()),
        Arc::new(move || now),
        RuntimeRegistry::new(),
    );
    let project_ref = ProjectRef {
        slug: fixture.slug.clone(),
        root: fixture.root.clone(),
    };
    assert!(
        work.open_work_sessions(&project_ref)?.contains(&reviewer),
        "unmerged standing head verdict reviewer must stay protected"
    );

    merge_to_canonical(&fixture.root, &fixture.side)?;
    assert!(
        !work.open_work_sessions(&project_ref)?.contains(&reviewer),
        "once the commit reaches main, the standing head verdict reviewer is no longer protected"
    );
    Ok(())
}

#[test]
fn record_revises_standing_verdict_enforces_revision_order_noop_and_canonical_window() -> TestResult
{
    let fixture = setup_repo()?;
    let review_project = review::project(fixture.slug.clone(), &fixture.root);
    let rev1 = SessionRef::parse("t3:reviewer-1")?;
    let rev2 = SessionRef::parse("t3:reviewer-2")?;
    let call = |caller: &SessionRef,
                verdict: Verdict,
                report: &str,
                answer: PresenceAnswer,
                ts: Timestamp| {
        review::record(
            &fixture.home,
            &review_project,
            &RecordRequest {
                head: fixture.side.to_string(),
                base: fixture.base.to_string(),
                verdict,
                report: report.into(),
                caller: Some(caller.clone()),
            },
            &FixedPresence(answer),
            &|| ts,
        )
    };

    let first = call(
        &rev1,
        Verdict::Approve,
        "initial approval",
        PresenceAnswer::Held,
        at("2026-12-01T10:00:00Z")?,
    )?;
    assert_eq!(first.version, 1);

    // Identical (verdict, report) is refused as a no-op.
    assert!(matches!(
        call(
            &rev1,
            Verdict::Approve,
            "initial approval",
            PresenceAnswer::Held,
            at("2026-12-01T10:01:00Z")?,
        ),
        Err(ReviewError::Refused(_))
    ));

    // Different reviewer is refused while original reviewer is Held or CannotSay.
    assert!(matches!(
        call(
            &rev2,
            Verdict::NeedsWork,
            "found defect",
            PresenceAnswer::Held,
            at("2026-12-01T10:02:00Z")?,
        ),
        Err(ReviewError::Refused(_))
    ));
    assert!(matches!(
        call(
            &rev2,
            Verdict::NeedsWork,
            "found defect",
            PresenceAnswer::CannotSay,
            at("2026-12-01T10:03:00Z")?,
        ),
        Err(ReviewError::Refused(_))
    ));

    // Successor is admitted once original reviewer is NotHeld.
    let second = call(
        &rev2,
        Verdict::NeedsWork,
        "found defect",
        PresenceAnswer::NotHeld,
        at("2026-12-01T10:04:00Z")?,
    )?;
    assert_eq!(second.version, 2);

    // Once the commit reaches canonical main, further revisions are refused.
    merge_to_canonical(&fixture.root, &fixture.side)?;
    assert!(matches!(
        call(
            &rev2,
            Verdict::Approve,
            "after merge",
            PresenceAnswer::Held,
            at("2026-12-01T10:05:00Z")?,
        ),
        Err(ReviewError::Refused(_))
    ));
    Ok(())
}

#[test]
fn export_and_import_preserve_revised_change_request_hold_and_authoritative_coreview_state()
-> TestResult {
    let fixture = setup_repo()?;
    let review_project = review::project(fixture.slug.clone(), &fixture.root);
    let exporter = Home::at_user_home(fixture._dir.path().join("exporter"));
    fsx::create_dir_all(exporter.root())?;
    let rev = SessionRef::parse("t3:rev-1")?;
    let t1 = at("2026-12-06T10:00:00Z")?;
    let t2 = at("2026-12-06T10:05:00Z")?;

    // Record v1 Approve, then revise to v2 NeedsWork on `side`.
    review::record(
        &exporter,
        &review_project,
        &RecordRequest {
            head: fixture.side.to_string(),
            base: fixture.base.to_string(),
            verdict: Verdict::Approve,
            report: "initial".into(),
            caller: Some(rev.clone()),
        },
        &FixedPresence(PresenceAnswer::Held),
        &|| t1,
    )?;
    let v2 = review::record(
        &exporter,
        &review_project,
        &RecordRequest {
            head: fixture.side.to_string(),
            base: fixture.base.to_string(),
            verdict: Verdict::NeedsWork,
            report: "revised defect".into(),
            caller: Some(rev),
        },
        &FixedPresence(PresenceAnswer::Held),
        &|| t2,
    )?;
    assert_eq!(v2.version, 2);

    // Seed authoritative co-review tables + merged head + external cursor on exporter.
    seed_coreview_rows(&exporter, &fixture.slug, 77, &fixture.side, t2, true)?;
    let mut db = StateDb::open(&exporter)?;
    db.write::<_, SeedError>(|tx| {
        tx.execute(
            "INSERT INTO review_pull_heads (project, pull_request, head_commit, todo_id, observed_at)
             VALUES (?1, 77, ?2, NULL, ?3)",
            params![fixture.slug.as_str(), fixture.base.as_str(), t2.to_string()],
        )?;
        Ok(())
    })?;
    drop(db);

    let file = exporter.root().join("export.json");
    let exported = review::export(&exporter, &review_project, &file, t2)?;
    assert_eq!(exported.verdicts, 1);
    assert_eq!(exported.gates, 1);
    assert_eq!(exported.owner_approvals, 1);
    assert_eq!(
        exported.pull_heads, 1,
        "merged canonical head must be excluded from exported pull_heads"
    );

    review::import(&fixture.home, &fixture.slug, &file, None, t2)?;

    // F-2 proof: imported verdict keeps version number 2 and still triggers
    // RevisedChangesRequested in `candidate_gate_holds` on the importing host.
    let imported_evidence = review::evidence(&fixture.home, &fixture.slug, &fixture.side)?;
    let imported_verdict = imported_evidence
        .current()
        .ok_or("missing imported verdict")?;
    assert_eq!(imported_verdict.number, 2);
    assert_eq!(imported_verdict.verdict, Verdict::NeedsWork);

    let review_work = ReviewWork::new(
        fixture.home.clone(),
        Arc::new(GitHubAccess::new(fixture.home.clone())),
        None,
    );
    let project_ref = ProjectRef {
        slug: fixture.slug.clone(),
        root: fixture.root.clone(),
    };
    let holds = review_work.candidate_gate_holds(&project_ref, &fixture.side, false)?;
    assert_eq!(
        holds,
        vec![HeldGateFact {
            commit: fixture.side.clone(),
            cause: GateHoldCause::RevisedChangesRequested,
            pull_request: None,
        }]
    );

    // Owner-gate query and table state round-tripped; cursors were not imported.
    let other_head = sha('b')?;
    assert!(!review::head_lacks_owner_approval(
        &fixture.home,
        &fixture.slug,
        77,
        &fixture.side,
        false
    )?);
    assert!(review::head_lacks_owner_approval(
        &fixture.home,
        &fixture.slug,
        77,
        &other_head,
        false
    )?);
    assert!(review::head_lacks_owner_approval(
        &fixture.home,
        &fixture.slug,
        99,
        &other_head,
        true
    )?);
    assert!(!review::head_lacks_owner_approval(
        &fixture.home,
        &fixture.slug,
        99,
        &other_head,
        false
    )?);

    let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
    let cursor_count: i64 = read.conn().query_row(
        "SELECT COUNT(*) FROM github_surface_cursors WHERE project = ?1",
        params![fixture.slug.as_str()],
        |r| r.get(0),
    )?;
    assert_eq!(
        cursor_count, 0,
        "github_surface_cursors is external bookkeeping and must not be exported or imported"
    );
    let head_count: i64 = read.conn().query_row(
        "SELECT COUNT(*) FROM review_pull_heads WHERE project = ?1",
        params![fixture.slug.as_str()],
        |r| r.get(0),
    )?;
    assert_eq!(head_count, 1);
    Ok(())
}

#[test]
fn coreview_retirement_and_pruning_enforce_state_database_bounds() -> TestResult {
    let fixture = setup_repo()?;
    let review_project = review::project(fixture.slug.clone(), &fixture.root);
    let old = at("2026-10-01T00:00:00Z")?;
    let now = at("2026-12-06T12:00:00Z")?;

    // Branch `other` holds an active open PR #20; branch `side` holds PR #15
    // which we will merge onto `main`; branch `dropped` holds PR #30 which we
    // will delete so it becomes unreached and aged past retention.
    git::run(&fixture.root, ["checkout", "-qb", "other"])?;
    let active_head = make_commit(&fixture.root, "other.txt", "other")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;
    git::run(&fixture.root, ["checkout", "-qb", "dropped"])?;
    let dropped_head = make_commit(&fixture.root, "dropped.txt", "dropped")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;

    seed_coreview_rows(&fixture.home, &fixture.slug, 15, &fixture.side, now, true)?;
    seed_coreview_rows(&fixture.home, &fixture.slug, 20, &active_head, now, false)?;
    seed_coreview_rows(&fixture.home, &fixture.slug, 30, &dropped_head, old, true)?;

    // Seed `coreview:*` validators for PR #15 (will merge), #20 (stays open), #30 (closed).
    let validators = RequestValidators::for_home(&fixture.home);
    let mut entries = BTreeMap::new();
    for pr in [15u64, 20, 30] {
        for key in pr_validator_keys(pr) {
            entries.insert(
                key,
                Some(instrukt_runner::validators::CachedValidator {
                    etag: format!("\"etag-{pr}\""),
                    body: "[]".into(),
                }),
            );
        }
    }
    validators.save(&fixture.slug, &entries)?;

    // Seed a mention cursor and mention validator on PR #15 to prove review
    // pruning leaves disjoint `mention:` scopes untouched.
    {
        let mut db = StateDb::open(&fixture.home)?;
        db.write::<_, SeedError>(|tx| {
            tx.execute(
                "INSERT INTO github_surface_cursors
                    (project, number, scope_key, last_comment_key, last_comment_at)
                 VALUES (?1, 15, 'mention:todo-1:surface:pr_reviews', 'pr-review:20', ?2)",
                params![fixture.slug.as_str(), now.to_string()],
            )?;
            Ok(())
        })?;
    }
    validators.put_etag(
        &fixture.slug,
        &instrukt_runner::validators::surface_mention_key("todo-1", "pr_reviews", 15),
        "\"m-15\"",
    )?;

    // Merge `side` (PR #15) into canonical `main` and delete `dropped` (PR #30).
    merge_to_canonical(&fixture.root, &fixture.side)?;
    git::run(&fixture.root, ["branch", "-qD", "dropped"])?;

    // Direct prune pass with only PR #20 open:
    // - PR #15 head reached `main`: pruned from `review_pull_heads`, `review_gates`,
    //   `review:` rows in `github_surface_cursors`, and `surface:review:*` validators
    //   while leaving `mention:` rows and validators intact.
    // - PR #30 closed: pruned from `review:` rows in `github_surface_cursors` and `surface:review:*` validators.
    // - PR #20 still open & unmerged: kept across all tables and validators.
    let open_pulls = BTreeSet::from([20u64]);
    review::prune_coreview_state(&fixture.home, &review_project, &open_pulls)?;

    let count_in = |table: &str, pr: u64| -> TestResult<i64> {
        let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
        Ok(read.conn().query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE project = ?1 AND pull_request = ?2"),
            params![fixture.slug.as_str(), pr],
            |r| r.get(0),
        )?)
    };
    let count_review_cursors = |pr: u64| -> TestResult<i64> {
        let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
        Ok(read.conn().query_row(
            "SELECT COUNT(*) FROM github_surface_cursors
             WHERE project = ?1 AND number = ?2 AND substr(scope_key, 1, 7) = 'review:'",
            params![fixture.slug.as_str(), pr],
            |r| r.get(0),
        )?)
    };
    assert_eq!(count_in("review_pull_heads", 15)?, 0);
    assert_eq!(count_in("review_gates", 15)?, 0);
    assert_eq!(count_review_cursors(15)?, 0);
    assert_eq!(count_review_cursors(30)?, 0);

    assert_eq!(count_in("review_pull_heads", 20)?, 1);
    assert_eq!(count_in("review_gates", 20)?, 1);
    assert_eq!(count_review_cursors(20)?, 1);

    // Mention cursor & validator on PR #15 stayed intact.
    let mention_cursor_count: i64 = StateRead::open(&fixture.home)?
        .ok_or("missing state db")?
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM github_surface_cursors
             WHERE project = ?1 AND number = 15 AND scope_key = 'mention:todo-1:surface:pr_reviews'",
            params![fixture.slug.as_str()],
            |r| r.get(0),
        )?;
    assert_eq!(mention_cursor_count, 1);
    assert_eq!(
        validators
            .get_etag(
                &fixture.slug,
                &instrukt_runner::validators::surface_mention_key("todo-1", "pr_reviews", 15)
            )?
            .as_deref(),
        Some("\"m-15\"")
    );

    let remaining_keys: BTreeSet<String> = validators
        .load_prefix(&fixture.slug, SURFACE_REVIEW_PREFIX)?
        .into_keys()
        .collect();
    assert_eq!(remaining_keys, pr_validator_keys(20));

    // Commit-history retirement via `review::exempt` at `now` retires PR #30's
    // aged unreached `review_gates` and `review_owner_approvals` while keeping
    // PR #20's live gate intact.
    review::exempt(
        &fixture.home,
        &review_project,
        &ExemptRequest {
            commit: active_head.to_string(),
            basis: "retirement trigger".into(),
            caller: None,
        },
        &|| now,
    )?;
    assert_eq!(count_in("review_gates", 30)?, 0);
    assert_eq!(count_in("review_owner_approvals", 30)?, 0);
    assert_eq!(count_in("review_gates", 20)?, 1);
    Ok(())
}

#[test]
fn unreached_head_retirement_preserves_owner_gate_when_pr_has_newer_live_head() -> TestResult {
    let fixture = setup_repo()?;
    let review_project = review::project(fixture.slug.clone(), &fixture.root);
    let t_old = at("2026-10-01T00:00:00Z")?;
    let t_new = at("2026-12-05T12:00:00Z")?;
    let t_later = at("2026-12-06T12:00:00Z")?;

    // Owner becomes involved on PR #15 at initial head H0 (`fixture.side` on branch `side`).
    let h0 = fixture.side.clone();
    seed_coreview_rows(&fixture.home, &fixture.slug, 15, &h0, t_old, false)?;

    // Author force-pushes PR #15 from H0 to a divergent commit H1 on `side`,
    // leaving H0 unreached by every branch while H1 stays live on `side`.
    git::run(&fixture.root, ["checkout", "-q", "side"])?;
    git::run(&fixture.root, ["reset", "--hard", "main"])?;
    let h1 = make_commit(&fixture.root, "replacement.txt", "force-pushed replacement")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;

    // Observation records newer head H1 for PR #15 without moving `review_gates.head_commit` (H0).
    let mut db = StateDb::open(&fixture.home)?;
    db.write::<_, SeedError>(|tx| {
        tx.execute(
            "INSERT INTO review_pull_heads (project, pull_request, head_commit, todo_id, observed_at)
             VALUES (?1, 15, ?2, 'todo-1', ?3)",
            params![fixture.slug.as_str(), h1.as_str(), t_new.to_string()],
        )?;
        Ok(())
    })?;
    drop(db);

    // Past the retention window, recording an exemption triggers `_store::retire`
    // -> `retire_commit_history` with H0 classified as `aged.unreached`.
    review::exempt(
        &fixture.home,
        &review_project,
        &ExemptRequest {
            commit: h1.to_string(),
            basis: "retirement trigger past recovery window".into(),
            caller: None,
        },
        &|| t_later,
    )?;

    // H0 retired from `review_pull_heads`, but PR #15 still holds live H1 AND
    // its owner gate MUST remain intact (`review.owner_approval = false`).
    let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
    let gate_count: i64 = read.conn().query_row(
        "SELECT COUNT(*) FROM review_gates WHERE project = ?1 AND pull_request = 15",
        params![fixture.slug.as_str()],
        |r| r.get(0),
    )?;
    let remaining_heads: Vec<String> = {
        let mut stmt = read.conn().prepare(
            "SELECT head_commit FROM review_pull_heads WHERE project = ?1 AND pull_request = 15",
        )?;
        stmt.query_map(params![fixture.slug.as_str()], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?
    };
    drop(read);
    assert_eq!(
        gate_count, 1,
        "owner gate for unmerged PR #15 must survive retirement of force-pushed-away H0"
    );
    assert_eq!(remaining_heads, vec![h1.to_string()]);
    assert!(
        review::head_lacks_owner_approval(&fixture.home, &fixture.slug, 15, &h1, false)?,
        "newer live head H1 must remain owner-gated without review.owner_approval=true"
    );

    let review_work = ReviewWork::new(
        fixture.home.clone(),
        Arc::new(GitHubAccess::new(fixture.home.clone())),
        None,
    );
    let project_ref = ProjectRef {
        slug: fixture.slug.clone(),
        root: fixture.root.clone(),
    };
    let holds = review_work.candidate_gate_holds(&project_ref, &h1, false)?;
    assert_eq!(
        holds,
        vec![HeldGateFact {
            commit: h1.clone(),
            cause: GateHoldCause::OwnerGate,
            pull_request: Some(15),
        }]
    );

    // Once H1 finally reaches canonical `main`, pruning retires both H1 and the PR #15 gate.
    merge_to_canonical(&fixture.root, &h1)?;
    review::prune_coreview_state(&fixture.home, &review_project, &BTreeSet::new())?;
    let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
    let gate_after_merge: i64 = read.conn().query_row(
        "SELECT COUNT(*) FROM review_gates WHERE project = ?1 AND pull_request = 15",
        params![fixture.slug.as_str()],
        |r| r.get(0),
    )?;
    let heads_after_merge: i64 = read.conn().query_row(
        "SELECT COUNT(*) FROM review_pull_heads WHERE project = ?1 AND pull_request = 15",
        params![fixture.slug.as_str()],
        |r| r.get(0),
    )?;
    assert_eq!(heads_after_merge, 0);
    assert_eq!(
        gate_after_merge, 0,
        "once H1 reaches canonical main and no unmerged heads remain, PR #15's gate retires"
    );
    Ok(())
}

#[test]
fn todo_only_reflection_pass_prunes_and_retires_coreview_state_with_automatic_review_off()
-> TestResult {
    static T3_DECL: instrukt_core::config::RuntimeDeclaration =
        instrukt_core::config::RuntimeDeclaration {
            name: "t3",
            purges_threads: false,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: false,
            native_capabilities: instrukt_core::config::NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: None,
        };
    static DECLS: [&instrukt_core::config::RuntimeDeclaration; 1] = [&T3_DECL];
    instrukt_core::config::install_runtime_declarations(&DECLS);

    let fixture = setup_repo()?;
    let old = at("2026-10-01T00:00:00Z")?;
    let now = at("2026-12-06T12:00:00Z")?;

    // Branch `other` holds active open PR #20 (aged approval on still-reached head);
    // branch `side` holds PR #15 (will merge into `main`);
    // branch `dropped` holds PR #30 (will be deleted and aged past retention).
    git::run(&fixture.root, ["checkout", "-qb", "other"])?;
    let active_head = make_commit(&fixture.root, "other.txt", "other")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;
    git::run(&fixture.root, ["checkout", "-qb", "dropped"])?;
    let dropped_head = make_commit(&fixture.root, "dropped.txt", "dropped")?;
    git::run(&fixture.root, ["checkout", "-q", "main"])?;

    // Configure a todo-only project (`modules.todos: true`, `review.automatic: false`)
    // where `review::publish` never runs and the runner drives only `Reflection`.
    fsx::write(
        fixture.home.root().join(CONFIG_FILE_NAME),
        format!(
            "schema_version: {GLOBAL_SCHEMA_VERSION}\nllm:\n  screening:\n    - url: http://127.0.0.1:1234/v1\n      model: test-screener\n      api_key: null\n"
        ),
    )?;
    fsx::write(
        fixture.root.join(CONFIG_FILE_NAME),
        format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules:\n  todos: true\ngithub:\n  repository: acme/demo\nreview:\n  automatic: false\n"
        ),
    )?;

    let work = Work::new(
        fixture.home.clone(),
        Env::from_pairs(std::iter::empty::<(&str, &str)>()),
        Arc::new(move || now),
        RuntimeRegistry::new(),
    );
    let project_ref = ProjectRef {
        slug: fixture.slug.clone(),
        root: fixture.root.clone(),
    };

    // Create an active todo linked to PR #20 so `active_todo_pulls` tracks it.
    let created = work.create(
        &project_ref,
        CreateRequest {
            slug: TodoSlug::parse("active-pr-20")?,
            content: "Active todo linked to PR #20".into(),
            kind: TodoKind::Feature,
            icebox: false,
            after: Vec::new(),
            group: None,
            schedule: None,
            catch_up: None,
            human_involved: None,
            hold: None,
        },
    )?;
    let mut db = StateDb::open(&fixture.home)?;
    db.write::<_, SeedError>(|tx| {
        tx.execute(
            "UPDATE reflections SET pull_number = 20 WHERE todo_id = ?1",
            params![created.value.id.as_str()],
        )?;
        Ok(())
    })?;
    drop(db);

    seed_coreview_rows(&fixture.home, &fixture.slug, 15, &fixture.side, now, true)?;
    seed_coreview_rows(&fixture.home, &fixture.slug, 20, &active_head, old, true)?;
    seed_coreview_rows(&fixture.home, &fixture.slug, 30, &dropped_head, old, true)?;

    let validators = RequestValidators::for_home(&fixture.home);
    let mut entries = BTreeMap::new();
    for pr in [15u64, 20, 30] {
        for key in pr_validator_keys(pr) {
            entries.insert(
                key,
                Some(instrukt_runner::validators::CachedValidator {
                    etag: format!("\"etag-{pr}\""),
                    body: "[]".into(),
                }),
            );
        }
    }
    validators.save(&fixture.slug, &entries)?;

    // Merge PR #15 into canonical `main` and delete abandoned branch `dropped` (PR #30).
    merge_to_canonical(&fixture.root, &fixture.side)?;
    git::run(&fixture.root, ["branch", "-qD", "dropped"])?;

    // Exercise the real todo-only production route (`Reflection::begin_pass` ->
    // `sync_reflection`) with NO direct helper or `review::exempt` call.
    let pass = work.begin_pass(&project_ref)?;
    let _report = pass.sync_reflection()?;

    let count_in = |table: &str, pr: u64| -> TestResult<i64> {
        let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
        Ok(read.conn().query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE project = ?1 AND pull_request = ?2"),
            params![fixture.slug.as_str(), pr],
            |r| r.get(0),
        )?)
    };

    let count_review_cursors = |pr: u64| -> TestResult<i64> {
        let read = StateRead::open(&fixture.home)?.ok_or("missing state db")?;
        Ok(read.conn().query_row(
            "SELECT COUNT(*) FROM github_surface_cursors
             WHERE project = ?1 AND number = ?2 AND substr(scope_key, 1, 7) = 'review:'",
            params![fixture.slug.as_str(), pr],
            |r| r.get(0),
        )?)
    };

    // Merged PR #15 is pruned across pull heads, gates, cursors, and validators.
    assert_eq!(count_in("review_pull_heads", 15)?, 0);
    assert_eq!(count_in("review_gates", 15)?, 0);
    assert_eq!(count_review_cursors(15)?, 0);

    // Abandoned aged unreached PR #30 is pruned (cursors/validators) AND retired
    // (pull heads, gates, owner approvals) on the todo-only reflection pass.
    assert_eq!(count_in("review_pull_heads", 30)?, 0);
    assert_eq!(count_in("review_gates", 30)?, 0);
    assert_eq!(count_in("review_owner_approvals", 30)?, 0);
    assert_eq!(count_review_cursors(30)?, 0);

    // Active unmerged PR #20 keeps its head, gate, approval (even though aged,
    // its branch is still reached), cursor, and exact validator keys.
    assert_eq!(count_in("review_pull_heads", 20)?, 1);
    assert_eq!(count_in("review_gates", 20)?, 1);
    assert_eq!(count_in("review_owner_approvals", 20)?, 1);
    assert_eq!(count_review_cursors(20)?, 1);

    let remaining_keys: BTreeSet<String> = validators
        .load_prefix(&fixture.slug, SURFACE_REVIEW_PREFIX)?
        .into_keys()
        .collect();
    assert_eq!(remaining_keys, pr_validator_keys(20));
    Ok(())
}
