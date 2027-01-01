//! A developer's computer that records work and reflects it, one runner pass
//! after another.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use instrukt_core::state_db::rusqlite::{Params, params};
use instrukt_core::state_db::{StateDb, StateDbError};
use instrukt_core::{config::Env, home::Home, ids::TodoSlug};
use instrukt_runner::interfaces::{
    ProjectRef, Reflection as _, ReflectionScope, TodoKind, WorkInterfaceError,
};
use instrukt_test_support::github::{self, CannedResponse, FakeGitHub, RecordedRequest};
use instrukt_test_support::repo;
use instrukt_todos::work::{
    CreateRequest, GitHubAccess, ManualHold, ReflectionStatus, TodoAddress, TodoView,
    UpdateRequest, Work, describe,
};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};

use crate::reflecting::Fixture;

pub const REPOSITORY: &str = "fixture/project";
/// The Issue Types of an organization that has one for every kind.
pub const EVERY_TYPE: &[&str] = &["Feature", "Change", "Bug", "Task"];

pub struct Computer {
    fixture: Fixture,
    now: Arc<Mutex<Timestamp>>,
    meter: instrukt_outside::CallMeter,
}

pub fn slug(name: &str) -> TodoSlug {
    TodoSlug::parse(name).unwrap()
}

/// One pass of `work` over `project`: what people did on GitHub in, the
/// record out.
pub fn pass(
    work: &Work,
    project: &ProjectRef,
    scope: &ReflectionScope,
) -> Result<(), WorkInterfaceError> {
    let mut pass = work.begin_pass(project).unwrap();
    pass.pull_inbound(&Default::default(), scope).unwrap();
    pass.sync_reflection().map(|_| ())
}

/// GitHub's answer `status` with `message`.
pub fn answer(status: u16, message: &str) -> CannedResponse {
    CannedResponse {
        status,
        headers: Vec::new(),
        body: json!({ "message": message }),
    }
}

impl Computer {
    /// A project whose organization has the Issue Types `types`.
    pub fn new(types: &[&str]) -> Self {
        let fixture = Fixture::new().unwrap();
        fixture.github.set_issue_types(REPOSITORY, types).unwrap();
        Self {
            fixture,
            now: Arc::new(Mutex::new("2030-01-10T12:00:00Z".parse().unwrap())),
            meter: instrukt_outside::CallMeter::new(),
        }
    }

    pub fn github(&self) -> &FakeGitHub {
        &self.fixture.github
    }

    pub fn project(&self) -> &ProjectRef {
        &self.fixture.project
    }

    pub fn home(&self) -> &Home {
        &self.fixture.home
    }

    pub fn now(&self) -> Timestamp {
        *self.now.lock().unwrap()
    }

    /// A new process of this computer: it knows only what was recorded.
    pub fn work(&self) -> Work {
        let now = self.now();
        let home = self.home();
        github::sync_auth_clock(home.user_home(), Some(&now.to_string())).unwrap();
        Work::new(
            home.clone(),
            Env::default(),
            Arc::new(move || now),
            instrukt_runtime::RuntimeRegistry::default(),
        )
        .with_github(Arc::new(GitHubAccess::with_meter(
            home.clone(),
            self.meter.clone(),
        )))
    }

    /// The runner service of this computer: one process, which keeps what it
    /// was issued across its passes.
    pub fn service(&self) -> Work {
        let now = self.now.clone();
        Work::new(
            self.home().clone(),
            Env::default(),
            Arc::new(move || *now.lock().unwrap()),
            instrukt_runtime::RuntimeRegistry::default(),
        )
        .with_github(Arc::new(GitHubAccess::with_meter(
            self.home().clone(),
            self.meter.clone(),
        )))
    }

    /// The sweep of `service` after `minutes`; its requests.
    pub fn sweep_of(&self, service: &Work, minutes: i64) -> Vec<RecordedRequest> {
        *self.now.lock().unwrap() += SignedDuration::from_mins(minutes);
        github::sync_auth_clock(self.home().user_home(), Some(&self.now().to_string())).unwrap();
        let before = self.github().requests().unwrap().len();
        pass(service, self.project(), &ReflectionScope::Sweep).unwrap();
        self.github().requests().unwrap().split_off(before)
    }

    /// A minute passes.
    pub fn pass_time(&self) {
        *self.now.lock().unwrap() += SignedDuration::from_mins(1);
    }

    /// The runner's next pass between sweeps, a minute on; its requests.
    pub fn round(&self) -> Vec<RecordedRequest> {
        self.reflect(&ReflectionScope::Notices(BTreeSet::new()))
    }

    /// The runner's next pass between sweeps fails; what it reports.
    pub fn failing_round(&self) -> String {
        self.pass_time();
        let scope = ReflectionScope::Notices(BTreeSet::new());
        pass(&self.work(), self.project(), &scope)
            .unwrap_err()
            .to_string()
    }

    /// The runner's next pass between sweeps asks GitHub nothing.
    pub fn idle(&self) {
        let requests = self.round();
        assert!(requests.is_empty(), "{requests:?}");
    }

    /// The runner's next sweep, a minute on; its requests.
    pub fn sweep(&self) -> Vec<RecordedRequest> {
        self.reflect(&ReflectionScope::Sweep)
    }

    fn reflect(&self, scope: &ReflectionScope) -> Vec<RecordedRequest> {
        self.pass_time();
        let before = self.github().requests().unwrap().len();
        pass(&self.work(), self.project(), scope).unwrap();
        self.github().requests().unwrap().split_off(before)
    }

    /// The charged GitHub calls recorded since this was last asked, by caller.
    pub fn charged(&self) -> BTreeMap<String, u64> {
        let mut charged = BTreeMap::new();
        for bucket in self.meter.drain().counts {
            if bucket.charged {
                *charged.entry(bucket.caller).or_default() += bucket.count;
            }
        }
        charged
    }

    pub fn create(&self, name: &str, kind: TodoKind, intent: &str) {
        self.file(name, kind, intent, None, &[]);
    }

    pub fn file(
        &self,
        name: &str,
        kind: TodoKind,
        intent: &str,
        group: Option<&str>,
        after: &[&str],
    ) {
        self.work()
            .create(
                self.project(),
                CreateRequest {
                    slug: slug(name),
                    content: intent.into(),
                    kind,
                    icebox: false,
                    after: after.iter().copied().map(slug).collect(),
                    group: group.map(slug),
                    schedule: None,
                    catch_up: None,
                    human_involved: None,
                    hold: None,
                },
            )
            .unwrap();
    }

    pub fn update(&self, name: &str, request: UpdateRequest) {
        self.work()
            .update(self.project(), &slug(name), request, None)
            .unwrap();
    }

    pub fn group(&self, name: &str, group: Option<&str>) {
        self.update(
            name,
            UpdateRequest {
                group: Some(group.map(slug)),
                ..Default::default()
            },
        );
    }

    pub fn after(&self, name: &str, after: &[&str]) {
        self.update(
            name,
            UpdateRequest {
                after: Some(after.iter().copied().map(slug).collect()),
                ..Default::default()
            },
        );
    }

    /// Holds `name` for a person.
    pub fn hold(&self, name: &str) {
        self.update(
            name,
            UpdateRequest {
                hold: Some(ManualHold {
                    reason: "waiting".into(),
                    needs_human: true,
                }),
                ..Default::default()
            },
        );
    }

    pub fn write(&self, name: &str, artifact: &str, content: &str) {
        self.work()
            .write_artifact(self.project(), &slug(name), artifact, content)
            .unwrap();
    }

    /// Commits the project layer with `from` replaced by `to`.
    pub fn configure(&self, from: &str, to: &str) {
        let root = &self.project().root;
        let file = root.join("instrukt.yaml");
        let layer = std::fs::read_to_string(&file).unwrap();
        assert!(layer.contains(from), "{layer}");
        instrukt_core::fsx::write(&file, layer.replace(from, to)).unwrap();
        repo::git(root, ["commit", "-qam", "configure the project"]).unwrap();
    }

    pub fn show(&self, name: &str) -> TodoView {
        self.work()
            .show(
                self.project(),
                &TodoAddress {
                    slug: slug(name),
                    identity: None,
                },
            )
            .unwrap()
    }

    /// Where the reflection of `name` stands, as its developer is told.
    pub fn reflection(&self, name: &str) -> String {
        match self.show(name).reflection {
            ReflectionStatus::Reflected => "reflected".into(),
            ReflectionStatus::Pending(reason) => describe(&reason),
        }
    }

    /// The issue of `name` as GitHub shows it.
    pub fn issue(&self, name: &str) -> Value {
        self.github()
            .issues(REPOSITORY)
            .unwrap()
            .into_iter()
            .find(|issue| issue["title"] == name)
            .unwrap_or_else(|| panic!("no issue for {name}"))
    }

    pub fn number(&self, name: &str) -> u64 {
        self.issue(name)["number"].as_u64().unwrap()
    }

    /// The description of `name` on GitHub, its identity left out.
    pub fn description(&self, name: &str) -> String {
        self.issue(name)["body"]
            .as_str()
            .unwrap()
            .replace(&self.show(name).record.id.to_string(), "<id>")
    }

    pub fn labels(&self, name: &str) -> BTreeSet<String> {
        self.issue(name)["labels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|label| label["name"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn issue_type(&self, name: &str) -> Option<String> {
        self.github()
            .issue_type(REPOSITORY, self.number(name))
            .unwrap()
    }

    pub fn parent(&self, name: &str) -> Option<u64> {
        self.github()
            .issue_parent(REPOSITORY, self.number(name))
            .unwrap()
    }

    pub fn blockers(&self, name: &str) -> Vec<u64> {
        self.github()
            .blocked_by(REPOSITORY, self.number(name))
            .unwrap()
    }

    /// GitHub answers the next `method` on `path` with `response`.
    pub fn next(&self, method: &str, path: &str, response: CannedResponse) {
        self.github().respond_once(method, path, response).unwrap();
    }

    /// GitHub limits the next `method` on `path` until `reset`.
    pub fn limit(&self, method: &str, path: &str, reset: Timestamp) {
        self.next(
            method,
            path,
            CannedResponse {
                headers: vec![
                    ("x-ratelimit-remaining".into(), "0".into()),
                    ("x-ratelimit-reset".into(), reset.as_second().to_string()),
                ],
                ..answer(403, "API rate limit exceeded")
            },
        );
    }

    /// Records `pull` as the pull request of `name`, as opening it does.
    pub fn link_pull(&self, name: &str, pull: u64) {
        let id = self.show(name).record.id.to_string();
        self.left_behind(
            "UPDATE reflections SET pull_number = ?2 WHERE todo_id = ?1",
            params![id, pull],
        );
    }

    /// Leaves the reflected issues as a release without native types and
    /// links recorded them.
    pub fn forget_native_state(&self) {
        self.left_behind("UPDATE reflections SET native_issue = NULL", []);
    }

    /// Changes the record itself to what an earlier release left in it.
    pub fn left_behind(&self, change: &str, values: impl Params) {
        StateDb::open(self.home())
            .unwrap()
            .write(|tx| Ok::<_, StateDbError>(tx.execute(change, values).unwrap()))
            .unwrap();
    }
}
