//! Reflection's shared credentials at Work's HTTP boundary.
#![cfg(test)]
use instrukt_test_support::{github, repo};

use instrukt_core::{
    config::{
        Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION, RuntimeDeclaration,
        install_runtime_declarations,
    },
    fsx,
    home::Home,
    ids::{ProjectSlug, TodoSlug},
};
use instrukt_runner::interfaces::{
    ProjectRef, Reflection, ReflectionReport, ReflectionScope, TodoKind,
};
use instrukt_todos::work::{
    CreateRequest, ManualHold, ReflectionStatus, TodoAddress, UpdateRequest, Work, describe,
};
use serde_json::{Value, json};

struct Fixture {
    _dir: tempfile::TempDir,
    home: Home,
    project: ProjectRef,
    github: github::FakeGitHub,
}
impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        // Work validates the selected runtime declaration but this fixture
        // never dispatches a session.
        static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: false,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: false,
            native_capabilities: NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: None,
        };
        static DECLARATIONS: [&RuntimeDeclaration; 1] = [&RUNTIME];
        install_runtime_declarations(&DECLARATIONS);
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().join("home"));
        fsx::create_dir_all(home.root())?;
        fsx::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n"
            ),
        )?;
        let github = github::FakeGitHub::start(|error| {
            assert!(std::thread::panicking(), "{error}");
            eprintln!("{error}");
        })?;
        github.configure_at(home.user_home(), home.root())?;
        github
            .add_repo("fixture/project")?
            .add_project("fixture", 1)?;
        let root = dir.path().join("project");
        fsx::create_dir_all(&root)?;
        repo::git(&root, ["init", "-q", "-b", "main"])?;
        // Production `Work` resolves the human actor from the repo's local Git identity when no agent session is active.
        repo::git(&root, ["config", "user.name", "Developer"])?;
        repo::git(&root, ["config", "user.email", "dev@example.test"])?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: fixture\nboard: fixture/1\nmodules: {{todos: true}}\ngithub: {{repository: fixture/project}}\n"
            ),
        )?;
        repo::git(&root, ["add", "instrukt.yaml"])?;
        repo::git(&root, ["commit", "-qm", "initial project"])?;
        let project = ProjectRef {
            slug: ProjectSlug::parse("fixture")?,
            root,
        };
        Ok(Self {
            _dir: dir,
            home,
            project,
            github,
        })
    }

    fn work(&self) -> Work {
        Work::new(
            self.home.clone(),
            Env::default(),
            std::sync::Arc::new(jiff::Timestamp::now),
            instrukt_runtime::RuntimeRegistry::default(),
        )
    }

    fn work_metered(&self, meter: instrukt_outside::CallMeter) -> Work {
        self.work().with_github(std::sync::Arc::new(
            instrukt_todos::work::GitHubAccess::with_meter(self.home.clone(), meter),
        ))
    }

    fn show_issue(&self, work: &Work, slug: &TodoSlug) -> Result<u64, Box<dyn std::error::Error>> {
        let addr = TodoAddress {
            slug: slug.clone(),
            identity: None,
        };
        work.show(&self.project, &addr)?
            .issue
            .ok_or_else(|| format!("issue missing for {slug}").into())
    }

    fn reflect(&self, work: &Work) -> Result<ReflectionReport, Box<dyn std::error::Error>> {
        self.reflect_with(work, &ReflectionScope::Sweep)
    }

    fn reflect_with(
        &self,
        work: &Work,
        scope: &ReflectionScope,
    ) -> Result<ReflectionReport, Box<dyn std::error::Error>> {
        let mut pass = work.begin_pass(&self.project)?;
        pass.pull_inbound(&Default::default(), scope)?;
        Ok(pass.sync_reflection()?)
    }

    fn create(&self, work: &Work, slug: &TodoSlug) -> Result<(), Box<dyn std::error::Error>> {
        work.create(
            &self.project,
            CreateRequest {
                slug: slug.clone(),
                content: "Reflect shared work.".into(),
                kind: TodoKind::Bug,
                icebox: false,
                after: vec![],
                group: None,
                schedule: None,
                catch_up: None,
                human_involved: None,
                hold: None,
            },
        )?;
        Ok(())
    }
}

#[test]
fn one_multi_item_reflection_reuses_authenticated_actor_facts_and_operation_credentials()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slugs = [TodoSlug::parse("first")?, TodoSlug::parse("second")?];
    for slug in &slugs {
        fixture.create(&work, slug)?;
    }
    assert!(github.requests()?.is_empty());
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(github.issues("fixture/project")?.len(), 2);
    github.clear_requests()?;

    for slug in &slugs {
        work.update(
            &fixture.project,
            slug,
            UpdateRequest {
                hold: Some(ManualHold {
                    reason: "waiting".into(),
                    needs_human: true,
                }),
                ..Default::default()
            },
            None,
        )?;
    }
    assert!(github.requests()?.is_empty());
    // A new invocation starts with no verified App or operation credentials.
    let work = fixture.work();
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(
        github
            .requests_to("POST", "/app/installations/1/access_tokens")?
            .len(),
        2
    );
    assert_eq!(github.requests_to("GET", "/app")?.len(), 1);
    assert_eq!(
        github
            .requests()?
            .iter()
            .filter(|r| matches!(
                r.path.split('/').collect::<Vec<_>>().as_slice(),
                ["", "apps", _]
            ))
            .count(),
        0
    );
    Ok(())
}

fn rejected_credential(
    method: &str,
    endpoint: &str,
    body: Value,
) -> Result<String, Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("pending-app")?;
    fixture.create(&work, &slug)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let comments = github.comments("fixture/project", 1)?;
    let artifacts = github.artifacts("fixture/project", 1)?;
    let before = github.requests()?.len();
    let written = work.write_artifact(&fixture.project, &slug, "log", "accepted locally")?;
    assert!(matches!(written.reflection, ReflectionStatus::Pending(_)));
    assert_eq!(github.requests()?.len(), before);
    github.respond_once(
        method,
        endpoint,
        github::CannedResponse {
            status: 200,
            headers: vec![],
            body,
        },
    )?;
    let work = fixture.work();
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    let before = github.requests()?.len();
    let address = TodoAddress {
        slug,
        identity: None,
    };
    let shown = work.show(&fixture.project, &address)?;
    let persisted = shown
        .record
        .artifact("log")
        .and_then(|artifact| artifact.versions.last());
    assert_eq!(
        persisted.map(|version| &version.digest),
        Some(&written.value.digest)
    );
    assert_eq!(
        persisted.and_then(|version| version.content.as_ref()),
        written.value.content.as_ref()
    );
    assert!(persisted.and_then(|version| version.remote).is_none());
    assert_eq!(github.requests()?.len(), before);
    assert_eq!(github.comments("fixture/project", 1)?, comments);
    assert_eq!(github.artifacts("fixture/project", 1)?, artifacts);
    match shown.reflection {
        ReflectionStatus::Pending(reason) => Ok(describe(&reason)),
        ReflectionStatus::Reflected => Err("work was incorrectly marked reflected".into()),
    }
}

#[test]
fn an_app_identity_mismatch_keeps_accepted_work_pending() -> Result<(), Box<dyn std::error::Error>>
{
    let reason = rejected_credential("GET", "/app", json!({"id":99,"slug":"wrong-app"}))?;
    insta::assert_snapshot!(reason, @"GitHub App setup incomplete: selected key's App identity does not match configuration; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn missing_permissions_keep_accepted_work_pending() -> Result<(), Box<dyn std::error::Error>> {
    let reason = rejected_credential(
        "POST",
        "/app/installations/1/access_tokens",
        json!({"token":"must-not-leak","expires_at":"2099-01-01T00:00:00Z","permissions":{}}),
    )?;
    insta::assert_snapshot!(reason, @"GitHub App setup incomplete: installation credential lacks required issues permission; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn an_installation_actor_mismatch_keeps_accepted_work_pending()
-> Result<(), Box<dyn std::error::Error>> {
    let reason = rejected_credential(
        "POST",
        "/graphql",
        json!({"data":{"viewer":{"id":"wrong","databaseId":99,"login":"wrong[bot]"}}}),
    )?;
    insta::assert_snapshot!(reason, @"GitHub App setup incomplete: issued credential's actor does not match the selected App bot; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn an_expired_credential_keeps_accepted_work_pending() -> Result<(), Box<dyn std::error::Error>> {
    let reason = rejected_credential(
        "POST",
        "/app/installations/1/access_tokens",
        json!({"token":"must-not-leak","expires_at":"2000-01-01T00:00:00Z","permissions":{"issues":"write","contents":"read","pull_requests":"read"}}),
    )?;
    insta::assert_snapshot!(reason, @"GitHub App setup incomplete: issued credential has no usable expiry; repair github.apps and its repository installation with the configuration skill");
    Ok(())
}

#[test]
fn refused_artifact_versions_are_not_resent_and_changed_content_reflects()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    const FIRST: &str = "Refused content.";
    const NEXT: &str = "Changed content.";
    const LATER: &str = "Another refused version.";
    const FINAL: &str = "Accepted replacement.";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("artifact-retry")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let refuse = |method, endpoint: &str, documentation_url: Option<&str>| {
        let mut body = json!({
            "message": "Validation Failed",
            "errors": [{"resource": "IssueArtifact", "field": "body", "code": "too_long"}],
        });
        if let Some(url) = documentation_url {
            body["documentation_url"] = json!(url);
        }
        github.respond_once(
            method,
            endpoint,
            github::CannedResponse {
                status: 422,
                headers: vec![],
                body,
            },
        )
    };
    let write = |content: &str| work.write_artifact(&fixture.project, &slug, "prd", content);
    let show = || fixture.work().show(&fixture.project, &address);
    let move_grounding = || {
        repo::git(
            &fixture.project.root,
            ["commit", "--allow-empty", "-qm", "moved"],
        )
    };
    refuse(
        "POST",
        "/issues/1/artifacts",
        Some("https://docs.github.com/rest/issues/artifacts"),
    )?;
    let first = write(FIRST)?.value;
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    let refused = show()?;
    let ReflectionStatus::Pending(reason) = &refused.reflection else {
        return Err("refused artifact was incorrectly marked reflected".into());
    };
    insta::assert_snapshot!(describe(reason), @"GitHub refused artifact `prd` version 2: Validation Failed (IssueArtifact.body: too_long); see https://docs.github.com/rest/issues/artifacts");
    assert_eq!(
        refused
            .record
            .current_version("prd")
            .and_then(|v| v.content.as_deref()),
        Some(FIRST)
    );
    let attempts = github
        .requests_to("POST", "/repos/fixture/project/issues/1/artifacts")?
        .len();

    work.update(
        &fixture.project,
        &slug,
        UpdateRequest {
            hold: Some(ManualHold {
                reason: "waiting".into(),
                needs_human: true,
            }),
            ..Default::default()
        },
        None,
    )?;
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    assert_eq!(
        github
            .requests_to("POST", "/repos/fixture/project/issues/1/artifacts")?
            .len(),
        attempts
    );
    let issue = github.issue(REPO, 1)?.ok_or("missing reflected issue")?;
    assert!(
        issue["labels"]
            .as_array()
            .is_some_and(|labels| labels.iter().any(|label| label["name"] == "on-hold"))
    );

    assert_eq!(write(FIRST)?.value.sequence, first.sequence);
    move_grounding()?;
    assert_ne!(write(FIRST)?.value.sequence, first.sequence);
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    assert_eq!(
        github
            .requests_to("POST", "/repos/fixture/project/issues/1/artifacts")?
            .len(),
        attempts
    );
    assert_eq!(show()?.reflection, refused.reflection);

    write(NEXT)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let accepted = show()?;
    assert_eq!(accepted.reflection, ReflectionStatus::Reflected);
    let number = accepted
        .record
        .artifact("prd")
        .and_then(|a| a.address)
        .ok_or("missing reflected artifact")?;
    let endpoint = format!("/repos/{REPO}/issues/1/artifacts/{number}");
    refuse("PATCH", &endpoint, None)?;
    write(LATER)?;
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    let ReflectionStatus::Pending(reason) = &show()?.reflection else {
        return Err("refused artifact was incorrectly marked reflected".into());
    };
    insta::assert_snapshot!(describe(reason), @"GitHub refused artifact `prd` version 5: Validation Failed (IssueArtifact.body: too_long)");
    write(FINAL)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let patches = github.requests_to("PATCH", &endpoint)?.len();
    move_grounding()?;
    write(FINAL)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(github.requests_to("PATCH", &endpoint)?.len(), patches);
    assert_eq!(show()?.reflection, ReflectionStatus::Reflected);
    for content in [FIRST, LATER] {
        assert_eq!(
            github
                .requests()?
                .iter()
                .filter(|r| r.repository_path(REPO).is_some_and(|path| matches!(
                    path.as_slice(),
                    ["issues", "1", "artifacts", ..]
                )))
                .filter(|r| serde_json::from_str::<Value>(&r.body)
                    .is_ok_and(|body| body["body"].as_str() == Some(content)))
                .count(),
            1,
            "refused content sent again: {content}"
        );
    }
    Ok(())
}

#[test]
fn scoped_notice_reads_only_named_todo_never_siblings() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());
    let alpha = TodoSlug::parse("alpha")?;
    let beta = TodoSlug::parse("beta")?;
    fixture.create(&work, &alpha)?;
    fixture.create(&work, &beta)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let alpha_issue = fixture.show_issue(&work, &alpha)?;
    let beta_issue = fixture.show_issue(&work, &beta)?;
    assert_ne!(alpha_issue, beta_issue);

    // Human puts `on-hold` on alpha's issue only; beta is untouched.
    fixture
        .github
        .set_collaborator_permission("fixture/project", "alice", "write")?;
    fixture
        .github
        .edit_issue("fixture/project", alpha_issue, |issue| {
            issue.labels.push("on-hold".into())
        })?;
    fixture.github.seed_event(
        "fixture/project",
        alpha_issue,
        json!({"event": "labeled", "label": {"name": "on-hold"}, "actor": {"login": "alice"}, "created_at": "2030-03-01T10:00:00Z"}),
    )?;
    let _ = meter.drain();
    let reqs_before = fixture.github.requests()?.len();

    let scope = ReflectionScope::Notices(std::collections::BTreeSet::from([alpha_issue]));
    let mut pass = work.begin_pass(&fixture.project)?;
    let inbound = pass.pull_inbound(&Default::default(), &scope)?;
    assert!(!inbound.incomplete);

    let new_reqs = &fixture.github.requests()?[reqs_before..];
    assert!(
        new_reqs.iter().any(|r| r.method == "GET"
            && r.path == format!("/repos/fixture/project/issues/{alpha_issue}")),
        "named todo issue must be read on notice: {new_reqs:?}"
    );
    assert!(
        new_reqs
            .iter()
            .all(|r| !r.repository_path("fixture/project").is_some_and(|path| matches!(path.as_slice(), ["issues", id, ..] if id.parse::<u64>() == Ok(beta_issue)))),
        "sibling todo issue {beta_issue} must NOT be read on notice for {alpha_issue}: {new_reqs:?}"
    );
    let shown = work.show(
        &fixture.project,
        &TodoAddress {
            slug: alpha,
            identity: None,
        },
    )?;
    assert!(
        shown.record.hold.is_some(),
        "inbound on-hold label must take effect on named todo"
    );
    let snap = meter.drain();
    let charged: u64 = snap
        .counts
        .iter()
        .filter(|b| b.caller == "work.reflection" && b.charged)
        .map(|b| b.count)
        .sum();
    // Named-issue inbound read touches only alpha's surfaces:
    // GET /issues/{alpha}, GET /issues/{alpha}/events, GET /collaborators/alice/permission,
    // GET /issues/{alpha}/comments (4 charged requests; beta is never read).
    assert_eq!(
        new_reqs.len(),
        4,
        "named todo notice inbound read must make exactly 4 GitHub requests: {new_reqs:?}"
    );
    assert_eq!(
        charged, 4,
        "meter must record the exact 4 charged work.reflection calls for named todo: {:?}",
        snap.counts
    );
    Ok(())
}

#[test]
fn pr_review_update_moments_batch_at_one_graphql_call_per_100_reviews()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());
    let alpha = TodoSlug::parse("pr-reviews-batch")?;
    let branch = format!("{alpha}/work");
    fixture.create(&work, &alpha)?;
    work.write_artifact(&fixture.project, &alpha, "implementation-plan", "# Plan\n")?;
    repo::git(&fixture.project.root, ["checkout", "-qb", &branch])?;
    work.stamp(
        &fixture.project,
        &alpha,
        &instrukt_todos::work::StampRequest::BuildStarted,
        &fixture.project.root,
        None,
    )?;

    let pr_number = fixture.github.seed_pull(
        "fixture/project",
        github::PullSeed {
            title: "Batch review moments".into(),
            head: branch,
            base: "main".into(),
            draft: false,
            login: Some("alice".into()),
            association: None,
            fork: None,
        },
    )?;
    let _ = fixture.reflect(&work)?;
    let shown = work.show(
        &fixture.project,
        &TodoAddress {
            slug: alpha.clone(),
            identity: None,
        },
    )?;
    assert_eq!(
        shown.pull,
        Some(pr_number),
        "todo must bind to its seeded PR"
    );

    for idx in 1..=105 {
        fixture.github.seed_review(
            "fixture/project",
            pr_number,
            "alice",
            "COMMENTED",
            &format!("review {idx}"),
        )?;
    }

    let _ = meter.drain();
    let reqs_before = fixture.github.requests()?.len();
    let mut pass = work.begin_pass(&fixture.project)?;
    let _ = pass.pull_inbound(
        &Default::default(),
        &ReflectionScope::Notices(std::collections::BTreeSet::from([pr_number])),
    )?;

    let new_reqs = &fixture.github.requests()?[reqs_before..];
    let graphql_posts: Vec<_> = new_reqs
        .iter()
        .filter(|r| r.method == "POST" && r.path == "/graphql")
        .collect();
    assert_eq!(
        graphql_posts.len(),
        2,
        "105 PR reviews must batch into exactly 2 GraphQL update-moments calls (1 per 100): {graphql_posts:?}"
    );
    Ok(())
}

#[test]
fn scoped_notice_for_unknown_number_makes_zero_github_calls()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());
    let alpha = TodoSlug::parse("alpha")?;
    fixture.create(&work, &alpha)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let _ = meter.drain();
    let reqs_before = fixture.github.requests()?.len();
    let scope = ReflectionScope::Notices(std::collections::BTreeSet::from([9999]));
    fixture.reflect_with(&work, &scope)?;

    assert_eq!(
        fixture.github.requests()?.len(),
        reqs_before,
        "unknown issue/PR notice must make zero GitHub calls"
    );
    assert!(
        meter.drain().counts.is_empty(),
        "unknown issue/PR notice must record zero metered calls"
    );
    Ok(())
}

#[test]
fn local_todo_edit_reflects_outbound_with_empty_notice_scope()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let work = fixture.work();
    let alpha = TodoSlug::parse("alpha")?;
    let beta = TodoSlug::parse("beta")?;
    fixture.create(&work, &alpha)?;
    fixture.create(&work, &beta)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let alpha_issue = fixture.show_issue(&work, &alpha)?;
    let beta_issue = fixture.show_issue(&work, &beta)?;

    work.update(
        &fixture.project,
        &alpha,
        UpdateRequest {
            hold: Some(instrukt_todos::work::ManualHold {
                reason: "waiting locally".into(),
                needs_human: true,
            }),
            ..Default::default()
        },
        None,
    )?;

    let reqs_before = fixture.github.requests()?.len();
    let scope = ReflectionScope::Notices(std::collections::BTreeSet::new());
    let mut pass = work.begin_pass(&fixture.project)?;
    let inbound = pass.pull_inbound(&Default::default(), &scope)?;
    assert!(!inbound.incomplete);
    assert_eq!(
        fixture.github.requests()?.len(),
        reqs_before,
        "empty notice scope must perform zero GitHub requests during pull_inbound"
    );
    assert!(pass.sync_reflection()?.pending.is_empty());

    let new_reqs = &fixture.github.requests()?[reqs_before..];
    assert!(
        new_reqs.iter().any(|r| r.method == "PATCH"
            && r.path == format!("/repos/fixture/project/issues/{alpha_issue}")),
        "local todo edit must still reflect outbound without waiting for sweep: {new_reqs:?}"
    );
    assert!(
        new_reqs
            .iter()
            .all(|r| !r.repository_path("fixture/project").is_some_and(|path| matches!(path.as_slice(), ["issues", id, ..] if id.parse::<u64>() == Ok(beta_issue)))),
        "unchanged sibling todo must not be touched during outbound flush: {new_reqs:?}"
    );
    Ok(())
}

#[test]
fn sweep_reads_all_reflected_todos_conditionally_with_zero_charged_304()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());
    let alpha = TodoSlug::parse("alpha")?;
    let beta = TodoSlug::parse("beta")?;
    fixture.create(&work, &alpha)?;
    fixture.create(&work, &beta)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    // First sweep populates conditional ETags for both issues and their comment surfaces.
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let _ = meter.drain();
    let reqs_before = fixture.github.requests()?.len();
    assert!(
        fixture
            .reflect_with(&work, &ReflectionScope::Sweep)?
            .pending
            .is_empty()
    );

    let new_reqs = &fixture.github.requests()?[reqs_before..];
    assert!(
        !new_reqs.is_empty(),
        "sweep must conditionally check reflected todos"
    );
    let snap = meter.drain();
    let charged: u64 = snap
        .counts
        .iter()
        .filter(|b| b.caller == "work.reflection" && b.charged)
        .map(|b| b.count)
        .sum();
    let uncharged: u64 = snap
        .counts
        .iter()
        .filter(|b| b.caller == "work.reflection" && !b.charged)
        .map(|b| b.count)
        .sum();
    assert_eq!(
        charged, 0,
        "unchanged conditional sweep must record 0 charged work.reflection calls: {:?}",
        snap.counts
    );
    assert!(
        uncharged >= 2,
        "unchanged conditional sweep must record 304 uncharged calls for both reflected todos: {:?}",
        snap.counts
    );
    Ok(())
}

#[test]
fn installation_credential_reuses_within_expiry_with_zero_github_calls()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_core::github::Operation;
    use instrukt_runner::interfaces::GitHubCredentials;

    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let access = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::with_meter(
        fixture.home.clone(),
        meter.clone(),
    ));
    let t0 = jiff::Timestamp::now();
    let t_within_expiry = t0 + jiff::SignedDuration::from_mins(5);

    let first = access.credential("fixture/project", Operation::Observe, t0)?;
    let first_snap = meter.drain();
    let first_charged: u64 = first_snap
        .counts
        .iter()
        .filter(|b| b.charged)
        .map(|b| b.count)
        .sum();
    assert!(
        (1..=5).contains(&first_charged),
        "first credential issuance must use 1..=5 charged requests, got {first_charged}: {:?}",
        first_snap.counts
    );
    assert_eq!(
        fixture
            .github
            .requests_to("POST", "/app/installations/1/access_tokens")?
            .len(),
        1
    );

    let reqs_before_reuse = fixture.github.requests()?.len();
    let work = fixture.work().with_github(std::sync::Arc::clone(&access));
    let _pass = work.begin_pass(&fixture.project)?;
    let second = access.credential("fixture/project", Operation::Observe, t_within_expiry)?;
    assert_eq!(first.token(), second.token());
    assert_eq!(
        fixture.github.requests()?.len(),
        reqs_before_reuse,
        "reused credential within expiry must make 0 GitHub calls"
    );
    assert!(
        meter.drain().counts.is_empty(),
        "reused credential within expiry must record 0 metered calls"
    );
    Ok(())
}

#[test]
fn rate_limited_403_keeps_live_installation_credential() -> Result<(), Box<dyn std::error::Error>> {
    use instrukt_core::github::Operation;
    use instrukt_runner::interfaces::GitHubCredentials;

    let fixture = Fixture::new()?;
    let access = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::new(
        fixture.home.clone(),
    ));
    let t0 = jiff::Timestamp::now();
    let t_within_expiry = t0 + jiff::SignedDuration::from_mins(5);

    let first = access.credential("fixture/project", Operation::Observe, t0)?;
    let token_posts_before = fixture
        .github
        .requests_to("POST", "/app/installations/1/access_tokens")?
        .len();

    access.observe_http_status("fixture/project", Operation::Observe, 403, true);
    let kept = access.credential("fixture/project", Operation::Observe, t_within_expiry)?;
    assert_eq!(first.token(), kept.token());
    assert_eq!(
        fixture
            .github
            .requests_to("POST", "/app/installations/1/access_tokens")?
            .len(),
        token_posts_before,
        "rate-limited 403 must never evict a live credential"
    );
    Ok(())
}

#[test]
fn non_rate_limit_401_evicts_and_reissues_installation_credential()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let access = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::new(
        fixture.home.clone(),
    ));
    let work = fixture.work().with_github(std::sync::Arc::clone(&access));
    let alpha = TodoSlug::parse("evict-401")?;
    fixture.create(&work, &alpha)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let issue_num = fixture.show_issue(&work, &alpha)?;
    let token_posts_before_401 = fixture
        .github
        .requests_to("POST", "/app/installations/1/access_tokens")?
        .len();

    fixture.github.respond_once(
        "GET",
        &format!("/issues/{issue_num}"),
        github::CannedResponse {
            status: 401,
            headers: vec![],
            body: json!({"message": "Bad credentials"}),
        },
    )?;
    let _ = fixture.reflect(&work)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(
        fixture
            .github
            .requests_to("POST", "/app/installations/1/access_tokens")?
            .len(),
        token_posts_before_401 + 1,
        "401 failure on a GitHub client call must evict the cached credential and re-issue once"
    );
    Ok(())
}

#[test]
fn octocrab_connect_refusal_leaves_reflection_pending_and_records_zero_calls()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());

    // Pass 1 caches the App installation credential so Pass 2 talks directly
    // through octocrab without hitting Apps::issue.
    let alpha = TodoSlug::parse("connect-refusal-seed")?;
    fixture.create(&work, &alpha)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let _ = meter.drain();

    // Create a second todo, then drop FakeGitHub so its loopback port refuses
    // TCP connections before any HTTP bytes leave.
    let beta = TodoSlug::parse("connect-refusal-beta")?;
    fixture.create(&work, &beta)?;
    let Fixture {
        _dir,
        home: _,
        project,
        github,
    } = fixture;
    drop(github);

    let mut pass = work.begin_pass(&project)?;
    pass.pull_inbound(&Default::default(), &ReflectionScope::Sweep)?;
    let _report = pass.sync_reflection()?;
    let ReflectionStatus::Pending(reason) = work
        .show(
            &project,
            &TodoAddress {
                slug: beta,
                identity: None,
            },
        )?
        .reflection
    else {
        return Err("expected pending reflection after connect refusal".into());
    };
    let description = describe(&reason);
    insta::assert_snapshot!(description, @"GitHub is unreachable");
    let snapshot = meter.drain();
    assert!(
        snapshot.counts.is_empty(),
        "pre-wire connect refusal must record 0 calls, got: {:?}",
        snapshot.counts
    );
    Ok(())
}

#[test]
fn octocrab_post_send_eof_leaves_reflection_pending_and_records_charged_call()
-> Result<(), Box<dyn std::error::Error>> {
    let mut fixture = Fixture::new()?;
    let meter = instrukt_outside::CallMeter::new();
    let work = fixture.work_metered(meter.clone());

    // Pass 1 caches the App installation credential so Pass 2 talks directly
    // through octocrab.
    let alpha = TodoSlug::parse("post-send-eof-seed")?;
    fixture.create(&work, &alpha)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let _ = meter.drain();

    // Stop FakeGitHub so it accepts TCP and closes the connection before
    // answering (post-send EOF).
    let beta = TodoSlug::parse("post-send-eof-beta")?;
    fixture.create(&work, &beta)?;
    fixture.github.stop()?;

    let _report = fixture.reflect(&work)?;
    let ReflectionStatus::Pending(reason) = work
        .show(
            &fixture.project,
            &TodoAddress {
                slug: beta,
                identity: None,
            },
        )?
        .reflection
    else {
        return Err("expected pending reflection after post-send EOF".into());
    };
    let description = describe(&reason);
    insta::assert_snapshot!(description, @"GitHub is unreachable");
    let snapshot = meter.drain();
    let charged: u64 = snapshot
        .counts
        .iter()
        .filter(|b| b.charged)
        .map(|b| b.count)
        .sum();
    assert_eq!(
        charged, 1,
        "post-send EOF must record exactly 1 charged wire call before the gate parks the scope, got: {:?}",
        snapshot.counts
    );
    Ok(())
}

#[test]
fn octocrab_post_send_eof_review_revision_reuses_accepted_write_without_duplicate()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_core::ids::{CommitSha, SessionRef};
    use instrukt_runner::interfaces::{AutomaticReview as _, PublishPass, PublishTrigger};
    use instrukt_runner::review::{PresenceAnswer, SessionPresence};
    use instrukt_todos::work::review::{self, RecordRequest, ReviewWork, Verdict};

    struct AlwaysHeld;
    impl SessionPresence for AlwaysHeld {
        fn presence(&self, _: &str) -> PresenceAnswer {
            PresenceAnswer::Held
        }
    }

    let fixture = Fixture::new()?;
    // Create canonical origin/main and a feature branch commit for PR #1.
    let base = CommitSha::parse(&repo::git(&fixture.project.root, ["rev-parse", "HEAD"])?)?;
    repo::git(
        &fixture.project.root,
        ["update-ref", "refs/remotes/origin/main", "main"],
    )?;
    repo::git(&fixture.project.root, ["checkout", "-qb", "feature"])?;
    fsx::write(fixture.project.root.join("change.txt"), "feature change\n")?;
    repo::git(&fixture.project.root, ["add", "change.txt"])?;
    repo::git(&fixture.project.root, ["commit", "-qm", "feature commit"])?;
    let head = CommitSha::parse(&repo::git(&fixture.project.root, ["rev-parse", "HEAD"])?)?;
    repo::git(&fixture.project.root, ["checkout", "-q", "main"])?;

    fixture
        .github
        .set_installation_permissions(
            3,
            json!({"contents":"read","pull_requests":"write","statuses":"write","issues":"write","checks":"read"}),
        )?;
    fixture
        .github
        .set_branch("fixture/project", "main", base.as_str())?
        .set_branch("fixture/project", "feature", head.as_str())?;
    let pull = fixture.github.seed_pull(
        "fixture/project",
        github::PullSeed {
            title: "Feature PR".into(),
            head: "feature".into(),
            base: "main".into(),
            ..github::PullSeed::default()
        },
    )?;

    let review_project = review::project(fixture.project.slug.clone(), &fixture.project.root);
    let reviewer = SessionRef::parse("t3:reviewer-1")?;
    let t0: jiff::Timestamp = "2030-04-06T12:00:00Z".parse()?;
    let t1 = t0 + jiff::SignedDuration::from_mins(2);
    let t2 = t0 + jiff::SignedDuration::from_mins(4);
    let access = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::new(
        fixture.home.clone(),
    ));
    let review_work = ReviewWork::new(fixture.home.clone(), access, None);
    let eligible = [(pull, head.clone())];

    // 1. Publish initial approving verdict so `review_publications` records it.
    github::sync_auth_clock(fixture.home.user_home(), Some(&t0.to_string()))?;
    review::record(
        &fixture.home,
        &review_project,
        &RecordRequest {
            head: head.to_string(),
            base: base.to_string(),
            verdict: Verdict::Approve,
            report: "Initial approve".into(),
            caller: Some(reviewer.clone()),
        },
        &AlwaysHeld,
        &|| t0,
    )?;
    let sweep = PublishTrigger {
        sweep: true,
        ..PublishTrigger::default()
    };
    review_work.publish(
        &PublishPass {
            project: &fixture.project,
            repository: "fixture/project",
            eligible: &eligible,
            candidate: None,
            trigger: &sweep,
            contributor_intake: false,
        },
        t0,
        &|| t0,
    )?;
    assert_eq!(fixture.github.reviews("fixture/project", pull)?.len(), 1);

    // 2. Revise verdict to `needs_work`; GitHub accepts the POST review and
    //    then drops the TCP connection without writing HTTP response bytes
    //    (real post-send octocrab EOF). `map_octocrab_error` must classify
    //    this as `TransportInterrupted` (`write_outcome_unknown() == true`) so
    //    the prior `review_publications` row is invalidated.
    github::sync_auth_clock(fixture.home.user_home(), Some(&t1.to_string()))?;
    review::record(
        &fixture.home,
        &review_project,
        &RecordRequest {
            head: head.to_string(),
            base: base.to_string(),
            verdict: Verdict::NeedsWork,
            report: "Revised needs work".into(),
            caller: Some(reviewer),
        },
        &AlwaysHeld,
        &|| t1,
    )?;
    fixture.github.accept_then_drop_once(
        "POST",
        &format!("/repos/fixture/project/pulls/{pull}/reviews"),
    )?;
    let between_sweeps = PublishTrigger::default();
    let _ = review_work.publish(
        &PublishPass {
            project: &fixture.project,
            repository: "fixture/project",
            eligible: &eligible,
            candidate: None,
            trigger: &between_sweeps,
            contributor_intake: false,
        },
        t1,
        &|| t1,
    )?;
    assert_eq!(
        fixture.github.reviews("fixture/project", pull)?.len(),
        2,
        "GitHub must have accepted the revised review before dropping the TCP stream"
    );

    // 3. Next pass between sweeps (no sweep, no notice): because the post-send
    //    EOF invalidated the prior row, publish reads reviews conditionally,
    //    recognises the already-accepted revision, posts ZERO duplicate
    //    reviews, and updates the commit status to `failure`. A fresh
    //    `GitHubAccess` models the next tick after the outside-gate backoff.
    github::sync_auth_clock(fixture.home.user_home(), Some(&t2.to_string()))?;
    let retry_access = std::sync::Arc::new(instrukt_todos::work::GitHubAccess::new(
        fixture.home.clone(),
    ));
    let retry_work = ReviewWork::new(fixture.home.clone(), retry_access, None);
    let reqs_before = fixture.github.requests()?.len();
    retry_work.publish(
        &PublishPass {
            project: &fixture.project,
            repository: "fixture/project",
            eligible: &eligible,
            candidate: None,
            trigger: &between_sweeps,
            contributor_intake: false,
        },
        t2,
        &|| t2,
    )?;
    let retry_reqs = &fixture.github.requests()?[reqs_before..];
    assert!(
        retry_reqs.iter().any(|r| r.method == "GET"
            && r.path == format!("/repos/fixture/project/pulls/{pull}/reviews")),
        "retry after post-send EOF must GET reviews conditionally: {retry_reqs:?}"
    );
    assert_eq!(
        retry_reqs
            .iter()
            .filter(|r| r.method == "POST"
                && r.path == format!("/repos/fixture/project/pulls/{pull}/reviews"))
            .count(),
        0,
        "retry must recognise accepted review and POST zero duplicates: {retry_reqs:?}"
    );
    assert_eq!(
        fixture.github.reviews("fixture/project", pull)?.len(),
        2,
        "accepted review must not be duplicated on retry"
    );
    let newest_status = &fixture.github.statuses("fixture/project", head.as_str())?[0];
    assert_eq!(newest_status["state"].as_str(), Some("failure"));
    Ok(())
}

#[test]
fn shared_screening_gate_skips_cooled_primary_across_successive_read_review_inputs_calls()
-> Result<(), Box<dyn std::error::Error>> {
    use instrukt_outside::{Gate, Report};
    use instrukt_todos::work::review::{ReviewProject, read_review_inputs};
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    let fixture = Fixture::new()?;
    let now: jiff::Timestamp = "2030-01-10T12:00:00Z".parse()?;
    github::sync_auth_clock(fixture.home.user_home(), Some(&now.to_string()))?;
    fixture
        .github
        .set_collaborator_permission("fixture/project", "alice", "admin")?
        .set_collaborator_permission("fixture/project", "outsider", "none")?;
    let head = repo::git(&fixture.project.root, ["rev-parse", "HEAD"])?
        .trim()
        .to_owned();
    fixture
        .github
        .set_branch("fixture/project", "main", &head)?
        .set_branch("fixture/project", "feature", &head)?;
    let pull = fixture.github.seed_pull(
        "fixture/project",
        github::PullSeed {
            title: "Review target".into(),
            head: "feature".into(),
            base: "main".into(),
            ..Default::default()
        },
    )?;
    fixture.github.seed_comment(
        "fixture/project",
        pull,
        "outsider",
        "NONE",
        "Please check this harmless outside comment for review clarity.",
    )?;
    fixture.github.seed_comment(
        "fixture/project",
        pull,
        "alice",
        "OWNER",
        "@instruktai-reviewer Please evaluate the outside comment above.",
    )?;

    // Scripted loopback server for 2 screening endpoints:
    // Call 1: /primary -> 503 with Retry-After: 60, /fallback -> benign (check 1),
    //         /fallback -> benign (check 2, skipping cooled /primary).
    // Call 2 (on same Gate, even with a fresh GitHubAccess):
    //         /fallback -> benign (check 1), /fallback -> benign (check 2).
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_c = Arc::clone(&seen);
    let handle = std::thread::spawn(move || -> Result<(), String> {
        let benign = serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "role": "assistant", "content": r#"{"verdict":"benign"}"# }
            }]
        })
        .to_string();
        for i in 0..5 {
            let (mut stream, _) = listener.accept().map_err(|e| e.to_string())?;
            let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
            let mut request_line = String::new();
            reader
                .read_line(&mut request_line)
                .map_err(|e| e.to_string())?;
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_owned();
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).map_err(|e| e.to_string())?;
                if line == "\r\n" || line == "\n" || line.is_empty() {
                    break;
                }
                if let Some((name, val)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    content_len = val.trim().parse().unwrap_or(0);
                }
            }
            if content_len > 0 {
                let mut sink = vec![0u8; content_len];
                reader.read_exact(&mut sink).map_err(|e| e.to_string())?;
            }
            seen_c.lock().map_err(|e| e.to_string())?.push(path);
            let response = if i == 0 {
                "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 60\r\nContent-Length: 11\r\nConnection: close\r\n\r\nunavailable"
                    .to_owned()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{benign}",
                    benign.len()
                )
            };
            stream
                .write_all(response.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    });

    // Configure global ordered screening list pointing at the loopback server.
    let global_path = fixture.home.root().join("instrukt.yaml");
    let mut cfg: serde_yaml_ng::Value = serde_yaml_ng::from_slice(&std::fs::read(&global_path)?)?;
    cfg["llm"] = serde_yaml_ng::from_str(&format!(
        "screening:\n  - url: http://127.0.0.1:{port}/primary\n    model: m0\n  - url: http://127.0.0.1:{port}/fallback\n    model: m1\n"
    ))?;
    fsx::write(&global_path, serde_yaml_ng::to_string(&cfg)?)?;

    let mono = Instant::now();
    let screening_gate = Gate::new(
        Arc::new(move || now),
        Arc::new(move || mono),
        Report::to(|_| {}),
    );
    let review_project = ReviewProject {
        slug: fixture.project.slug.clone(),
        root: fixture.project.root.clone(),
    };

    // Call 1 cools down /primary and falls back to /fallback.
    let access1 = instrukt_todos::work::GitHubAccess::new(fixture.home.clone());
    let first = read_review_inputs(
        &fixture.home,
        &review_project,
        &access1,
        &screening_gate,
        pull,
        None,
        &|| now,
    )?;
    assert_eq!(first.items.len(), 1);

    // Call 2 uses a brand-new GitHubAccess (simulating Apps reload/replacement) while sharing
    // the host-lifetime screening_gate: /primary remains skipped!
    let access2 = instrukt_todos::work::GitHubAccess::new(fixture.home.clone());
    let second = read_review_inputs(
        &fixture.home,
        &review_project,
        &access2,
        &screening_gate,
        pull,
        None,
        &|| now,
    )?;
    assert_eq!(second.items.len(), 1);

    handle.join().map_err(|_| "server panicked")??;
    let paths = seen.lock().map_err(|e| e.to_string())?.clone();
    assert_eq!(
        paths,
        vec![
            "/primary/chat/completions",
            "/fallback/chat/completions",
            "/fallback/chat/completions",
            "/fallback/chat/completions",
            "/fallback/chat/completions",
        ],
        "shared screening_gate must preserve /primary cooldown across read_review_inputs calls and GitHubAccess replacement"
    );
    Ok(())
}

#[test]
fn missing_remote_artifact_is_recreated_and_delivery_closes_issue()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("stale-artifact-recreate")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    work.write_artifact(&fixture.project, &slug, "prd", "first draft")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue_num = fixture.show_issue(&work, &slug)?;
    let stale_addr = work
        .show(&fixture.project, &address)?
        .record
        .artifact("prd")
        .and_then(|a| a.address)
        .ok_or("missing prd artifact address")?;

    // Simulate missing remote artifact (e.g., recreated repo / deleted artifact).
    github.delete_artifact(REPO, issue_num, stale_addr)?;
    work.write_artifact(&fixture.project, &slug, "prd", "second draft")?;
    let head = instrukt_core::ids::CommitSha::parse(
        repo::git(&fixture.project.root, ["rev-parse", "HEAD"])?.trim(),
    )?;
    let delivered = work.deliver(&fixture.project, &slug, &head)?;

    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue = github.issue(REPO, issue_num)?.ok_or("missing issue")?;
    assert_eq!(issue["state"].as_str(), Some("closed"));
    assert_eq!(issue["state_reason"].as_str(), Some("completed"));

    let shown = work.show(&fixture.project, &TodoAddress::exact(&delivered.value))?;
    assert_eq!(shown.reflection, ReflectionStatus::Reflected);
    let prd = shown.record.artifact("prd").ok_or("missing local prd")?;
    let new_addr = prd.address.ok_or("missing reconciled prd address")?;
    assert_ne!(new_addr, stale_addr);
    assert_eq!(
        prd.versions.iter().map(|v| v.remote).collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );

    let remote_prds: Vec<_> = github
        .artifacts(REPO, issue_num)?
        .into_iter()
        .filter(|a| a["artifact"]["name"].as_str() == Some("prd"))
        .collect();
    assert_eq!(remote_prds.len(), 1);
    assert_eq!(
        remote_prds[0]["artifact"]["number"].as_u64(),
        Some(new_addr)
    );
    let remote_bodies: Vec<_> = remote_prds[0]["versions"]
        .as_array()
        .ok_or("missing versions")?
        .iter()
        .map(|v| (v["version"].as_u64(), v["body"].as_str()))
        .collect();
    assert_eq!(
        remote_bodies,
        vec![
            (Some(2), Some("second draft")),
            (Some(1), Some("first draft"))
        ]
    );
    Ok(())
}

#[test]
fn missing_remote_artifact_readdresses_existing_artifact_by_name_without_duplicates()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("stale-artifact-readdress")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    work.write_artifact(&fixture.project, &slug, "prd", "first draft")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue_num = fixture.show_issue(&work, &slug)?;
    let stale_addr = work
        .show(&fixture.project, &address)?
        .record
        .artifact("prd")
        .and_then(|a| a.address)
        .ok_or("missing prd artifact address")?;

    // Replace the remote artifact at a different address that already carries v1.
    github.delete_artifact(REPO, issue_num, stale_addr)?;
    let existing_addr =
        github.seed_artifact(REPO, issue_num, "generic", "prd", &["first draft"])?;
    assert_ne!(existing_addr, stale_addr);

    work.write_artifact(&fixture.project, &slug, "prd", "second draft")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let shown = work.show(&fixture.project, &address)?;
    assert_eq!(shown.reflection, ReflectionStatus::Reflected);
    let prd = shown.record.artifact("prd").ok_or("missing local prd")?;
    assert_eq!(prd.address, Some(existing_addr));
    assert_eq!(
        prd.versions.iter().map(|v| v.remote).collect::<Vec<_>>(),
        vec![Some(1), Some(2)]
    );

    let remote_prds: Vec<_> = github
        .artifacts(REPO, issue_num)?
        .into_iter()
        .filter(|a| a["artifact"]["name"].as_str() == Some("prd"))
        .collect();
    assert_eq!(remote_prds.len(), 1);
    assert_eq!(
        remote_prds[0]["artifact"]["number"].as_u64(),
        Some(existing_addr)
    );
    let remote_bodies: Vec<_> = remote_prds[0]["versions"]
        .as_array()
        .ok_or("missing versions")?
        .iter()
        .map(|v| (v["version"].as_u64(), v["body"].as_str()))
        .collect();
    assert_eq!(
        remote_bodies,
        vec![
            (Some(2), Some("second draft")),
            (Some(1), Some("first draft"))
        ]
    );

    // Subsequent writes PATCH the persisted re-addressed artifact directly without hitting stale_addr.
    github.clear_requests()?;
    work.write_artifact(&fixture.project, &slug, "prd", "third draft")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let stale_path = format!("/repos/{REPO}/issues/{issue_num}/artifacts/{stale_addr}");
    assert!(
        github.requests_to("PATCH", &stale_path)?.is_empty(),
        "must not retry stale address after reconciliation persisted"
    );
    let new_path = format!("/repos/{REPO}/issues/{issue_num}/artifacts/{existing_addr}");
    assert_eq!(github.requests_to("PATCH", &new_path)?.len(), 1);
    Ok(())
}

#[test]
fn missing_remote_artifact_reconciles_fully_confirmed_siblings_without_collision()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("stale-confirmed-siblings")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    work.write_artifact(&fixture.project, &slug, "implementation-plan", "plan v1")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    work.write_artifact(&fixture.project, &slug, "implementation-plan", "plan v2")?;
    work.write_artifact(&fixture.project, &slug, "prd", "prd v1")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue_num = fixture.show_issue(&work, &slug)?;
    let before = work.show(&fixture.project, &address)?;
    let old_addrs: Vec<u64> = before
        .record
        .artifacts
        .iter()
        .filter_map(|a| a.address)
        .collect();
    assert_eq!(old_addrs.len(), 3);

    // Simulate a recreated issue that holds no artifacts while `input` and
    // `implementation-plan` are fully confirmed and `prd` gets a new version.
    for addr in old_addrs {
        github.delete_artifact(REPO, issue_num, addr)?;
    }
    work.write_artifact(&fixture.project, &slug, "prd", "prd v2")?;
    let head = instrukt_core::ids::CommitSha::parse(
        repo::git(&fixture.project.root, ["rev-parse", "HEAD"])?.trim(),
    )?;
    let delivered = work.deliver(&fixture.project, &slug, &head)?;

    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue = github.issue(REPO, issue_num)?.ok_or("missing issue")?;
    assert_eq!(issue["state"].as_str(), Some("closed"));
    assert_eq!(issue["state_reason"].as_str(), Some("completed"));

    let shown = work.show(&fixture.project, &TodoAddress::exact(&delivered.value))?;
    assert_eq!(shown.reflection, ReflectionStatus::Reflected);

    let remote = github.artifacts(REPO, issue_num)?;
    assert_eq!(
        remote.len(),
        3,
        "every artifact must be reconciled onto the issue"
    );
    for artifact in &shown.record.artifacts {
        let local_addr = artifact.address.ok_or("missing local artifact address")?;
        let matching: Vec<_> = remote
            .iter()
            .filter(|a| a["artifact"]["number"].as_u64() == Some(local_addr))
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(
            matching[0]["artifact"]["name"].as_str(),
            Some(artifact.name.as_str()),
            "recorded address {local_addr} must name `{}` on GitHub",
            artifact.name
        );
    }
    let plan_remote = remote
        .iter()
        .find(|a| a["artifact"]["name"].as_str() == Some("implementation-plan"))
        .ok_or("missing reconciled implementation-plan on GitHub")?;
    let plan_bodies: Vec<_> = plan_remote["versions"]
        .as_array()
        .ok_or("missing versions")?
        .iter()
        .map(|v| v["body"].as_str())
        .collect();
    assert_eq!(plan_bodies, vec![Some("plan v2"), Some("plan v1")]);
    Ok(())
}

#[test]
fn recreated_issue_reconciles_all_fully_confirmed_artifacts()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("recreated-issue-confirmed")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    work.write_artifact(&fixture.project, &slug, "implementation-plan", "plan v1")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    work.write_artifact(&fixture.project, &slug, "implementation-plan", "plan v2")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    // Recreate the repository while all artifacts are already confirmed locally.
    github.add_repo(REPO)?;

    assert!(fixture.reflect(&work)?.pending.is_empty());

    let shown = work.show(&fixture.project, &address)?;
    assert_eq!(shown.reflection, ReflectionStatus::Reflected);
    let new_issue = shown.issue.ok_or("missing recreated issue")?;
    let remote = github.artifacts(REPO, new_issue)?;
    assert_eq!(remote.len(), 2);
    for artifact in &shown.record.artifacts {
        let local_addr = artifact.address.ok_or("missing local artifact address")?;
        let found = remote
            .iter()
            .find(|a| a["artifact"]["number"].as_u64() == Some(local_addr))
            .ok_or("recorded address missing on recreated issue")?;
        assert_eq!(
            found["artifact"]["name"].as_str(),
            Some(artifact.name.as_str())
        );
    }

    // Subsequent edits PATCH the reconciled artifact cleanly.
    work.write_artifact(&fixture.project, &slug, "implementation-plan", "plan v3")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let plan_remote = github
        .artifacts(REPO, new_issue)?
        .into_iter()
        .find(|a| a["artifact"]["name"].as_str() == Some("implementation-plan"))
        .ok_or("missing implementation-plan")?;
    let plan_bodies: Vec<_> = plan_remote["versions"]
        .as_array()
        .ok_or("missing versions")?
        .iter()
        .map(|v| v["body"].as_str())
        .collect();
    assert_eq!(
        plan_bodies,
        vec![Some("plan v3"), Some("plan v2"), Some("plan v1")]
    );
    Ok(())
}

#[test]
fn mismatched_artifact_name_at_recorded_address_is_reconciled_instead_of_colliding()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("mismatched-artifact-name")?;
    let address = TodoAddress {
        slug: slug.clone(),
        identity: None,
    };
    fixture.create(&work, &slug)?;
    work.write_artifact(&fixture.project, &slug, "prd", "prd v1")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let issue_num = fixture.show_issue(&work, &slug)?;
    let orig_issue = github.issue(REPO, issue_num)?.ok_or("missing issue")?;
    let orig_title = orig_issue["title"]
        .as_str()
        .ok_or("missing title")?
        .to_owned();
    let orig_body = orig_issue["body"]
        .as_str()
        .ok_or("missing body")?
        .to_owned();

    // Recreate the repository with the same issue number holding an unrelated
    // artifact at #1 (the address locally recorded for `input`) and no #2 (`prd`).
    github.add_repo(REPO)?;
    let seeded_issue = github.seed_issue(
        REPO,
        github::IssueSeed {
            title: orig_title,
            body: orig_body,
            labels: vec!["instrukt".into()],
            ..Default::default()
        },
    )?;
    assert_eq!(seeded_issue, issue_num);
    let other_addr = github.seed_artifact(REPO, issue_num, "generic", "other", &["unrelated"])?;
    assert_eq!(other_addr, 1);

    work.write_artifact(&fixture.project, &slug, "prd", "prd v2")?;
    assert!(fixture.reflect(&work)?.pending.is_empty());

    let shown = work.show(&fixture.project, &address)?;
    assert_eq!(shown.reflection, ReflectionStatus::Reflected);
    let input_addr = shown
        .record
        .artifact("input")
        .and_then(|a| a.address)
        .ok_or("missing reconciled input address")?;
    let prd_addr = shown
        .record
        .artifact("prd")
        .and_then(|a| a.address)
        .ok_or("missing reconciled prd address")?;
    assert_ne!(input_addr, other_addr);
    assert_ne!(prd_addr, other_addr);
    assert_ne!(input_addr, prd_addr);

    let remote = github.artifacts(REPO, issue_num)?;
    let other_remote = remote
        .iter()
        .find(|a| a["artifact"]["number"].as_u64() == Some(other_addr))
        .ok_or("unrelated artifact disappeared")?;
    assert_eq!(other_remote["artifact"]["name"].as_str(), Some("other"));
    let other_bodies: Vec<_> = other_remote["versions"]
        .as_array()
        .ok_or("missing versions")?
        .iter()
        .map(|v| v["body"].as_str())
        .collect();
    assert_eq!(other_bodies, vec![Some("unrelated")]);

    let input_remote = remote
        .iter()
        .find(|a| a["artifact"]["number"].as_u64() == Some(input_addr))
        .ok_or("missing reconciled input on GitHub")?;
    assert_eq!(input_remote["artifact"]["name"].as_str(), Some("input"));

    let prd_remote = remote
        .iter()
        .find(|a| a["artifact"]["number"].as_u64() == Some(prd_addr))
        .ok_or("missing reconciled prd on GitHub")?;
    assert_eq!(prd_remote["artifact"]["name"].as_str(), Some("prd"));
    Ok(())
}

#[test]
fn recreated_issue_without_todo_marker_is_rejected_without_mutating()
-> Result<(), Box<dyn std::error::Error>> {
    const REPO: &str = "fixture/project";
    const UNRELATED_BODY: &str = "Unrelated human issue with no instrukt marker.";
    let fixture = Fixture::new()?;
    let github = &fixture.github;
    let work = fixture.work();
    let slug = TodoSlug::parse("wrong-issue-id")?;
    fixture.create(&work, &slug)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let issue_num = fixture.show_issue(&work, &slug)?;

    // Recreate the repository so the same issue number now belongs to an
    // unrelated issue (different REST id and no matching todo marker).
    github.add_repo(REPO)?;
    let seeded_issue = github.seed_issue(
        REPO,
        github::IssueSeed {
            title: "Unrelated issue".into(),
            body: UNRELATED_BODY.into(),
            labels: Vec::new(),
            ..Default::default()
        },
    )?;
    assert_eq!(seeded_issue, issue_num);

    work.update(
        &fixture.project,
        &slug,
        UpdateRequest {
            hold: Some(ManualHold {
                reason: "waiting".into(),
                needs_human: false,
            }),
            ..Default::default()
        },
        None,
    )?;
    let patches_before = github
        .requests_to("PATCH", &format!("/repos/{REPO}/issues/{issue_num}"))?
        .len();
    let report = fixture.reflect(&work)?;
    assert_eq!(report.pending, vec![slug]);
    let patches_after = github
        .requests_to("PATCH", &format!("/repos/{REPO}/issues/{issue_num}"))?
        .len();
    assert_eq!(
        patches_after, patches_before,
        "identity mismatch without matching todo marker must not PATCH the unrelated issue"
    );
    let remote = github.issue(REPO, issue_num)?.ok_or("missing issue")?;
    assert_eq!(remote["body"].as_str(), Some(UNRELATED_BODY));
    Ok(())
}
