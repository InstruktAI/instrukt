//! GitHub's state as the fake holds it: repositories, issues, pull
//! requests, comments, labels, statuses, check runs and artifacts, each
//! with the JSON GitHub's REST API shows for it.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::mpsc::{Receiver, Sender};

use serde_json::{Value, json};

use super::_projects::Project;
use super::{CannedResponse, CheckRun, FixtureError, RecordedRequest, StatusState};

/// The login the fake attributes the client's own writes to.
const DEFAULT_LOGIN: &str = "instrukt-test";

/// The `author_association` GitHub reports for the client's own comments:
/// the token's user has write access to the repository.
pub(super) const CLIENT_ASSOCIATION: &str = "COLLABORATOR";

/// The longest commit-status description GitHub accepts.
const STATUS_DESCRIPTION_LIMIT: usize = 140;

/// The longest review body GitHub accepts.
pub(super) const REVIEW_BODY_LIMIT: usize = 65_536;

/// What an installation of each App may do on a repository unless a test set
/// otherwise.
pub(super) fn default_installation_permissions() -> Value {
    json!({"issues":"write","contents":"write","pull_requests":"write","checks":"read","statuses":"read","metadata":"read","organization_projects":"write","repository_hooks":"write"})
}

/// An installation token as GitHub issued it.
pub(super) struct Token {
    pub(super) app: u64,
    pub(super) expires: jiff::Timestamp,
    pub(super) permissions: Value,
    /// The repositories it is limited to, by name; `None` for all of the
    /// installation's.
    pub(super) repositories: Option<Vec<String>>,
}

impl Token {
    /// Whether the token reaches repository `full_name` at all.
    pub(super) fn reaches(&self, full_name: &str) -> bool {
        let repository_permission = self.permissions.as_object().is_some_and(|permissions| {
            permissions
                .keys()
                .any(|name| name != "organization_projects" && name != "members")
        });
        repository_permission
            && self.repositories.as_ref().is_none_or(|names| {
                names
                    .iter()
                    .any(|name| full_name.rsplit('/').next() == Some(name))
            })
    }
}

pub(super) struct Canned {
    pub(super) method: String,
    pub(super) path_suffix: String,
    pub(super) response: Option<CannedResponse>,
    pub(super) apply_first: bool,
}

pub(super) struct PausedRequest {
    pub(super) method: String,
    pub(super) path_suffix: String,
    pub(super) reached: Sender<()>,
    pub(super) released: Receiver<()>,
}

pub(super) struct State {
    pub(super) base: String,
    pub(super) login: String,
    ids: u64,
    clock: u64,
    pub(super) repos: BTreeMap<String, Repo>,
    pub(super) requests: Vec<RecordedRequest>,
    pub(super) canned: VecDeque<Canned>,
    pub(super) pauses: VecDeque<PausedRequest>,
    /// GitHub projects (Projects v2), served through `/graphql`.
    pub(super) projects: Vec<Project>,
    pub(super) project_discovery_available: bool,
    /// Whether GitHub refuses this viewer's project visibility changes.
    pub(super) project_visibility_refused: bool,
    pub(super) auth_clock: std::path::PathBuf,
    pub(super) tokens: BTreeMap<String, Token>,
    pub(super) active_token: Option<String>,
    /// Whether an App asking again for a credential that still lives gets it.
    pub(super) keeps_tokens: bool,
    /// What every answer says of the allowance: how much remains of 5000 and
    /// the Unix second it is whole again. Untold, 4999 remain and no moment
    /// is named.
    pub(super) allowance: Option<(u64, i64)>,
    /// Each App's installation permissions a test set, by App id.
    pub(super) installation_permissions: BTreeMap<u64, Value>,
    /// The account type GitHub shows for a login a test named
    /// (`Organization`, `User`); any other login shows as a user, or a bot
    /// for a `[bot]` login.
    pub(super) accounts: BTreeMap<String, String>,
    /// The organisations the project App is installed on.
    pub(super) org_installations: std::collections::BTreeSet<String>,
    /// Where a created repository's bare remote is initialised, as
    /// `<remotes>/<owner>/<name>.git`.
    pub(super) remotes: Option<std::path::PathBuf>,
}

impl State {
    pub(super) fn new(base: String, auth_clock: std::path::PathBuf) -> Self {
        Self {
            base,
            login: DEFAULT_LOGIN.to_owned(),
            ids: 1000,
            clock: 0,
            repos: BTreeMap::new(),
            requests: Vec::new(),
            canned: VecDeque::new(),
            pauses: VecDeque::new(),
            projects: Vec::new(),
            project_discovery_available: true,
            project_visibility_refused: false,
            auth_clock,
            tokens: BTreeMap::new(),
            active_token: None,
            keeps_tokens: false,
            allowance: None,
            installation_permissions: BTreeMap::new(),
            accounts: BTreeMap::new(),
            org_installations: std::collections::BTreeSet::new(),
            remotes: None,
        }
    }

    /// The installation token the request being answered came with.
    pub(super) fn active_token(&self) -> Option<&Token> {
        self.tokens.get(self.active_token.as_deref()?)
    }

    /// Whether GitHub knows an issue by node id `content` for this request's
    /// token: a private one only when the token may read that repository's
    /// issues.
    pub(super) fn resolves_issue(&self, content: &str) -> bool {
        let Some((name, repo)) = self.repos.iter().find(|(_, repo)| {
            repo.issues
                .values()
                .any(|issue| content == format!("I_{}", issue.id))
        }) else {
            return false;
        };
        if repo.unresolved.iter().any(|number| {
            repo.issues
                .get(number)
                .is_some_and(|issue| content == format!("I_{}", issue.id))
        }) {
            return false;
        }
        repo.public
            || self
                .active_token()
                .is_none_or(|token| token.reaches(name) && !token.permissions["issues"].is_null())
    }

    /// The permissions App `id`'s installation holds.
    pub(super) fn installation_permissions(&self, id: u64) -> Value {
        self.installation_permissions
            .get(&id)
            .cloned()
            .unwrap_or_else(default_installation_permissions)
    }

    pub(super) fn next_id(&mut self) -> u64 {
        self.ids += 1;
        self.ids
    }

    pub(super) fn bump_ids(&mut self, min_id: u64) {
        if self.ids < min_id {
            self.ids = min_id;
        }
    }

    /// A strictly increasing timestamp, one second per call.
    pub(super) fn now(&mut self) -> String {
        self.clock += 1;
        let secs = self.clock;
        format!(
            "2026-01-{:02}T{:02}:{:02}:{:02}Z",
            1 + (secs / 86_400) % 28,
            secs / 3600 % 24,
            secs / 60 % 60,
            secs % 60
        )
    }

    pub(super) fn repo(&mut self, full_name: &str) -> super::Result<&mut Repo> {
        self.repos
            .get_mut(full_name)
            .ok_or_else(|| FixtureError::MissingRepo(full_name.to_owned()))
    }

    pub(super) fn create_issue(
        &mut self,
        repo: &str,
        title: &str,
        body: &str,
        labels: &[String],
        login: &str,
    ) -> super::Result<u64> {
        let id = self.next_id();
        let now = self.now();
        let r = self.repo(repo)?;
        r.ensure_labels(labels, id);
        r.next_number += 1;
        let number = r.next_number;
        r.issues.insert(
            number,
            Issue {
                id,
                number,
                title: title.to_owned(),
                body: body.to_owned(),
                state: "open".into(),
                state_reason: None,
                issue_type: None,
                labels: labels.to_vec(),
                login: login.to_owned(),
                created_at: now.clone(),
                updated_at: now,
                closed_at: None,
                sub_issues: Vec::new(),
                parent: None,
                blocked_by: Vec::new(),
                artifacts: BTreeMap::new(),
                next_artifact: 0,
                events: Vec::new(),
                pull: None,
            },
        );
        Ok(number)
    }

    pub(super) fn create_comment(
        &mut self,
        repo: &str,
        number: u64,
        login: &str,
        association: &str,
        body: &str,
    ) -> Option<u64> {
        let id = self.next_id();
        let now = self.now();
        let r = self.repos.get_mut(repo)?;
        let issue = r.issues.get_mut(&number)?;
        issue.updated_at = now.clone();
        r.comments.insert(
            id,
            Comment {
                id,
                issue: number,
                body: body.to_owned(),
                login: login.to_owned(),
                association: association.to_owned(),
                created_at: now.clone(),
                updated_at: now,
            },
        );
        Some(id)
    }

    pub(super) fn create_artifact(
        &mut self,
        repo: &str,
        issue: u64,
        login: &str,
        kind: &str,
        name: &str,
        versions: &[&str],
    ) -> super::Result<Option<u64>> {
        let now = self.now();
        let Some(item) = self.repo(repo)?.issues.get_mut(&issue) else {
            return Ok(None);
        };
        item.next_artifact += 1;
        let number = item.next_artifact;
        let saved = versions
            .iter()
            .enumerate()
            .map(|(i, body)| ArtifactVersion {
                version: (i + 1) as u64,
                name: name.to_owned(),
                body: (*body).to_owned(),
                created_at: now.clone(),
                login: login.to_owned(),
            })
            .collect();
        item.artifacts.insert(
            number,
            Artifact {
                number,
                kind: kind.to_owned(),
                name: name.to_owned(),
                creator: login.to_owned(),
                updated_by: login.to_owned(),
                created_at: now.clone(),
                updated_at: now,
                versions: saved,
            },
        );
        Ok(Some(number))
    }

    pub(super) fn create_pull_comment(
        &mut self,
        repo: &str,
        pull: u64,
        login: &str,
        association: &str,
        body: &str,
        in_reply_to_id: Option<u64>,
    ) -> Option<u64> {
        let id = self.next_id();
        let now = self.now();
        let r = self.repos.get_mut(repo)?;
        if !r.issues.get(&pull).is_some_and(|i| i.pull.is_some()) {
            return None;
        }
        r.pull_comments.insert(
            id,
            PullComment {
                id,
                pull,
                in_reply_to_id,
                path: "src/lib.rs".into(),
                line: 1,
                body: body.to_owned(),
                login: login.to_owned(),
                association: association.to_owned(),
                created_at: now.clone(),
                updated_at: now,
            },
        );
        Some(id)
    }
}

pub(super) struct Repo {
    id: u64,
    owner: String,
    name: String,
    /// Whether the repository is public; private by default.
    pub(super) public: bool,
    next_number: u64,
    pub(super) issues: BTreeMap<u64, Issue>,
    /// Issues GraphQL says do not exist, by number.
    pub(super) unresolved: std::collections::BTreeSet<u64>,
    pub(super) comments: BTreeMap<u64, Comment>,
    pub(super) pull_comments: BTreeMap<u64, PullComment>,
    pub(super) labels: BTreeMap<String, Label>,
    pub(super) branches: BTreeMap<String, String>,
    /// The repository's default branch.
    pub(super) default_branch: String,
    /// Each collaborator added, with the permission they were given.
    pub(super) collaborators: BTreeMap<String, String>,
    /// Explicit collaborator permission overrides (`admin`, `write`, `read`, `none`).
    pub(super) permissions: BTreeMap<String, String>,
    /// GraphQL `userContentEdits` editor histories keyed by `node_id`.
    /// `None` represents a deleted/null editor.
    pub(super) comment_edits: BTreeMap<String, Vec<Option<String>>>,
    /// GraphQL `PullRequestReview.updatedAt` overrides recorded by `edit_review`
    /// without mutating REST `submitted_at` (matching GitHub's API behavior).
    pub(super) review_updated_at: BTreeMap<u64, String>,
    /// A bare repository whose branches GitHub serves, as when pushes to it
    /// reach GitHub; `branches` answers for the ones it does not hold.
    pub(super) branch_source: Option<std::path::PathBuf>,
    statuses: BTreeMap<String, Vec<Status>>,
    pub(super) check_runs: BTreeMap<String, Vec<(String, u64, CheckRun)>>,
    pub(super) releases: BTreeMap<String, Release>,
    /// Seeded repository webhooks keyed by hook id.
    pub(super) hooks: BTreeMap<u64, RepoWebhook>,
    /// Native issue type names configured for this repository's organization.
    /// Empty by default so unconfigured repositories exercise label fallback.
    pub(super) supported_issue_types: BTreeSet<String>,
    /// When true, PATCHing an unsupported `type` returns 422; when false
    /// (default), PATCH silently ignores the unsupported `type` field.
    pub(super) refuse_unsupported_issue_types: bool,
}

pub(super) struct ReleaseAssetData {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
    pub(super) content_type: &'static str,
    pub(super) updated_at: String,
}

pub(super) struct Release {
    pub(super) tag_name: String,
    pub(super) draft: bool,
    pub(super) prerelease: bool,
    pub(super) html_url: String,
    pub(super) assets: Vec<ReleaseAssetData>,
}

pub(super) struct RepoWebhook {
    pub(super) id: u64,
    pub(super) active: bool,
    pub(super) url: String,
    pub(super) events: Vec<String>,
    /// Newest first, matching GitHub's deliveries listing.
    pub(super) deliveries: Vec<super::WebhookDeliverySeed>,
    /// Status code recorded on newly triggered redelivery attempts (default 202).
    pub(super) redelivery_status: u16,
    /// Delivery IDs requested via `POST .../attempts`, in call order.
    pub(super) redelivered_ids: Vec<u64>,
}

impl RepoWebhook {
    pub(super) fn json(&self) -> Value {
        json!({
            "id": self.id,
            "active": self.active,
            "events": self.events,
            "config": {
                "url": self.url,
                "content_type": "json",
            }
        })
    }

    pub(super) fn deliveries_json(&self) -> Vec<Value> {
        self.deliveries
            .iter()
            .map(|d| {
                json!({
                    "id": d.id,
                    "guid": d.guid,
                    "delivered_at": d.delivered_at,
                    "redelivery": d.redelivery,
                    "status": if (200..=299).contains(&d.status_code) { "OK" } else { "Invalid HTTP Response" },
                    "status_code": d.status_code,
                    "event": d.event,
                })
            })
            .collect()
    }
}

impl Release {
    pub(super) fn json(&self, base: &str, full: &str) -> Value {
        json!({
            "tag_name": self.tag_name,
            "draft": self.draft,
            "prerelease": self.prerelease,
            "html_url": self.html_url,
            "assets": self.assets.iter().map(|asset| json!({
                "name": asset.name,
                "browser_download_url": format!("{base}/downloads/{full}/{}/{}", self.tag_name, asset.name),
                "updated_at": asset.updated_at,
                "size": asset.bytes.len(),
            })).collect::<Vec<_>>(),
        })
    }
}

pub(super) struct Issue {
    pub(super) id: u64,
    pub(super) number: u64,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) state: String,
    pub(super) state_reason: Option<String>,
    pub(super) issue_type: Option<String>,
    pub(super) labels: Vec<String>,
    pub(super) login: String,
    created_at: String,
    pub(super) updated_at: String,
    pub(super) closed_at: Option<String>,
    pub(super) sub_issues: Vec<u64>,
    pub(super) parent: Option<u64>,
    pub(super) blocked_by: Vec<u64>,
    pub(super) artifacts: BTreeMap<u64, Artifact>,
    pub(super) next_artifact: u64,
    pub(super) pull: Option<Pull>,
    /// The issue's events, oldest first, as GitHub serves them.
    pub(super) events: Vec<Value>,
}

pub(super) struct Pull {
    pub(super) head: String,
    pub(super) base: String,
    pub(super) merged: bool,
    pub(super) reviews: Vec<Value>,
    pub(super) draft: bool,
    /// The repository the head branch lives in when it is not this one: a
    /// fork. Its head commit is still read from this repository's branch
    /// of the same name.
    pub(super) fork: Option<String>,
    /// GitHub's `author_association` for the pull request's author.
    pub(super) association: String,
    /// Changed files reported by `GET /pulls/{n}/files`.
    pub(super) files: Vec<Value>,
}

impl Pull {
    pub(super) fn new(head: String, base: String) -> Self {
        Self {
            head,
            base,
            merged: false,
            reviews: Vec::new(),
            draft: false,
            fork: None,
            association: CLIENT_ASSOCIATION.to_owned(),
            files: Vec::new(),
        }
    }
}

pub(super) struct Comment {
    pub(super) id: u64,
    pub(super) issue: u64,
    pub(super) body: String,
    pub(super) login: String,
    /// GitHub's `author_association` for the comment's author.
    pub(super) association: String,
    created_at: String,
    pub(super) updated_at: String,
}

pub(super) struct PullComment {
    pub(super) id: u64,
    pub(super) pull: u64,
    pub(super) in_reply_to_id: Option<u64>,
    pub(super) path: String,
    pub(super) line: u64,
    pub(super) body: String,
    pub(super) login: String,
    pub(super) association: String,
    created_at: String,
    pub(super) updated_at: String,
}

pub(super) struct Label {
    pub(super) id: u64,
    pub(super) name: String,
    pub(super) color: String,
    pub(super) description: Option<String>,
}

/// One posted commit status. Every post is kept, as GitHub keeps them.
pub(super) struct Status {
    pub(super) id: u64,
    pub(super) context: String,
    pub(super) state: StatusState,
    pub(super) description: Option<String>,
    pub(super) target_url: Option<String>,
    /// The login that posted it.
    pub(super) creator: String,
    pub(super) updated_at: String,
}

impl Status {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "node_id": format!("SC_{}", self.id),
            "context": self.context,
            "state": self.state.as_str(),
            "description": self.description,
            "target_url": self.target_url,
            "creator": actor(&self.creator),
            "created_at": self.updated_at,
            "updated_at": self.updated_at,
        })
    }
}

pub(super) struct Artifact {
    pub(super) number: u64,
    pub(super) kind: String,
    pub(super) name: String,
    pub(super) creator: String,
    pub(super) updated_by: String,
    pub(super) created_at: String,
    pub(super) updated_at: String,
    /// Oldest first.
    pub(super) versions: Vec<ArtifactVersion>,
}

pub(super) struct ArtifactVersion {
    pub(super) version: u64,
    pub(super) name: String,
    pub(super) body: String,
    pub(super) created_at: String,
    pub(super) login: String,
}

pub(super) fn actor(login: &str) -> Value {
    let id = login.bytes().map(u64::from).sum::<u64>();
    json!({"login":login,"id":id,"node_id":format!("BOT_{id}"),"type":if login.ends_with("[bot]"){"Bot"}else{"User"}})
}

impl Repo {
    /// The commit branch `name` is at: in the bare repository GitHub serves
    /// branches from, else as set on the fake.
    pub(super) fn branch_head(&self, name: &str) -> Option<String> {
        let pushed = self.branch_source.as_ref().and_then(|source| {
            let target = format!("refs/heads/{name}");
            instrukt_core::git::run(
                source,
                [
                    std::ffi::OsStr::new("--git-dir"),
                    source.as_os_str(),
                    std::ffi::OsStr::new("rev-parse"),
                    std::ffi::OsStr::new("--verify"),
                    std::ffi::OsStr::new("--quiet"),
                    std::ffi::OsStr::new(&target),
                ],
            )
            .ok()
            .map(|sha| sha.trim().to_owned())
        });
        pushed.or_else(|| self.branches.get(name).cloned())
    }
}

impl Repo {
    pub(super) fn new(id: u64, owner: &str, name: &str) -> Self {
        Self {
            id,
            owner: owner.to_owned(),
            name: name.to_owned(),
            public: false,
            next_number: 0,
            issues: BTreeMap::new(),
            unresolved: std::collections::BTreeSet::new(),
            comments: BTreeMap::new(),
            pull_comments: BTreeMap::new(),
            labels: BTreeMap::new(),
            branches: BTreeMap::new(),
            default_branch: "main".to_owned(),
            collaborators: BTreeMap::new(),
            permissions: BTreeMap::new(),
            comment_edits: BTreeMap::new(),
            review_updated_at: BTreeMap::new(),
            branch_source: None,
            statuses: BTreeMap::new(),
            check_runs: BTreeMap::new(),
            releases: BTreeMap::new(),
            hooks: BTreeMap::new(),
            supported_issue_types: BTreeSet::new(),
            refuse_unsupported_issue_types: false,
        }
    }

    pub(super) fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub(super) fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "full_name": self.full_name(),
            "fork": false,
            "node_id":format!("R_{}",self.id),
            "owner": actor(&self.owner),
            "default_branch": self.default_branch,
            "private": !self.public,
            "visibility": if self.public { "public" } else { "private" },
        })
    }

    pub(super) fn ensure_labels(&mut self, names: &[String], id_seed: u64) {
        for (offset, name) in names.iter().enumerate() {
            self.labels.entry(name.clone()).or_insert_with(|| Label {
                id: id_seed * 100 + offset as u64,
                name: name.clone(),
                color: "ededed".into(),
                description: None,
            });
        }
    }

    pub(super) fn label_json(&self, name: &str) -> Value {
        match self.labels.get(name) {
            Some(label) => label.json(),
            None => json!({"name": name}),
        }
    }

    pub(super) fn issue_json(&self, base: &str, full: &str, number: u64) -> Option<Value> {
        let issue = self.issues.get(&number)?;
        let url = format!("{base}/repos/{full}/issues/{number}");
        let comments = self.comments.values().filter(|c| c.issue == number).count();
        let mut value = json!({
            "id": issue.id,
            "node_id": format!("I_{}", issue.id),
            "number": number,
            "url": url,
            "html_url": format!("https://github.test/{full}/issues/{number}"),
            "title": issue.title,
            "body": issue.body,
            "state": issue.state,
            "state_reason": issue.state_reason,
            "type": issue.issue_type.as_ref().map(|name| json!({"name": name})),
            "labels": issue.labels.iter().map(|l| self.label_json(l)).collect::<Vec<_>>(),
            "user": actor(&issue.login),
            "comments": comments,
            "created_at": issue.created_at,
            "updated_at": issue.updated_at,
            "closed_at": issue.closed_at,
            "sub_issues_summary": {
                "total": issue.sub_issues.len(),
                "completed": issue.sub_issues.iter()
                    .filter(|n| self.issues.get(n).is_some_and(|i| i.state == "closed"))
                    .count(),
            },
        });
        if issue.pull.is_some() {
            value["pull_request"] = json!({"url": format!("{base}/repos/{full}/pulls/{number}")});
        }
        Some(value)
    }

    pub(super) fn pull_json(&self, base: &str, full: &str, number: u64) -> Option<Value> {
        let issue = self.issues.get(&number)?;
        let pull = issue.pull.as_ref()?;
        let head_repo = match &pull.fork {
            Some(fork) => {
                let (owner, _) = fork.split_once('/').unwrap_or((fork, ""));
                json!({"full_name": fork, "fork": true, "owner": actor(owner)})
            }
            None => self.json(),
        };
        Some(json!({
            "id": issue.id,
            "node_id": format!("PR_{}", issue.id),
            "number": number,
            "url": format!("{base}/repos/{full}/pulls/{number}"),
            "html_url": format!("https://github.test/{full}/pull/{number}"),
            "title": issue.title,
            "body": issue.body,
            "state": issue.state,
            "labels": issue.labels.iter().map(|l| self.label_json(l)).collect::<Vec<_>>(),
            "user": actor(&issue.login),
            "author_association": pull.association,
            "draft": pull.draft,
            "head": {"ref": pull.head, "sha": self.branch_head(&pull.head), "repo": head_repo},
            "base": {"ref": pull.base, "sha": self.branch_head(&pull.base), "repo": self.json()},
            "merged": pull.merged,
            "additions": pull.files.iter().filter_map(|f| f["additions"].as_u64()).sum::<u64>(),
            "deletions": pull.files.iter().filter_map(|f| f["deletions"].as_u64()).sum::<u64>(),
            "changed_files": pull.files.len() as u64,
            "created_at": issue.created_at,
            "updated_at": issue.updated_at,
            "closed_at": issue.closed_at,
        }))
    }

    /// Keeps a posted status; refuses a description GitHub would.
    pub(super) fn post_status(&mut self, sha: &str, status: Status) -> Result<(), String> {
        if status
            .description
            .as_ref()
            .is_some_and(|d| d.chars().count() > STATUS_DESCRIPTION_LIMIT)
        {
            return Err(format!(
                "description is too long (maximum is {STATUS_DESCRIPTION_LIMIT} characters)"
            ));
        }
        self.statuses
            .entry(sha.to_owned())
            .or_default()
            .push(status);
        Ok(())
    }

    /// Every status posted for `sha`, newest first, as GitHub lists them.
    pub(super) fn statuses_json(&self, sha: &str) -> Vec<Value> {
        self.statuses
            .get(sha)
            .map(|all| all.iter().rev().map(Status::json).collect())
            .unwrap_or_default()
    }

    /// GitHub's combined status: each context's latest status.
    pub(super) fn combined_status(&self, sha: &str) -> Value {
        let all = self
            .statuses
            .get(sha)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let statuses: Vec<&Status> = all
            .iter()
            .enumerate()
            .filter(|(at, s)| !all[at + 1..].iter().any(|later| later.context == s.context))
            .map(|(_, s)| s)
            .collect();
        let state = if statuses
            .iter()
            .any(|s| matches!(s.state, StatusState::Failure | StatusState::Error))
        {
            "failure"
        } else if statuses.is_empty() || statuses.iter().any(|s| s.state == StatusState::Pending) {
            "pending"
        } else {
            "success"
        };
        json!({
            "state": state,
            "sha": sha,
            "total_count": statuses.len(),
            "statuses": statuses.iter().map(|s| json!({
                "id": s.id,
                "context": s.context,
                "state": s.state.as_str(),
                "description": s.description,
                "target_url": s.target_url,
                "created_at": s.updated_at,
                "updated_at": s.updated_at,
            })).collect::<Vec<_>>(),
        })
    }

    pub(super) fn check_runs_json(&self, sha: &str) -> Value {
        let runs = self
            .check_runs
            .get(sha)
            .map(Vec::as_slice)
            .unwrap_or_default();
        json!({
            "total_count": runs.len(),
            "check_runs": runs.iter().map(|(name, id, run)| {
                let (status, conclusion) = match run {
                    CheckRun::Queued => ("queued", None),
                    CheckRun::InProgress => ("in_progress", None),
                    CheckRun::Completed(c) => ("completed", Some(c.as_str())),
                };
                json!({
                    "id": id,
                    "name": name,
                    "head_sha": sha,
                    "status": status,
                    "conclusion": conclusion,
                })
            }).collect::<Vec<_>>(),
        })
    }
}

impl Comment {
    pub(super) fn json(&self, base: &str, full: &str) -> Value {
        json!({
            "id": self.id,
            "node_id": format!("IC_{}", self.id),
            "url": format!("{base}/repos/{full}/issues/comments/{}", self.id),
            "html_url": format!("https://github.test/{full}/issues/{}#issuecomment-{}", self.issue, self.id),
            "issue_url": format!("{base}/repos/{full}/issues/{}", self.issue),
            "body": self.body,
            "user": actor(&self.login),
            "author_association": self.association,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}

impl PullComment {
    pub(super) fn json(&self, base: &str, full: &str) -> Value {
        let mut obj = json!({
            "id": self.id,
            "node_id": format!("PRRC_{}", self.id),
            "url": format!("{base}/repos/{full}/pulls/comments/{}", self.id),
            "html_url": format!("https://github.test/{full}/pull/{}#discussion_r{}", self.pull, self.id),
            "pull_request_url": format!("{base}/repos/{full}/pulls/{}", self.pull),
            "path": self.path,
            "line": self.line,
            "body": self.body,
            "user": actor(&self.login),
            "author_association": self.association,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        });
        if let Some(reply_to) = self.in_reply_to_id {
            obj["in_reply_to_id"] = reply_to.into();
        }
        obj
    }
}

impl Label {
    pub(super) fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "color": self.color,
            "description": self.description,
        })
    }
}

impl Artifact {
    /// The artifact as GitHub serves it, on issue `issue` of `full`.
    pub(super) fn json(&self, full: &str, issue: u64) -> Value {
        let body = self.versions.last().map(|v| v.body.as_str()).unwrap_or("");
        json!({
            "number": self.number,
            "html_url": format!("https://github.test/{full}/issues/{issue}/artifacts/{}", self.number),
            "type": self.kind,
            "name": self.name,
            "body": body,
            "creator": actor(&self.creator),
            "updated_by_actor": actor(&self.updated_by),
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }

    /// Newest first, as GitHub serves them.
    pub(super) fn versions_json(&self) -> Value {
        Value::Array(
            self.versions
                .iter()
                .rev()
                .map(|v| {
                    json!({
                        "version": v.version,
                        "name": v.name,
                        "body": v.body,
                        "created_at": v.created_at,
                        "actor": actor(&v.login),
                    })
                })
                .collect(),
        )
    }
}
