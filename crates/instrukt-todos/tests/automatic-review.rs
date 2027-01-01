//! Work's side of automatic review against GitHub's API: what publishing a
//! verdict reads before it writes and never writes twice, what another
//! computer recognises (`github-apps`, Verdict publication), and which
//! co-review reaches the reviewer (`review-conversation`).
#![cfg(test)]

use std::collections::BTreeSet;
use std::sync::Arc;

use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug, SessionRef};
use instrukt_runner::interfaces::{
    AutomaticReview as _, CandidateFinding, CandidateQuery, ConfirmedCoreviewWake,
    CoreviewObservedPull, ProjectRef, PublishPass, PublishTrigger,
};
use instrukt_runner::review::{PresenceAnswer, SessionPresence};
use instrukt_test_support::github::{CannedResponse, FakeGitHub, PullSeed, RecordedRequest};
use instrukt_test_support::{github, repo};
use instrukt_todos::work::GitHubAccess;
use instrukt_todos::work::review::{self, RecordRequest, ReviewWork, Verdict};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const REPOSITORY: &str = "acme/demo";
const REVIEWER_APP: u64 = 3;

const REVIEWER: &str = "t3:reviewer";

struct AlwaysHeld;
impl SessionPresence for AlwaysHeld {
    fn presence(&self, _: &str) -> PresenceAnswer {
        PresenceAnswer::Held
    }
}

/// The reviewer's session is archived or deleted.
struct NeverHeld;
impl SessionPresence for NeverHeld {
    fn presence(&self, _: &str) -> PresenceAnswer {
        PresenceAnswer::NotHeld
    }
}

/// A pull request on GitHub and the computer whose reviewer judges its head.
struct Reviewed {
    dir: tempfile::TempDir,
    home: Home,
    project: ProjectRef,
    github: FakeGitHub,
    base: CommitSha,
    head: CommitSha,
    pull: u64,
}

/// What one wake's publication asked GitHub, and whose verdicts it
/// recognised as published already.
struct Wake {
    requests: Vec<RecordedRequest>,
    recognised: BTreeSet<CommitSha>,
}

impl Wake {
    fn count(&self, method: &str, path: &str) -> usize {
        self.requests
            .iter()
            .filter(|request| request.method == method && request.path == path)
            .count()
    }
}

fn at(minutes: i64) -> TestResult<Timestamp> {
    Ok("2030-04-06T12:00:00Z".parse::<Timestamp>()? + SignedDuration::from_mins(minutes))
}

fn sweep() -> PublishTrigger {
    PublishTrigger {
        sweep: true,
        ..PublishTrigger::default()
    }
}

fn between_sweeps() -> PublishTrigger {
    PublishTrigger::default()
}

impl Reviewed {
    fn new() -> TestResult<Self> {
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let github = FakeGitHub::start(|error| {
            assert!(std::thread::panicking(), "{error}");
            eprintln!("{error}");
        })?;
        github.add_repo(REPOSITORY)?.set_installation_permissions(
            REVIEWER_APP,
            json!({"contents":"read","pull_requests":"write","statuses":"write","issues":"write","checks":"read"}),
        )?;
        let home = computer(&dir, &github, "home")?;
        let root = dir.path().join("demo");
        fsx::create_dir_all(&root)?;
        repo::git(&root, ["init", "-q", "-b", "main"])?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: demo\nmodules: {{todos: false}}\ngithub: {{repository: {REPOSITORY}}}\nreview: {{automatic: true}}\n"
            ),
        )?;
        repo::git(&root, ["add", "instrukt.yaml"])?;
        repo::git(&root, ["commit", "-qm", "chore: the project"])?;
        repo::git(&root, ["update-ref", "refs/remotes/origin/main", "main"])?;
        let base = CommitSha::parse(&repo::git(&root, ["rev-parse", "HEAD"])?)?;
        repo::git(&root, ["checkout", "-qb", "feature"])?;
        fsx::write(root.join("change.txt"), "a change\n")?;
        repo::git(&root, ["add", "change.txt"])?;
        repo::git(&root, ["commit", "-qm", "feat: a change"])?;
        let head = CommitSha::parse(&repo::git(&root, ["rev-parse", "HEAD"])?)?;
        repo::git(&root, ["checkout", "-q", "main"])?;
        github
            .set_branch(REPOSITORY, "main", base.as_str())?
            .set_branch(REPOSITORY, "feature", head.as_str())?;
        let pull = github.seed_pull(
            REPOSITORY,
            PullSeed {
                title: "A change".into(),
                head: "feature".into(),
                base: "main".into(),
                ..PullSeed::default()
            },
        )?;
        Ok(Self {
            dir,
            home,
            project: ProjectRef {
                slug: ProjectSlug::parse("demo")?,
                root,
            },
            github,
            base,
            head,
            pull,
        })
    }

    /// The reviewer records `verdict` on the pull request's head.
    fn record(&self, verdict: Verdict, minutes: i64) -> TestResult {
        self.record_as(REVIEWER, &AlwaysHeld, verdict, minutes)
    }

    fn record_as(
        &self,
        session: &str,
        presence: &dyn SessionPresence,
        verdict: Verdict,
        minutes: i64,
    ) -> TestResult {
        let now = at(minutes)?;
        review::record(
            &self.home,
            &review::project(self.project.slug.clone(), &self.project.root),
            &RecordRequest {
                head: self.head.to_string(),
                base: self.base.to_string(),
                verdict,
                report: format!("The verdict at {now}."),
                caller: Some(SessionRef::parse(session)?),
            },
            presence,
            &|| now,
        )?;
        Ok(())
    }

    /// Work's review port as one wake of the computer at `home` opens it.
    fn port(&self, home: &Home, minutes: i64) -> TestResult<ReviewWork> {
        github::sync_auth_clock(home.user_home(), Some(&at(minutes)?.to_string()))?;
        let access = Arc::new(GitHubAccess::new(home.clone()));
        Ok(ReviewWork::new(home.clone(), access, None))
    }

    fn wake_at(&self, home: &Home, minutes: i64, trigger: &PublishTrigger) -> TestResult<Wake> {
        let now = at(minutes)?;
        let before = self.github.requests()?.len();
        let recognised = self
            .port(home, minutes)?
            .publish(
                &PublishPass {
                    project: &self.project,
                    repository: REPOSITORY,
                    eligible: &[(self.pull, self.head.clone())],
                    candidate: None,
                    trigger,
                    contributor_intake: false,
                },
                now,
                &|| now,
            )
            .unwrap_or_else(|error| {
                // The runner reports a failed pass and the next wake retries.
                eprintln!("publication failed: {error}");
                BTreeSet::new()
            });
        Ok(Wake {
            requests: self.github.requests()?.split_off(before),
            recognised,
        })
    }

    fn wake(&self, minutes: i64, trigger: &PublishTrigger) -> TestResult<Wake> {
        self.wake_at(&self.home, minutes, trigger)
    }

    fn reviews(&self) -> TestResult<Vec<Value>> {
        Ok(self.github.reviews(REPOSITORY, self.pull)?)
    }

    /// The head's review statuses, newest first.
    fn statuses(&self) -> TestResult<Vec<Value>> {
        Ok(self.github.statuses(REPOSITORY, self.head.as_str())?)
    }

    fn reviews_path(&self) -> String {
        format!("/repos/{REPOSITORY}/pulls/{}/reviews", self.pull)
    }

    fn statuses_path(&self) -> String {
        format!("/repos/{REPOSITORY}/commits/{}/statuses", self.head)
    }

    fn post_status_path(&self) -> String {
        format!("/repos/{REPOSITORY}/statuses/{}", self.head)
    }

    /// An approval GitHub shows and this computer recorded as published,
    /// then revised to needs work.
    fn revised() -> TestResult<Self> {
        let reviewed = Self::new()?;
        reviewed.record(Verdict::Approve, 0)?;
        reviewed.wake(1, &between_sweeps())?;
        assert_eq!(reviewed.reviews()?.len(), 1);
        assert_eq!(reviewed.statuses()?.len(), 1);
        reviewed.record(Verdict::NeedsWork, 2)?;
        Ok(reviewed)
    }
}

/// A computer whose home knows the GitHub Apps and nothing else.
fn computer(dir: &tempfile::TempDir, github: &FakeGitHub, name: &str) -> TestResult<Home> {
    let home = Home::at_user_home(dir.path().join(name));
    fsx::create_dir_all(home.root())?;
    github.configure_at(home.user_home(), home.root())?;
    Ok(home)
}

#[test]
fn a_first_publication_reads_both_destinations_before_it_writes() -> TestResult {
    let reviewed = Reviewed::new()?;
    reviewed.record(Verdict::NeedsWork, 0)?;

    // Nothing recorded says whether an earlier, interrupted write arrived.
    let wake = reviewed.wake(1, &between_sweeps())?;

    let order = |method: &str, path: &str| {
        wake.requests
            .iter()
            .position(|request| request.method == method && request.path == path)
    };
    let read = order("GET", &reviewed.reviews_path());
    assert!(read.is_some() && read < order("POST", &reviewed.reviews_path()));
    let read = order("GET", &reviewed.statuses_path());
    assert!(read.is_some() && read < order("POST", &reviewed.post_status_path()));
    let review = &reviewed.reviews()?[0];
    let status = &reviewed.statuses()?[0];
    assert_eq!(status["state"], "failure");
    assert_eq!(status["target_url"], review["html_url"]);
    Ok(())
}

#[test]
fn a_revised_verdict_is_written_without_reading_first() -> TestResult {
    let reviewed = Reviewed::revised()?;

    let wake = reviewed.wake(3, &between_sweeps())?;

    assert_eq!(wake.count("GET", &reviewed.reviews_path()), 0);
    assert_eq!(wake.count("GET", &reviewed.statuses_path()), 0);
    let reviews = reviewed.reviews()?;
    assert_eq!(reviews.len(), 2);
    let status = &reviewed.statuses()?[0];
    assert_eq!(status["state"], "failure");
    assert_eq!(status["target_url"], reviews[1]["html_url"]);
    Ok(())
}

/// GitHub took the revised review although its answer was lost: the next
/// wake looks, finds it, and completes the status without a second review.
fn assert_review_is_not_repeated(reviewed: &Reviewed) -> TestResult {
    reviewed.wake(3, &between_sweeps())?;
    assert_eq!(reviewed.reviews()?.len(), 2, "GitHub accepted the review");

    let retry = reviewed.wake(5, &between_sweeps())?;

    assert_ne!(retry.count("GET", &reviewed.reviews_path()), 0);
    assert_eq!(retry.count("POST", &reviewed.reviews_path()), 0);
    assert_eq!(reviewed.reviews()?.len(), 2);
    assert_eq!(reviewed.statuses()?[0]["state"], "failure");
    Ok(())
}

fn unusable_answer() -> CannedResponse {
    CannedResponse {
        status: 502,
        headers: vec![],
        body: json!({"message": "Bad Gateway"}),
    }
}

#[test]
fn a_review_github_accepted_behind_a_server_error_is_not_repeated() -> TestResult {
    let reviewed = Reviewed::revised()?;
    reviewed.github.accept_then_respond_once(
        "POST",
        &reviewed.reviews_path(),
        unusable_answer(),
    )?;
    assert_review_is_not_repeated(&reviewed)
}

#[test]
fn a_review_github_accepted_before_the_connection_dropped_is_not_repeated() -> TestResult {
    let reviewed = Reviewed::revised()?;
    reviewed
        .github
        .accept_then_drop_once("POST", &reviewed.reviews_path())?;
    assert_review_is_not_repeated(&reviewed)
}

#[test]
fn a_status_github_accepted_behind_a_server_error_is_not_repeated() -> TestResult {
    let reviewed = Reviewed::revised()?;
    reviewed.github.accept_then_respond_once(
        "POST",
        &reviewed.post_status_path(),
        unusable_answer(),
    )?;
    reviewed.wake(3, &between_sweeps())?;
    assert_eq!(reviewed.statuses()?.len(), 2, "GitHub accepted the status");

    let retry = reviewed.wake(5, &between_sweeps())?;

    assert_ne!(retry.count("GET", &reviewed.statuses_path()), 0);
    assert_eq!(retry.count("POST", &reviewed.post_status_path()), 0);
    assert_eq!(reviewed.statuses()?.len(), 2);
    Ok(())
}

#[test]
fn a_review_github_refused_is_sent_again_without_reading() -> TestResult {
    let reviewed = Reviewed::revised()?;
    reviewed.github.respond_once(
        "POST",
        &reviewed.reviews_path(),
        CannedResponse {
            status: 401,
            headers: vec![],
            body: json!({"message": "Bad credentials"}),
        },
    )?;
    reviewed.wake(3, &between_sweeps())?;
    assert_eq!(reviewed.reviews()?.len(), 1, "GitHub refused the review");

    let retry = reviewed.wake(5, &between_sweeps())?;

    assert_eq!(retry.count("GET", &reviewed.reviews_path()), 0);
    assert_eq!(retry.count("POST", &reviewed.reviews_path()), 1);
    assert_eq!(reviewed.reviews()?.len(), 2);
    Ok(())
}

#[test]
fn a_sweep_restores_a_review_status_that_lost_its_link() -> TestResult {
    let reviewed = Reviewed::new()?;
    reviewed.record(Verdict::Approve, 0)?;
    reviewed.wake(1, &between_sweeps())?;
    reviewed.github.set_review_status_with_creator(
        REPOSITORY,
        reviewed.head.as_str(),
        github::StatusState::Success,
        "instruktai-reviewer[bot]",
        "drifted description",
        None,
    )?;

    let wake = reviewed.wake(31, &sweep())?;

    assert_eq!(wake.count("POST", &reviewed.post_status_path()), 1);
    assert_eq!(
        reviewed.statuses()?[0]["target_url"],
        reviewed.reviews()?[0]["html_url"]
    );
    Ok(())
}

#[test]
fn a_sweep_over_an_unchanged_verdict_is_answered_from_validators() -> TestResult {
    let reviewed = Reviewed::new()?;
    reviewed.github.keep_tokens()?;
    reviewed.record(Verdict::NeedsWork, 0)?;
    reviewed.wake(1, &between_sweeps())?;
    reviewed.wake(31, &sweep())?;

    let wake = reviewed.wake(59, &sweep())?;

    for path in [reviewed.reviews_path(), reviewed.statuses_path()] {
        let answers: Vec<_> = wake
            .requests
            .iter()
            .filter(|request| request.path == path)
            .map(|request| (request.method.as_str(), request.status))
            .collect();
        assert_eq!(answers, [("GET", 304)], "{path}");
    }
    assert_eq!(wake.count("POST", &reviewed.post_status_path()), 0);
    Ok(())
}

#[test]
fn another_computer_recognises_a_published_verdict_and_asks_no_more_between_sweeps() -> TestResult {
    let reviewed = Reviewed::new()?;
    reviewed.record(Verdict::Approve, 0)?;
    reviewed.wake(1, &between_sweeps())?;
    let other = computer(&reviewed.dir, &reviewed.github, "other")?;

    let first = reviewed.wake_at(&other, 31, &sweep())?;
    assert!(first.recognised.contains(&reviewed.head));
    let idle = reviewed.wake_at(&other, 36, &between_sweeps())?;

    assert!(idle.recognised.contains(&reviewed.head));
    assert!(idle.requests.is_empty(), "{:?}", idle.requests);
    Ok(())
}

#[test]
fn a_candidates_approval_and_its_later_hold_are_each_published_once() -> TestResult {
    let reviewed = Reviewed::new()?;
    let root = &reviewed.project.root;
    repo::git(root, ["checkout", "-qb", "integrate"])?;
    repo::git(root, ["merge", "-q", "--no-ff", "-m", "merge", "feature"])?;
    let candidate = CommitSha::parse(&repo::git(root, ["rev-parse", "HEAD"])?)?;
    repo::git(root, ["checkout", "-q", "main"])?;
    // One wake's judgment of the candidate, and what it asked GitHub of it.
    let judge = |minutes: i64| -> TestResult<(CandidateFinding, Vec<String>)> {
        let now = at(minutes)?;
        let before = reviewed.github.requests()?.len();
        let finding = reviewed.port(&reviewed.home, minutes)?.candidate(
            &CandidateQuery {
                project: &reviewed.project,
                repository: REPOSITORY,
                candidate: &candidate,
                pulls: &[],
                presence: &AlwaysHeld,
                trigger: &between_sweeps(),
            },
            now,
            &|| now,
        )?;
        let asked = reviewed.github.requests()?[before..]
            .iter()
            .filter(|request| request.path.contains(candidate.as_str()))
            .map(|request| request.method.clone())
            .collect();
        Ok((finding, asked))
    };
    let shown = || -> TestResult<Vec<Value>> {
        Ok(reviewed
            .github
            .statuses(REPOSITORY, candidate.as_str())?
            .iter()
            .map(|status| status["state"].clone())
            .collect())
    };

    reviewed.record(Verdict::Approve, 0)?;
    let (covered, _) = judge(1)?;
    assert!(
        matches!(
            covered,
            CandidateFinding::Covered | CandidateFinding::Settled
        ),
        "{covered:?}"
    );
    assert_eq!(shown()?, ["success"]);
    let (settled, asked) = judge(3)?;
    assert_eq!(settled, CandidateFinding::Settled);
    assert!(asked.is_empty(), "{asked:?}");

    reviewed.record(Verdict::NeedsWork, 4)?;
    let (held, asked) = judge(5)?;
    assert!(matches!(held, CandidateFinding::HeldByGate(_)), "{held:?}");
    assert_eq!(asked, ["POST"], "the hold is written without reading");
    assert_eq!(shown()?, ["failure", "success"]);
    let (_, asked) = judge(7)?;
    assert!(asked.is_empty(), "{asked:?}");
    Ok(())
}

#[test]
fn co_review_reads_the_repository_the_tracked_remote_names() -> TestResult {
    let reviewed = Reviewed::new()?;
    let root = &reviewed.project.root;
    let remote = format!("https://127.0.0.1/{REPOSITORY}.git");
    repo::git(root, ["remote", "add", "origin", &remote])?;
    repo::git(root, ["config", "branch.main.remote", "origin"])?;
    let file = root.join("instrukt.yaml");
    let setting = format!("github: {{repository: {REPOSITORY}}}\n");
    let layer = std::fs::read_to_string(&file)?;
    assert!(layer.contains(&setting), "{layer}");
    fsx::write(&file, layer.replace(&setting, ""))?;
    reviewed
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")?;
    reviewed.record(Verdict::Approve, 0)?;
    let comment = reviewed.github.seed_pull_comment(
        REPOSITORY,
        reviewed.pull,
        "alice",
        "COLLABORATOR",
        "Please double-check this boundary condition.",
        None,
    )?;
    let now = at(1)?;
    let pass = reviewed.port(&reviewed.home, 1)?.observe_coreview(
        &reviewed.project,
        &[CoreviewObservedPull {
            pull_request: reviewed.pull,
            head: reviewed.head.clone(),
            base: Some(reviewed.base.clone()),
            target_reviewer: None,
        }],
        now,
        &|| now,
    )?;
    let woken: Vec<_> = pass.wakes.iter().map(|wake| &wake.comment_key).collect();
    assert_eq!(woken, [&format!("pr-review-comment:{comment}")]);
    Ok(())
}

#[test]
fn a_successor_receives_each_new_comment_once_and_none_after_the_merge() -> TestResult {
    const SUCCESSOR: &str = "t3:successor";
    let reviewed = Reviewed::new()?;
    reviewed
        .github
        .set_collaborator_permission(REPOSITORY, "alice", "write")?;
    let comment = |body: &str| -> TestResult<String> {
        let id = reviewed.github.seed_pull_comment(
            REPOSITORY,
            reviewed.pull,
            "alice",
            "COLLABORATOR",
            body,
            None,
        )?;
        Ok(format!("pr-review-comment:{id}"))
    };
    // One wake's observation: the comments it hands over, and to whom.
    let observe = |minutes: i64| -> TestResult<Vec<(String, String)>> {
        let now = at(minutes)?;
        let pass = reviewed.port(&reviewed.home, minutes)?.observe_coreview(
            &reviewed.project,
            &[CoreviewObservedPull {
                pull_request: reviewed.pull,
                head: reviewed.head.clone(),
                base: Some(reviewed.base.clone()),
                target_reviewer: None,
            }],
            now,
            &|| now,
        )?;
        let handed_over: Vec<_> = pass
            .wakes
            .iter()
            .map(|wake| ConfirmedCoreviewWake {
                pull_request: wake.pull_request,
                surface_kind: wake.surface_kind,
                comment_key: wake.comment_key.clone(),
            })
            .collect();
        pass.handover.confirm(&handed_over)?;
        Ok(pass
            .wakes
            .into_iter()
            .map(|wake| (wake.comment_key, wake.target_reviewer.to_string()))
            .collect())
    };
    reviewed.record(Verdict::Approve, 0)?;
    let first = comment("Please double-check this boundary condition.")?;
    assert_eq!(observe(1)?, [(first, REVIEWER.to_owned())]);

    // The reviewer is gone; whoever took over does not get its comment again.
    reviewed.record_as(SUCCESSOR, &NeverHeld, Verdict::NeedsWork, 2)?;
    assert_eq!(observe(3)?, []);
    let second = comment("The boundary is safe after all.")?;
    assert_eq!(observe(4)?, [(second, SUCCESSOR.to_owned())]);
    assert_eq!(observe(5)?, []);

    // On the canonical branch the head takes no more review.
    repo::git(
        &reviewed.project.root,
        [
            "update-ref",
            "refs/remotes/origin/main",
            reviewed.head.as_str(),
        ],
    )?;
    comment("A note on what has landed.")?;
    assert_eq!(observe(6)?, []);
    Ok(())
}
