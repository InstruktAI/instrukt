use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

/// One request the fake received, with the status it answered.
#[derive(Debug, Clone)]
pub struct RecordedRequest {
    /// App authenticated by the fake, without retaining the credential.
    pub app_login: Option<&'static str>,
    pub method: String,
    /// The path without the query.
    pub path: String,
    /// The raw query, without `?`; empty when there is none.
    pub query: String,
    /// Header names in lowercase.
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub status: u16,
}

impl RecordedRequest {
    /// The repository-relative path components, without matching other repositories.
    pub fn repository_path(&self, repository: &str) -> Option<Vec<&str>> {
        let path = self
            .path
            .strip_prefix("/repos/")?
            .strip_prefix(repository)?
            .strip_prefix('/')?;
        Some(path.split('/').collect())
    }

    pub fn issues_token(&self) -> bool {
        self.method == "POST"
            && matches!(self.path.split('/').collect::<Vec<_>>().as_slice(),
            ["", "app", "installations", id, "access_tokens"] if id.parse::<u64>().is_ok())
    }

    /// The board mutations carry a resource identifier or create an owner's board.
    pub fn project_mutation(&self) -> bool {
        let body = self.json();
        let vars = &body["variables"];
        self.method == "POST"
            && self.path == "/graphql"
            && (["project", "field", "view", "workflow"]
                .iter()
                .any(|key| vars.get(*key).is_some())
                || (vars.get("owner").is_some() && vars.get("title").is_some()))
    }

    pub fn project_operation(&self) -> bool {
        self.method == "POST"
            && self.path == "/graphql"
            && (self.json()["variables"].get("owner").is_some() || self.project_mutation())
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// The body parsed as JSON (`Value::Null` when empty or not JSON).
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// A canned answer for the next request matching a method and path.
#[derive(Debug, Clone)]
pub struct CannedResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

/// A request whose response is held until this guard is dropped.
pub struct RequestPause {
    pub(super) reached: Receiver<()>,
    pub(super) _release: Sender<()>,
}

impl RequestPause {
    pub fn wait_until_received(&self, timeout: Duration) -> bool {
        self.reached.recv_timeout(timeout).is_ok()
    }
}

/// How an issue is seeded.
#[derive(Debug, Clone, Default)]
pub struct IssueSeed {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub closed: bool,
    /// The author's login; the fake's own login when `None`.
    pub login: Option<String>,
}

/// One release asset served by [`super::FakeGitHub`].
#[derive(Debug, Clone)]
pub struct ReleaseAssetSeed {
    pub name: String,
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
    pub updated_at: Option<String>,
}

/// One GitHub release seeded on [`super::FakeGitHub`].
#[derive(Debug, Clone)]
pub struct ReleaseSeed {
    pub tag_name: String,
    pub draft: bool,
    pub prerelease: bool,
    pub assets: Vec<ReleaseAssetSeed>,
}

/// One repository webhook seeded on [`super::FakeGitHub`].
#[derive(Debug, Clone)]
pub struct WebhookSeed {
    pub id: u64,
    pub active: bool,
    pub url: String,
    pub events: Vec<String>,
}

/// Optional loopback HTTP delivery replay fired when `POST .../attempts`
/// redelivers a seeded failed webhook delivery.
#[derive(Debug, Clone)]
pub struct WebhookRedeliveryPayload {
    pub target_addr: String,
    pub raw_http_request: Vec<u8>,
}

/// One repository webhook delivery entry seeded on [`super::FakeGitHub`].
#[derive(Debug, Clone)]
pub struct WebhookDeliverySeed {
    pub id: u64,
    pub guid: String,
    pub delivered_at: String,
    pub redelivery: bool,
    pub status_code: u16,
    pub event: String,
    pub replay: Option<WebhookRedeliveryPayload>,
}

/// How a pull request is seeded.
#[derive(Debug, Clone, Default)]
pub struct PullSeed {
    pub title: String,
    /// The head branch; its commit is this repository's branch of that name.
    pub head: String,
    pub base: String,
    pub draft: bool,
    /// The author's login; the fake's own login when `None`.
    pub login: Option<String>,
    /// GitHub's `author_association`; `COLLABORATOR` when `None`.
    pub association: Option<String>,
    /// The fork the head branch lives in, when it is not this repository.
    pub fork: Option<String>,
}

/// A check run's state (`status` and, once completed, `conclusion`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckRun {
    Queued,
    InProgress,
    Completed(Conclusion),
}

/// A completed check run's conclusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conclusion {
    Success,
    Failure,
    Neutral,
    Cancelled,
    Skipped,
    TimedOut,
    ActionRequired,
}

impl Conclusion {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Conclusion::Success => "success",
            Conclusion::Failure => "failure",
            Conclusion::Neutral => "neutral",
            Conclusion::Cancelled => "cancelled",
            Conclusion::Skipped => "skipped",
            Conclusion::TimedOut => "timed_out",
            Conclusion::ActionRequired => "action_required",
        }
    }
}

/// A commit status state (`POST /statuses/{sha}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusState {
    Pending,
    Success,
    Failure,
    Error,
}

impl StatusState {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            StatusState::Pending => "pending",
            StatusState::Success => "success",
            StatusState::Failure => "failure",
            StatusState::Error => "error",
        }
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "pending" => StatusState::Pending,
            "success" => StatusState::Success,
            "failure" => StatusState::Failure,
            "error" => StatusState::Error,
            _ => return None,
        })
    }
}

/// The editable part of an issue, for out-of-band edits.
#[derive(Debug, Clone)]
pub struct IssueView {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub closed: bool,
}
