//! One live read of an integration candidate against GitHub's API
//! (`integration-gate`, Candidate and verification): what the canonical
//! branch's required checks say of it, and what stays usable afterwards.

use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::ci::{
    CandidateRequirements, CiClient, CiError, CiRead, CiState, cached_candidate_checks,
};
use instrukt_runner::state::RunnerState;
use instrukt_test_support::github::{CannedResponse, FakeGitHub, StatusState};
use serde_json::{Value, json};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const REPOSITORY: &str = "acme/demo";
const PROJECT_APP: u64 = 1;
/// The App whose bot reports `ci/bot-gate`, as a commit status and without
/// a check run.
const REPORTING_APP: u64 = 2;
const REPORTING_BOT: &str = "instruktai-author[bot]";
const BRANCH_POLICY: &str = "/branches/main";
const BRANCH_RULES: &str = "/rules/branches/main";

struct Candidate {
    _dir: tempfile::TempDir,
    state: RunnerState,
    project: ProjectSlug,
    github: FakeGitHub,
    token: String,
    sha: CommitSha,
}

impl Candidate {
    /// A candidate whose `ci/bot-gate` status is `status`.
    fn new(status: StatusState) -> TestResult<Self> {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())?;
        let github = FakeGitHub::start(|error| {
            assert!(std::thread::panicking(), "{error}");
            eprintln!("{error}");
        })?;
        github
            .add_repo(REPOSITORY)?
            .set_branch(REPOSITORY, "main", &"a".repeat(40))?;
        let candidate = Self {
            state: RunnerState::new(&Home::at_user_home(dir.path().to_path_buf())),
            _dir: dir,
            project: ProjectSlug::parse("demo")?,
            token: github.issue_token(PROJECT_APP)?,
            github,
            sha: CommitSha::parse(&"c".repeat(40))?,
        };
        candidate.report(status)?;
        Ok(candidate)
    }

    fn report(&self, status: StatusState) -> TestResult {
        self.github.set_login(REPORTING_BOT)?.set_status(
            REPOSITORY,
            self.sha.as_str(),
            "ci/bot-gate",
            status,
        )?;
        Ok(())
    }

    /// The canonical branch's rules require `ci/bot-gate`, from `app` when
    /// one is named, for the next read.
    fn require(&self, app: Option<u64>) -> TestResult {
        self.answer(
            BRANCH_RULES,
            200,
            json!([{
                "type": "required_status_checks",
                "parameters": {"required_status_checks": [
                    {"context": "ci/bot-gate", "integration_id": app}
                ]}
            }]),
        )
    }

    fn answer(&self, path: &str, status: u16, body: Value) -> TestResult {
        self.github.respond_once(
            "GET",
            path,
            CannedResponse {
                status,
                body,
                headers: Vec::new(),
            },
        )?;
        Ok(())
    }

    fn read(&self) -> TestResult<(CiState, Result<CandidateRequirements, CiError>)> {
        let now: jiff::Timestamp = "2030-01-01T12:00:00Z".parse()?;
        let gate = instrukt_outside::Gate::new(
            std::sync::Arc::new(move || now),
            std::sync::Arc::new(std::time::Instant::now),
            instrukt_outside::Report::log(),
        );
        let client = CiClient::new(
            &self.github.url(),
            REPOSITORY,
            self.token.clone(),
            &self.state,
            &self.project,
            &gate,
        )
        .with_candidate(self.sha.clone(), "main".to_owned());
        let CiRead::States {
            commits,
            candidate_requirements,
        } = client.read(&[&self.sha], now)?
        else {
            return Err("GitHub asked for no pause".into());
        };
        Ok((
            commits[0].state,
            candidate_requirements.ok_or("the candidate was read")?,
        ))
    }

    /// What a wake that asks GitHub nothing establishes.
    fn cached(&self) -> TestResult<(CiState, CandidateRequirements)> {
        let cached = cached_candidate_checks(
            &self.state,
            &self.project,
            &self.github.url(),
            REPOSITORY,
            &self.sha,
            "main",
            None,
        )?
        .ok_or("the candidate was read before")?;
        Ok((cached.checks.state, cached.requirements))
    }
}

#[test]
fn a_status_of_the_app_the_requirement_names_satisfies_it() -> TestResult {
    let candidate = Candidate::new(StatusState::Success)?;
    candidate.require(Some(REPORTING_APP))?;

    let (state, requirements) = candidate.read()?;

    assert_eq!(state, CiState::Green);
    assert_eq!(requirements?, CandidateRequirements::Satisfied);
    Ok(())
}

#[test]
fn a_status_of_another_app_than_the_requirement_names_leaves_it_open() -> TestResult {
    let candidate = Candidate::new(StatusState::Success)?;
    candidate.require(Some(99))?;

    let (state, requirements) = candidate.read()?;

    assert_eq!(state, CiState::Green);
    assert_eq!(requirements?, CandidateRequirements::Unsatisfied);
    Ok(())
}

#[test]
fn a_policy_that_can_no_longer_be_read_withdraws_the_one_read_before() -> TestResult {
    let candidate = Candidate::new(StatusState::Pending)?;
    candidate.require(None)?;
    candidate.read()?.1?;

    // The check passes while the rules it would satisfy cannot be read.
    candidate.report(StatusState::Success)?;
    candidate.answer(
        BRANCH_RULES,
        500,
        json!({"message": "Internal Server Error"}),
    )?;
    let (state, requirements) = candidate.read()?;
    assert_eq!(state, CiState::Green);
    assert!(requirements.is_err());

    assert_eq!(
        candidate.cached()?,
        (CiState::Green, CandidateRequirements::Unavailable)
    );
    Ok(())
}

#[test]
fn an_unchanged_policy_is_revalidated_and_still_applies() -> TestResult {
    let candidate = Candidate::new(StatusState::Pending)?;
    let required = json!({
        "name": "main",
        "protected": true,
        "protection": {"enabled": true, "required_status_checks": {
            "enforcement_level": "everyone",
            "contexts": ["ci/required"],
            "checks": [{"context": "ci/required", "app_id": null}],
        }}
    });
    candidate.answer(BRANCH_POLICY, 200, required.clone())?;
    candidate.read()?.1?;

    candidate.report(StatusState::Success)?;
    candidate.answer(BRANCH_POLICY, 200, required)?;
    candidate.github.clear_requests()?;
    let (state, requirements) = candidate.read()?;

    let policy: Vec<u16> = candidate
        .github
        .requests()?
        .iter()
        .filter(|request| request.path.ends_with("branches/main"))
        .map(|request| request.status)
        .collect();
    assert_eq!(policy, [304, 304], "both views are asked conditionally");
    assert_eq!(state, CiState::Green);
    assert_eq!(requirements?, CandidateRequirements::Unsatisfied);
    Ok(())
}
