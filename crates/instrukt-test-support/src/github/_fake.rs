//! The fake's control surface: starting it, seeding GitHub's state,
//! stopping and resuming its address, and inspecting what it received.

use std::collections::BTreeMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use serde_json::{Value, json};

use super::_apps::{auth_time, configure_apps_at};
use super::_front::{Front, Reach, accept, lock_front, serve_requests};
use super::_model::{
    Canned, PausedRequest, Pull, Release, ReleaseAssetData, Repo, State, Status, Token,
    default_installation_permissions,
};

use super::{
    CannedResponse, CheckRun, FixtureError, IssueSeed, IssueView, PullSeed, RecordedRequest,
    ReleaseSeed, RequestPause, Result, StatusState, failure,
};

/// The running fake. Dropping it stops the server and releases its
/// address. A failure inside the fake is recorded with its operation and
/// cause: a socket operation of one of the fake's threads that failed, a
/// relay or request-copy thread that could not be started, a panic in one
/// of the fake's threads, or a drop that could not end the accept thread
/// and so leaves the address held. Dropping the fake then fails the test,
/// or, when the test is already failing, adds the report to its output.
/// A socket `resume` opens itself is not recorded: when it fails, `resume`
/// fails the test at once with the operation and cause.
pub struct FakeGitHub {
    state: Arc<Mutex<State>>,
    addr: SocketAddr,
    /// The listener on `addr`, held from `start` to drop.
    listener: Arc<TcpListener>,
    front: Arc<Mutex<Front>>,
    accepting: Option<JoinHandle<()>>,
    server: Arc<tiny_http::Server>,
    serving: Option<JoinHandle<()>>,
    auth_clock: tempfile::TempDir,
    report: fn(FixtureError),
}

impl FakeGitHub {
    /// Starts the fake on 127.0.0.1 with an ephemeral port.
    pub fn start(report: fn(FixtureError)) -> Result<Self> {
        let listener =
            Arc::new(TcpListener::bind("127.0.0.1:0").map_err(failure("bind public listener"))?);
        let addr = listener
            .local_addr()
            .map_err(failure("inspect public listener"))?;
        let server =
            Arc::new(tiny_http::Server::http("127.0.0.1:0").map_err(failure("start HTTP server"))?);
        let backend = server
            .server_addr()
            .to_ip()
            .ok_or(FixtureError::Invalid("HTTP server has no IP address"))?;
        let auth_clock = instrukt_core::fsx::temp_dir(&tempfile::Builder::new())
            .map_err(failure("create clock directory"))?;
        let clock_file = auth_clock.path().join("clock");
        instrukt_core::fsx::write(&clock_file, "system").map_err(failure("initialize clock"))?;
        let state = Arc::new(Mutex::new(State::new(format!("http://{addr}"), clock_file)));
        let front = Arc::new(Mutex::new(Front {
            reach: Reach::Answering,
            next_connection: 0,
            relayed: BTreeMap::new(),
            failures: Vec::new(),
        }));
        let serving = serve_requests(Arc::clone(&server), Arc::clone(&front), Arc::clone(&state))
            .map_err(failure("start request worker"))?;
        let mut fake = Self {
            report,
            state,
            addr,
            listener,
            front,
            accepting: None,
            server,
            serving: Some(serving),
            auth_clock,
        };
        fake.accepting = Some(
            accept(Arc::clone(&fake.listener), backend, Arc::clone(&fake.front))
                .map_err(failure("start accept worker"))?,
        );
        Ok(fake)
    }

    /// The API address to configure as `github.api_url`.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Configure this server as the API for an isolated test home.
    pub fn configure_at(
        &self,
        user_home: &std::path::Path,
        instrukt_home: &std::path::Path,
    ) -> Result<()> {
        instrukt_core::fsx::create_dir_all(instrukt_home).map_err(failure("create test home"))?;
        configure_apps_at(
            user_home,
            instrukt_home,
            &self.url(),
            &self.auth_clock.path().join("clock"),
        )
    }

    /// Stops answering. When this returns, every connection the fake was
    /// relaying is closed, whatever exchange it was in: bytes of a response
    /// already sent stay with the client and the rest never come. A request
    /// the fake had already taken up has finished its model work; no later
    /// request reaches the fake's state or its request record. A connection
    /// made from now on ends before any byte of a response. The address
    /// stays the fake's.
    pub fn stop(&mut self) -> Result<()> {
        {
            let mut front = lock_front(&self.front);
            // An address no thread accepts on stays so; `resume` says why.
            if !matches!(front.reach, Reach::Unattended) {
                front.reach = Reach::Stopped;
            }
            front.close_relayed();
        }
        // A request admitted before the switch does its model work under
        // the state lock; taking that lock once lets it finish before this
        // returns, and every later request finds its connection closed.
        drop(self.lock()?);
        Ok(())
    }

    /// Answers again on the same address, with the state it had. A
    /// connection made while the fake was stopped stays unanswered even when
    /// it is accepted only now; from the moment this returns, every new
    /// connection is answered. When no thread accepts on the address any
    /// more, whether before this call or while it waits, it fails the test
    /// with the failure that ended accepting.
    pub fn resume(&mut self) -> Result<()> {
        let (resumed, answering) = mpsc::channel();
        let marker = {
            let mut front = lock_front(&self.front);
            if matches!(front.reach, Reach::Unattended) {
                drop(front);
                return Err(self.cannot_resume());
            }
            if !matches!(front.reach, Reach::Stopped) {
                return Ok(());
            }
            // Made under the lock, so the accept thread can only classify
            // this connection once it knows it is the marker.
            let marker = TcpStream::connect(self.addr).map_err(failure("connect resume marker"))?;
            let from = marker
                .local_addr()
                .map_err(failure("inspect resume marker"))?;
            front.reach = Reach::Resuming {
                marker: from,
                resumed,
            };
            marker
        };
        // The accept thread tells this wait once it takes the marker. If
        // accepting ends first, by any route, the thread replaces this reach
        // and so drops `resumed`, which ends the wait.
        if answering.recv().is_err() {
            return Err(self.cannot_resume());
        }
        drop(marker);
        Ok(())
    }

    /// Fails a `resume` no thread can answer, with the recorded failure
    /// that ended accepting.
    fn cannot_resume(&self) -> FixtureError {
        let failures = lock_front(&self.front).failures.join("\n");
        FixtureError::Transport(format!("stopped accepting before resume:\n{failures}"))
    }

    // --- seeding -----------------------------------------------------

    /// Adds the repository `owner/name` with default branch `main`.
    /// Requests for an unknown repository answer `404`.
    pub fn add_repo(&self, full_name: &str) -> Result<&Self> {
        let mut state = self.lock()?;
        let id = state.next_id();
        let (owner, name) = full_name
            .split_once('/')
            .ok_or(FixtureError::Invalid("add_repo: missing or invalid seed"))?;
        state
            .repos
            .insert(full_name.to_owned(), Repo::new(id, owner, name));
        Ok(self)
    }

    /// Makes the repository `owner/name` public.
    pub fn set_repo_public(&self, full_name: &str) -> Result<&Self> {
        self.lock()?
            .repos
            .get_mut(full_name)
            .ok_or_else(|| FixtureError::MissingRepo(full_name.to_owned()))?
            .public = true;
        Ok(self)
    }

    /// Configures the native issue types accepted by `repo`. Unconfigured
    /// repositories support none so existing label-fallback coverage stays live.
    pub fn set_issue_types(&self, repo: &str, types: &[&str]) -> Result<&Self> {
        self.lock()?.repo(repo)?.supported_issue_types =
            types.iter().map(|name| (*name).to_owned()).collect();
        Ok(self)
    }

    /// Controls whether an unsupported `type` PATCH returns `422` (`true`) or
    /// is silently ignored with `200` (`false`, default).
    pub fn set_refuse_unsupported_issue_types(&self, repo: &str, refuse: bool) -> Result<&Self> {
        self.lock()?.repo(repo)?.refuse_unsupported_issue_types = refuse;
        Ok(self)
    }

    /// Sets or clears an issue's native type out of band, moving `updated_at`
    /// and its `ETag`.
    pub fn set_issue_type(&self, repo: &str, number: u64, issue_type: Option<&str>) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let issue = state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid("set_issue_type: missing issue"))?;
        issue.issue_type = issue_type.map(str::to_owned);
        issue.updated_at = now;
        Ok(())
    }

    /// Seeds a `blocked_by` relationship out of band (e.g. an unowned manual blocker).
    pub fn seed_blocked_by(&self, repo: &str, dependent: u64, blocker: u64) -> Result<()> {
        let mut state = self.lock()?;
        let r = state.repo(repo)?;
        if !r.issues.contains_key(&blocker) {
            return Err(FixtureError::Invalid("seed_blocked_by: missing blocker"));
        }
        let issue = r
            .issues
            .get_mut(&dependent)
            .ok_or(FixtureError::Invalid("seed_blocked_by: missing dependent"))?;
        if !issue.blocked_by.contains(&blocker) {
            issue.blocked_by.push(blocker);
        }
        Ok(())
    }

    /// The login the client's own writes are attributed to.
    pub fn set_login(&self, login: &str) -> Result<&Self> {
        self.lock()?.login = login.to_owned();
        Ok(self)
    }

    /// Seeds an issue as another writer would; returns its number.
    pub fn seed_issue(&self, repo: &str, seed: IssueSeed) -> Result<u64> {
        let mut state = self.lock()?;
        let login = seed.login.clone().unwrap_or_else(|| state.login.clone());
        let number = state.create_issue(repo, &seed.title, &seed.body, &seed.labels, &login)?;
        if seed.closed {
            let now = state.now();
            let issue = state
                .repo(repo)?
                .issues
                .get_mut(&number)
                .ok_or(FixtureError::Invalid("seed_issue: missing or invalid seed"))?;
            issue.state = "closed".into();
            issue.state_reason = Some("completed".into());
            issue.closed_at = Some(now);
        }
        Ok(number)
    }

    /// Seeds a pull request in the repository's shared issue-number space.
    pub fn seed_pull_request(&self, repo: &str, seed: IssueSeed) -> Result<u64> {
        let number = self.seed_issue(repo, seed)?;
        self.lock()?
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid(
                "seed_pull_request: missing or invalid seed",
            ))?
            .pull = Some(Pull::new(format!("pull-{number}"), "main".into()));
        Ok(number)
    }

    /// Opens a pull request as `seed` describes; returns its number. Its
    /// head commit is this repository's branch `seed.head`.
    pub fn seed_pull(&self, repo: &str, seed: PullSeed) -> Result<u64> {
        let number = self.seed_issue(
            repo,
            IssueSeed {
                title: seed.title,
                login: seed.login,
                ..IssueSeed::default()
            },
        )?;
        let mut pull = Pull::new(seed.head, seed.base);
        pull.draft = seed.draft;
        pull.fork = seed.fork;
        if let Some(association) = seed.association {
            pull.association = association;
        }
        self.lock()?
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid("seed_pull: missing or invalid seed"))?
            .pull = Some(pull);
        Ok(number)
    }

    /// Replaces the changed file entries returned by `GET /pulls/{number}/files`.
    pub fn set_pull_files(&self, repo: &str, number: u64, files: Vec<Value>) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let issue = state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid(
                "set_pull_files: missing or invalid seed",
            ))?;
        issue
            .pull
            .as_mut()
            .ok_or(FixtureError::Invalid(
                "set_pull_files: missing or invalid seed",
            ))?
            .files = files;
        issue.updated_at = now;
        Ok(())
    }

    /// Updates the body text of issue or pull request `number`.
    pub fn set_issue_body(&self, repo: &str, number: u64, body: &str) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let issue = state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid(
                "set_issue_body: missing or invalid seed",
            ))?;
        issue.body = body.to_owned();
        issue.updated_at = now;
        Ok(())
    }

    /// Marks pull request `number` a draft or ready for review.
    pub fn set_pull_draft(&self, repo: &str, number: u64, draft: bool) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let issue = state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid(
                "set_pull_draft: missing or invalid seed",
            ))?;
        issue
            .pull
            .as_mut()
            .ok_or(FixtureError::Invalid(
                "set_pull_draft: missing or invalid seed",
            ))?
            .draft = draft;
        issue.updated_at = now;
        Ok(())
    }

    /// Makes `login` show on GitHub as an account of `kind`
    /// (`Organization` or `User`).
    pub fn set_account(&self, login: &str, kind: &str) -> Result<&Self> {
        self.lock()?
            .accounts
            .insert(login.to_owned(), kind.to_owned());
        Ok(self)
    }

    /// Installs the project App on the organisation `org`, with the
    /// permissions its installation holds
    /// ([`Self::set_installation_permissions`]).
    pub fn install_on_org(&self, org: &str) -> Result<&Self> {
        self.lock()?.org_installations.insert(org.to_owned());
        Ok(self)
    }

    /// Initialises the bare remote of each repository created from now on
    /// as `<remotes>/<owner>/<name>.git`.
    pub fn serve_remotes(&self, remotes: &std::path::Path) -> Result<&Self> {
        self.lock()?.remotes = Some(remotes.to_path_buf());
        Ok(self)
    }

    /// The collaborators added to `repo`, each with the permission given.
    pub fn collaborators(&self, repo: &str) -> Result<Vec<(String, String)>> {
        Ok(self
            .lock()?
            .repos
            .get(repo)
            .map(|repo| repo.collaborators.clone().into_iter().collect())
            .unwrap_or_default())
    }

    /// Every answer from now on says that `remaining` of the allowance's 5000
    /// requests are left until `reset`, as GitHub says it on each answer.
    pub fn set_allowance(&self, remaining: u64, reset: jiff::Timestamp) -> Result<&Self> {
        self.lock()?.allowance = Some((remaining, reset.as_second()));
        Ok(self)
    }

    /// Hands an App the credential it was issued before while that one lives,
    /// where separate processes of a test stand for one runner service: the
    /// service keeps its credential, while GitHub issues each process its own.
    pub fn keep_tokens(&self) -> Result<&Self> {
        self.lock()?.keeps_tokens = true;
        Ok(self)
    }

    /// Whether GraphQL answers that issue `number` of `repo` does not exist,
    /// as it does where the App's sight of it ends.
    pub fn set_issue_unresolved(&self, repo: &str, number: u64, unresolved: bool) -> Result<()> {
        let mut guard = self.lock()?;
        let hidden = &mut guard.repo(repo)?.unresolved;
        if unresolved {
            hidden.insert(number);
        } else {
            hidden.remove(&number);
        }
        Ok(())
    }

    /// Whether `repo` is private; `None` for a repository the fake does not
    /// hold.
    pub fn is_private(&self, repo: &str) -> Result<Option<bool>> {
        Ok(self.lock()?.repos.get(repo).map(|repo| !repo.public))
    }

    /// The default branch of `repo`.
    pub fn default_branch(&self, repo: &str) -> Result<Option<String>> {
        Ok(self
            .lock()?
            .repos
            .get(repo)
            .map(|repo| repo.default_branch.clone()))
    }

    /// What App `app_id`'s installation may do, as GitHub answers it for
    /// the installation and for every credential requested from it.
    pub fn set_installation_permissions(&self, app_id: u64, permissions: Value) -> Result<&Self> {
        self.lock()?
            .installation_permissions
            .insert(app_id, permissions);
        Ok(self)
    }

    /// An installation token of App `app_id`, for a client under test whose
    /// own way to credentials is not what the test is about.
    pub fn issue_token(&self, app_id: u64) -> Result<String> {
        let mut guard = self.lock()?;
        let expires = auth_time(&guard.auth_clock)?
            .checked_add(jiff::SignedDuration::from_hours(1))
            .map_err(failure("calculate token expiry"))?;
        let token = format!("app-token-{app_id}-{}", guard.tokens.len() + 1);
        guard.tokens.insert(
            token.clone(),
            Token {
                app: app_id,
                expires,
                permissions: default_installation_permissions(),
                repositories: None,
            },
        );
        Ok(token)
    }

    /// Every status posted for `sha`, newest first.
    pub fn statuses(&self, repo: &str, sha: &str) -> Result<Vec<Value>> {
        Ok(self.lock()?.repo(repo)?.statuses_json(sha))
    }

    /// Changes an issue out of band, as another computer or a person on
    /// GitHub would: the issue's `updated_at` and `ETag` move.
    pub fn edit_issue(
        &self,
        repo: &str,
        number: u64,
        edit: impl FnOnce(&mut IssueView),
    ) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let issue = state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid("edit_issue: missing or invalid seed"))?;
        let mut view = IssueView {
            title: issue.title.clone(),
            body: issue.body.clone(),
            labels: issue.labels.clone(),
            closed: issue.state == "closed",
        };
        edit(&mut view);
        issue.title = view.title;
        issue.body = view.body;
        issue.labels = view.labels;
        let closed = issue.state == "closed";
        if view.closed != closed {
            issue.state = if view.closed { "closed" } else { "open" }.into();
            issue.closed_at = view.closed.then(|| now.clone());
        }
        issue.updated_at = now;
        Ok(())
    }

    /// Adds a comment by `login` (an approver, another computer, a
    /// stranger), whose relationship to the repository GitHub reports as
    /// `association` (`author_association`: `OWNER`, `MEMBER`,
    /// `COLLABORATOR`, `CONTRIBUTOR`, `NONE`, …); returns its id.
    pub fn seed_comment(
        &self,
        repo: &str,
        number: u64,
        login: &str,
        association: &str,
        body: &str,
    ) -> Result<u64> {
        self.lock()?
            .create_comment(repo, number, login, association, body)
            .ok_or(FixtureError::Invalid(
                "seed_comment: missing or invalid seed",
            ))
    }

    /// Adds an event to issue `number`, after its existing ones; returns
    /// its id. `event` is GitHub's issue event without its `id`.
    pub fn seed_event(&self, repo: &str, number: u64, mut event: Value) -> Result<u64> {
        let mut state = self.lock()?;
        let id = state.next_id();
        event
            .as_object_mut()
            .ok_or(FixtureError::Invalid("expected issue event object"))?
            .insert("id".into(), id.into());
        state
            .repo(repo)?
            .issues
            .get_mut(&number)
            .ok_or(FixtureError::Invalid("seed_event: missing or invalid seed"))?
            .events
            .push(event);
        Ok(id)
    }

    /// Changes a comment's body out of band.
    pub fn edit_comment(&self, repo: &str, id: u64, body: &str) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let comment = state
            .repo(repo)?
            .comments
            .get_mut(&id)
            .ok_or(FixtureError::Invalid(
                "edit_comment: missing or invalid seed",
            ))?;
        comment.body = body.to_owned();
        comment.updated_at = now;
        Ok(())
    }

    /// Changes a comment's body out of band and records `editor` (`None` for a
    /// deleted/null editor) in GraphQL `userContentEdits`.
    pub fn edit_comment_as(
        &self,
        repo: &str,
        id: u64,
        editor: Option<&str>,
        body: &str,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let r = state.repo(repo)?;
        let comment = r.comments.get_mut(&id).ok_or(FixtureError::Invalid(
            "edit_comment_as: missing or invalid seed",
        ))?;
        comment.body = body.to_owned();
        comment.updated_at = now;
        r.comment_edits
            .entry(format!("IC_{id}"))
            .or_default()
            .push(editor.map(str::to_owned));
        Ok(())
    }

    /// Deletes an issue or PR conversation comment out of band.
    pub fn delete_comment(&self, repo: &str, id: u64) -> Result<()> {
        self.lock()?.repo(repo)?.comments.remove(&id);
        Ok(())
    }

    /// Deletes an issue artifact out of band.
    pub fn delete_artifact(&self, repo: &str, issue: u64, number: u64) -> Result<()> {
        if let Some(item) = self.lock()?.repo(repo)?.issues.get_mut(&issue) {
            item.artifacts.remove(&number);
        }
        Ok(())
    }

    /// Seeds an issue artifact with `versions` (oldest first) out of band,
    /// returning its assigned artifact number.
    pub fn seed_artifact(
        &self,
        repo: &str,
        issue: u64,
        kind: &str,
        name: &str,
        versions: &[&str],
    ) -> Result<u64> {
        let mut state = self.lock()?;
        let login = state.login.clone();
        state
            .create_artifact(repo, issue, &login, kind, name, versions)?
            .ok_or(FixtureError::Invalid("missing issue"))
    }

    /// Sets explicit repository permission (`admin`, `write`, `read`, `none`)
    /// returned by `GET /collaborators/{login}/permission`.
    pub fn set_collaborator_permission(
        &self,
        repo: &str,
        login: &str,
        permission: &str,
    ) -> Result<&Self> {
        self.lock()?
            .repo(repo)?
            .permissions
            .insert(login.to_owned(), permission.to_owned());
        Ok(self)
    }

    /// Seeds a pull-request inline review comment (top-level or reply) and
    /// returns its id.
    pub fn seed_pull_comment(
        &self,
        repo: &str,
        pr: u64,
        login: &str,
        association: &str,
        body: &str,
        in_reply_to_id: Option<u64>,
    ) -> Result<u64> {
        self.lock()?
            .create_pull_comment(repo, pr, login, association, body, in_reply_to_id)
            .ok_or(FixtureError::Invalid(
                "seed_pull_comment: missing or invalid seed",
            ))
    }

    /// Seeds a native pull-request review out of band and returns its id.
    pub fn seed_review(
        &self,
        repo: &str,
        pr: u64,
        login: &str,
        review_state: &str,
        body: &str,
    ) -> Result<u64> {
        let mut state = self.lock()?;
        let id = state.next_id();
        let now = state.now();
        let base = state.base.clone();
        let mut user = super::_model::actor(login);
        if let Some(kind) = state.accounts.get(login) {
            user["type"] = kind.as_str().into();
        }
        let commit_id = state
            .repos
            .get(repo)
            .and_then(|r| {
                r.issues
                    .get(&pr)
                    .and_then(|i| i.pull.as_ref())
                    .map(|p| r.branch_head(&p.head))
            })
            .unwrap_or_default();
        let review = json!({
            "id": id,
            "node_id": format!("PRR_{id}"),
            "user": user,
            "body": body,
            "state": review_state,
            "commit_id": commit_id,
            "submitted_at": now,
            "html_url": format!("https://github.test/{repo}/pull/{pr}#pullrequestreview-{id}"),
            "pull_request_url": format!("{base}/repos/{repo}/pulls/{pr}"),
        });
        state
            .repo(repo)?
            .issues
            .get_mut(&pr)
            .ok_or(FixtureError::Invalid(
                "seed_review: missing or invalid seed",
            ))?
            .pull
            .as_mut()
            .ok_or(FixtureError::Invalid(
                "seed_review: missing or invalid seed",
            ))?
            .reviews
            .push(review);
        Ok(id)
    }

    /// Edits a native pull-request review body, advances GraphQL
    /// `PullRequestReview.updatedAt`, and records `editor` in GraphQL
    /// `userContentEdits` without advancing REST `submitted_at` (matching GitHub).
    pub fn edit_review(
        &self,
        repo: &str,
        pr: u64,
        review_id: u64,
        editor: Option<&str>,
        body: &str,
    ) -> Result<()> {
        let mut state = self.lock()?;
        let now = state.now();
        let r = state.repo(repo)?;
        let review = r
            .issues
            .get_mut(&pr)
            .ok_or(FixtureError::Invalid(
                "edit_review: missing or invalid seed",
            ))?
            .pull
            .as_mut()
            .ok_or(FixtureError::Invalid(
                "edit_review: missing or invalid seed",
            ))?
            .reviews
            .iter_mut()
            .find(|rev| rev["id"].as_u64() == Some(review_id))
            .ok_or(FixtureError::Invalid(
                "edit_review: missing or invalid seed",
            ))?;
        review["body"] = body.into();
        r.review_updated_at.insert(review_id, now);
        r.comment_edits
            .entry(format!("PRR_{review_id}"))
            .or_default()
            .push(editor.map(str::to_owned));
        Ok(())
    }

    /// Inline review comments on pull request `pr`, oldest first.
    pub fn pull_comments(&self, repo: &str, pr: u64) -> Result<Vec<Value>> {
        let mut state = self.lock()?;
        let base = state.base.clone();
        let r = state.repo(repo)?;
        Ok(r.pull_comments
            .values()
            .filter(|c| c.pull == pr)
            .map(|c| c.json(&base, repo))
            .collect())
    }

    /// Serves the branches of `repo` from the bare repository at `source`:
    /// what is pushed there is on GitHub.
    pub fn serve_branches_from(&self, repo: &str, source: &std::path::Path) -> Result<&Self> {
        self.lock()?.repo(repo)?.branch_source = Some(source.to_owned());
        Ok(self)
    }

    /// Puts branch `name` at `sha` on the fake.
    pub fn set_branch(&self, repo: &str, name: &str, sha: &str) -> Result<&Self> {
        self.lock()?
            .repo(repo)?
            .branches
            .insert(name.to_owned(), sha.to_owned());
        Ok(self)
    }

    /// Records a commit status for `sha` under `context`, posted by the
    /// fake's own login.
    pub fn set_status(
        &self,
        repo: &str,
        sha: &str,
        context: &str,
        state: StatusState,
    ) -> Result<&Self> {
        let mut guard = self.lock()?;
        let id = guard.next_id();
        let now = guard.now();
        let creator = guard.login.clone();
        guard
            .repo(repo)?
            .post_status(
                sha,
                Status {
                    id,
                    context: context.to_owned(),
                    state,
                    description: None,
                    target_url: None,
                    creator,
                    updated_at: now,
                },
            )
            .map_err(FixtureError::Transport)?;
        Ok(self)
    }

    /// Posts an `instrukt/review` commit status with explicit `creator`,
    /// `description`, and optional `target_url` (to simulate external drift).
    pub fn set_review_status_with_creator(
        &self,
        repo: &str,
        sha: &str,
        state: StatusState,
        creator: &str,
        description: &str,
        target_url: Option<&str>,
    ) -> Result<&Self> {
        let mut guard = self.lock()?;
        let id = guard.next_id();
        let now = guard.now();
        guard
            .repo(repo)?
            .post_status(
                sha,
                Status {
                    id,
                    context: "instrukt/review".to_owned(),
                    state,
                    description: Some(description.to_owned()),
                    target_url: target_url.map(str::to_owned),
                    creator: creator.to_owned(),
                    updated_at: now,
                },
            )
            .map_err(FixtureError::Transport)?;
        Ok(self)
    }

    /// Records (or replaces) the check run `name` for `sha`.
    pub fn set_check_run(&self, repo: &str, sha: &str, name: &str, run: CheckRun) -> Result<&Self> {
        let mut guard = self.lock()?;
        let id = guard.next_id();
        let runs = guard
            .repo(repo)?
            .check_runs
            .entry(sha.to_owned())
            .or_default();
        runs.retain(|(existing, _, _)| existing != name);
        runs.push((name.to_owned(), id, run));
        Ok(self)
    }

    /// Seeds (or replaces) a repository webhook on `repo`.
    pub fn seed_webhook(&self, repo: &str, hook: super::WebhookSeed) -> Result<&Self> {
        let mut guard = self.lock()?;
        guard.repo(repo)?.hooks.insert(
            hook.id,
            super::_model::RepoWebhook {
                id: hook.id,
                active: hook.active,
                url: hook.url,
                events: hook.events,
                deliveries: Vec::new(),
                redelivery_status: 202,
                redelivered_ids: Vec::new(),
            },
        );
        Ok(self)
    }

    /// Removes a seeded repository webhook from `repo`.
    pub fn remove_webhook(&self, repo: &str, hook_id: u64) -> Result<&Self> {
        let mut guard = self.lock()?;
        guard.repo(repo)?.hooks.remove(&hook_id);
        Ok(self)
    }

    /// Replaces the newest-first deliveries list on `repo`'s `hook_id`.
    pub fn set_webhook_deliveries(
        &self,
        repo: &str,
        hook_id: u64,
        deliveries: Vec<super::WebhookDeliverySeed>,
    ) -> Result<&Self> {
        let mut guard = self.lock()?;
        let max_id = deliveries.iter().map(|d| d.id).max().unwrap_or(0);
        let hook = guard
            .repo(repo)?
            .hooks
            .get_mut(&hook_id)
            .ok_or(FixtureError::Invalid("missing seeded webhook"))?;
        hook.deliveries = deliveries;
        guard.bump_ids(max_id);
        Ok(self)
    }

    /// Sets the HTTP status recorded when `POST .../attempts` redelivers a
    /// delivery on `repo`'s `hook_id` (default `202`).
    pub fn set_webhook_redelivery_status(
        &self,
        repo: &str,
        hook_id: u64,
        status: u16,
    ) -> Result<&Self> {
        let mut guard = self.lock()?;
        let hook = guard
            .repo(repo)?
            .hooks
            .get_mut(&hook_id)
            .ok_or(FixtureError::Invalid("missing seeded webhook"))?;
        hook.redelivery_status = status;
        Ok(self)
    }

    /// Returns the delivery IDs requested for redelivery on `repo`'s `hook_id`.
    pub fn redelivered_webhook_ids(&self, repo: &str, hook_id: u64) -> Result<Vec<u64>> {
        let mut guard = self.lock()?;
        let hook = guard
            .repo(repo)?
            .hooks
            .get(&hook_id)
            .ok_or(FixtureError::Invalid("missing seeded webhook"))?;
        Ok(hook.redelivered_ids.clone())
    }

    /// Answers the next request with `method` whose path ends with
    /// `path_suffix` with `response` instead of serving it.
    pub fn respond_once(
        &self,
        method: &str,
        path_suffix: &str,
        response: CannedResponse,
    ) -> Result<()> {
        self.lock()?.canned.push_back(Canned {
            method: method.to_owned(),
            path_suffix: path_suffix.to_owned(),
            response: Some(response),
            apply_first: false,
        });
        Ok(())
    }

    /// Serves the next matching request through the normal route so GitHub
    /// accepts and persists the mutation, then answers the caller with
    /// `response` (staging an unknown-outcome failure such as a 502 after
    /// accept).
    pub fn accept_then_respond_once(
        &self,
        method: &str,
        path_suffix: &str,
        response: CannedResponse,
    ) -> Result<()> {
        self.lock()?.canned.push_back(Canned {
            method: method.to_owned(),
            path_suffix: path_suffix.to_owned(),
            response: Some(response),
            apply_first: true,
        });
        Ok(())
    }

    /// Serves the next matching request through the normal route so GitHub
    /// accepts and persists the mutation, then closes the TCP connection
    /// without writing any HTTP response bytes (staging a real post-send EOF).
    pub fn accept_then_drop_once(&self, method: &str, path_suffix: &str) -> Result<()> {
        self.lock()?.canned.push_back(Canned {
            method: method.to_owned(),
            path_suffix: path_suffix.to_owned(),
            response: None,
            apply_first: true,
        });
        Ok(())
    }

    /// Holds the next matching response at the network boundary, while
    /// every other request is still served. Dropping the returned guard lets
    /// the server answer, including during unwind.
    pub fn pause_once(&self, method: &str, path_suffix: &str) -> Result<RequestPause> {
        let (reached, received) = mpsc::channel();
        let (release, released) = mpsc::channel();
        self.lock()?.pauses.push_back(PausedRequest {
            method: method.to_owned(),
            path_suffix: path_suffix.to_owned(),
            reached,
            released,
        });
        Ok(RequestPause {
            reached: received,
            _release: release,
        })
    }

    /// Answers the next `count` requests of any kind as GitHub's primary
    /// rate limit does: `403` with `x-ratelimit-remaining: 0` and
    /// `x-ratelimit-reset: <reset_epoch_seconds>` (Unix seconds, as GitHub
    /// sends it).
    pub fn rate_limit_next(&self, count: usize, reset_epoch_seconds: u64) -> Result<()> {
        for _ in 0..count {
            self.respond_once(
                "",
                "",
                CannedResponse {
                    status: 403,
                    headers: vec![
                        ("x-ratelimit-limit".into(), "5000".into()),
                        ("x-ratelimit-remaining".into(), "0".into()),
                        ("x-ratelimit-reset".into(), reset_epoch_seconds.to_string()),
                    ],
                    body: json!({
                        "message": "API rate limit exceeded",
                        "documentation_url": "https://docs.github.com/rest/overview/rate-limits-for-the-rest-api"
                    }),
                },
            )?;
        }
        Ok(())
    }

    // --- inspection --------------------------------------------------

    /// Every request received so far, in order.
    pub fn requests(&self) -> Result<Vec<RecordedRequest>> {
        Ok(self.lock()?.requests.clone())
    }

    /// All exchanges at the exact method and path, ignoring query parameters.
    pub fn requests_to(&self, method: &str, path: &str) -> Result<Vec<RecordedRequest>> {
        Ok(self
            .lock()?
            .requests
            .iter()
            .filter(|r| r.method == method && r.path == path)
            .cloned()
            .collect())
    }

    /// Forgets the requests recorded so far.
    pub fn clear_requests(&self) -> Result<()> {
        self.lock()?.requests.clear();
        Ok(())
    }

    /// An issue (or pull request) as `GET /issues/{n}` shows it.
    pub fn issue(&self, repo: &str, number: u64) -> Result<Option<Value>> {
        let mut state = self.lock()?;
        let base = state.base.clone();
        let full = repo.to_owned();
        Ok(state
            .repos
            .get_mut(repo)
            .and_then(|r| r.issue_json(&base, &full, number)))
    }

    /// Every issue and pull request of `repo`, oldest first.
    pub fn issues(&self, repo: &str) -> Result<Vec<Value>> {
        let mut state = self.lock()?;
        let base = state.base.clone();
        let r = state.repo(repo)?;
        let numbers: Vec<u64> = r.issues.keys().copied().collect();
        Ok(numbers
            .into_iter()
            .filter_map(|n| r.issue_json(&base, repo, n))
            .collect())
    }

    /// The parent issue number recorded for `number`, if any.
    pub fn issue_parent(&self, repo: &str, number: u64) -> Result<Option<u64>> {
        Ok(self
            .lock()?
            .repo(repo)?
            .issues
            .get(&number)
            .and_then(|issue| issue.parent))
    }

    /// The child sub-issue numbers recorded under parent `number`.
    pub fn sub_issues(&self, repo: &str, number: u64) -> Result<Vec<u64>> {
        Ok(self
            .lock()?
            .repo(repo)?
            .issues
            .get(&number)
            .map(|issue| issue.sub_issues.clone())
            .unwrap_or_default())
    }

    /// The blocker issue numbers recorded on `number` (`blocked_by`).
    pub fn blocked_by(&self, repo: &str, number: u64) -> Result<Vec<u64>> {
        Ok(self
            .lock()?
            .repo(repo)?
            .issues
            .get(&number)
            .map(|issue| issue.blocked_by.clone())
            .unwrap_or_default())
    }

    /// The native issue type name recorded on `number`, if any.
    pub fn issue_type(&self, repo: &str, number: u64) -> Result<Option<String>> {
        Ok(self
            .lock()?
            .repo(repo)?
            .issues
            .get(&number)
            .and_then(|issue| issue.issue_type.clone()))
    }

    /// Every pull request of `repo` as `GET /pulls/{n}` shows it, oldest
    /// first.
    pub fn pulls(&self, repo: &str) -> Result<Vec<Value>> {
        let mut state = self.lock()?;
        let base = state.base.clone();
        let r = state.repo(repo)?;
        let numbers: Vec<u64> = r.issues.keys().copied().collect();
        Ok(numbers
            .into_iter()
            .filter_map(|n| r.pull_json(&base, repo, n))
            .collect())
    }

    /// An issue's comments, oldest first.
    pub fn comments(&self, repo: &str, number: u64) -> Result<Vec<Value>> {
        let mut state = self.lock()?;
        let base = state.base.clone();
        let r = state.repo(repo)?;
        Ok(r.comments
            .values()
            .filter(|c| c.issue == number)
            .map(|c| c.json(&base, repo))
            .collect())
    }

    /// An issue's artifacts with every version, as `GET
    /// /issues/{n}/artifacts/{a}` shows each.
    pub fn artifacts(&self, repo: &str, number: u64) -> Result<Vec<Value>> {
        let mut state = self.lock()?;
        let r = state.repo(repo)?;
        Ok(r.issues
            .get(&number)
            .map(|issue| {
                issue
                    .artifacts
                    .values()
                    .map(|a| json!({"artifact": a.json(repo, number), "versions": a.versions_json()}))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn reviews(&self, repo: &str, number: u64) -> Result<Vec<Value>> {
        Ok(self
            .lock()?
            .repo(repo)?
            .issues
            .get(&number)
            .ok_or(FixtureError::Invalid("missing issue"))?
            .pull
            .as_ref()
            .ok_or(FixtureError::Invalid("reviews: missing or invalid seed"))?
            .reviews
            .clone())
    }

    /// Seeds or replaces a release under `repo` (creating `repo` if absent).
    pub fn set_release(&self, repo: &str, seed: ReleaseSeed) -> Result<()> {
        let mut state = self.lock()?;
        if !state.repos.contains_key(repo) {
            let id = state.next_id();
            let (owner, name) = repo.split_once('/').ok_or(FixtureError::Invalid(
                "set_release: missing or invalid seed",
            ))?;
            state
                .repos
                .insert(repo.to_owned(), Repo::new(id, owner, name));
        }
        let default_ts = state.now();
        let html_url = format!("https://github.com/{repo}/releases/tag/{}", seed.tag_name);
        let assets = seed
            .assets
            .into_iter()
            .map(|asset| ReleaseAssetData {
                name: asset.name,
                bytes: asset.bytes,
                content_type: asset.content_type,
                updated_at: asset.updated_at.unwrap_or_else(|| default_ts.clone()),
            })
            .collect();
        state.repo(repo)?.releases.insert(
            seed.tag_name.clone(),
            Release {
                tag_name: seed.tag_name,
                draft: seed.draft,
                prerelease: seed.prerelease,
                html_url,
                assets,
            },
        );
        Ok(())
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| FixtureError::Invalid("state lock poisoned"))
    }
}

impl Drop for FakeGitHub {
    fn drop(&mut self) {
        {
            let mut front = lock_front(&self.front);
            front.reach = Reach::Ending;
            front.close_relayed();
        }
        if let Some(accepting) = self.accepting.take() {
            // A blocking accept ends only on a connection, which then meets
            // `Ending`. An accept thread that already ended needs none.
            let woken = if accepting.is_finished() {
                Ok(None)
            } else {
                TcpStream::connect(self.addr).map(Some)
            };
            match woken {
                // The thread records its own panic.
                Ok(_wake) => {
                    let _ended = accepting.join();
                }
                // Joining a thread nothing can wake would wait for a client
                // that may never come. The thread is left blocked, holding
                // the address until the test process exits, and the test
                // fails below.
                Err(cause) => {
                    lock_front(&self.front).fail("wake the accept thread to end it", &cause)
                }
            }
        }
        self.server.unblock();
        if let Some(serving) = self.serving.take() {
            // The thread records its own panic.
            let _ended = serving.join();
        }
        let failures = std::mem::take(&mut lock_front(&self.front).failures);
        if failures.is_empty() {
            return;
        }
        (self.report)(FixtureError::Transport(failures.join("\n")));
    }
}
