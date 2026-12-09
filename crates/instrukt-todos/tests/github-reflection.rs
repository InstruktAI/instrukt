//! Reflection's shared credentials at Work's HTTP boundary.
#![cfg(test)]
#[path = "support/github/mod.rs"]
pub mod github;

use instrukt_core::{
    config::{
        Env, GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION, RuntimeDeclaration,
        install_runtime_declarations,
    },
    fsx, git,
    home::Home,
    ids::{ProjectSlug, TodoSlug},
};
use instrukt_runner::interfaces::{ProjectRef, Reflection, ReflectionReport, TodoKind};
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
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    url: http://127.0.0.1:1/v1\n    model: test-screener\n"
            ),
        )?;
        let github = github::FakeGitHub::start();
        github.configure_at(home.user_home(), home.root());
        github.add_repo("fixture/project").add_project("fixture", 1);
        let root = dir.path().join("project");
        fsx::create_dir_all(&root)?;
        git::run(&root, ["init", "-q", "-b", "main"])?;
        git::run(&root, ["config", "user.name", "Developer"])?;
        git::run(&root, ["config", "user.email", "dev@example.test"])?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: fixture\nboard: fixture/1\nmodules: {{todos: true}}\ngithub: {{repository: fixture/project}}\n"
            ),
        )?;
        git::run(&root, ["add", "instrukt.yaml"])?;
        git::run(&root, ["commit", "-qm", "initial project"])?;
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

    fn reflect(&self, work: &Work) -> Result<ReflectionReport, Box<dyn std::error::Error>> {
        let mut pass = work.begin_pass(&self.project)?;
        pass.pull_inbound(&Default::default())?;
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
                agent: None,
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
    assert!(github.requests().is_empty());
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(github.issues("fixture/project").len(), 2);
    github.clear_requests();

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
    assert!(github.requests().is_empty());
    // A new invocation starts with no verified App or operation credentials.
    let work = fixture.work();
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(
        github
            .requests_to("POST", "/app/installations/1/access_tokens")
            .len(),
        2
    );
    assert_eq!(github.requests_to("GET", "/app").len(), 1);
    assert_eq!(
        github
            .requests()
            .iter()
            .filter(|r| r.path.starts_with("/apps/"))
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
    let comments = github.comments("fixture/project", 1);
    let artifacts = github.artifacts("fixture/project", 1);
    let before = github.requests().len();
    let written = work.write_artifact(&fixture.project, &slug, "log", "accepted locally")?;
    assert!(matches!(written.reflection, ReflectionStatus::Pending(_)));
    assert_eq!(github.requests().len(), before);
    github.respond_once(
        method,
        endpoint,
        github::CannedResponse {
            status: 200,
            headers: vec![],
            body,
        },
    );
    let work = fixture.work();
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    let before = github.requests().len();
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
    assert_eq!(github.requests().len(), before);
    assert_eq!(github.comments("fixture/project", 1), comments);
    assert_eq!(github.artifacts("fixture/project", 1), artifacts);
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
        );
    };
    let write = |content: &str| work.write_artifact(&fixture.project, &slug, "prd", content);
    let show = || fixture.work().show(&fixture.project, &address);
    let move_grounding = || {
        git::run(
            &fixture.project.root,
            ["commit", "--allow-empty", "-qm", "moved"],
        )
    };
    refuse(
        "POST",
        "/issues/1/artifacts",
        Some("https://docs.github.com/rest/issues/artifacts"),
    );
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
    let attempts = github.requests_to("POST", "/issues/1/artifacts").len();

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
        github.requests_to("POST", "/issues/1/artifacts").len(),
        attempts
    );
    let issue = github.issue(REPO, 1).ok_or("missing reflected issue")?;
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
        github.requests_to("POST", "/issues/1/artifacts").len(),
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
    let endpoint = format!("/issues/1/artifacts/{number}");
    refuse("PATCH", &endpoint, None);
    write(LATER)?;
    assert_eq!(fixture.reflect(&work)?.pending, vec![slug.clone()]);
    let ReflectionStatus::Pending(reason) = &show()?.reflection else {
        return Err("refused artifact was incorrectly marked reflected".into());
    };
    insta::assert_snapshot!(describe(reason), @"GitHub refused artifact `prd` version 5: Validation Failed (IssueArtifact.body: too_long)");
    write(FINAL)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    let patches = github.requests_to("PATCH", &endpoint).len();
    move_grounding()?;
    write(FINAL)?;
    assert!(fixture.reflect(&work)?.pending.is_empty());
    assert_eq!(github.requests_to("PATCH", &endpoint).len(), patches);
    assert_eq!(show()?.reflection, ReflectionStatus::Reflected);
    for content in [FIRST, LATER] {
        assert_eq!(
            github
                .requests()
                .iter()
                .filter(|r| r
                    .path
                    .starts_with("/repos/fixture/project/issues/1/artifacts"))
                .filter(|r| serde_json::from_str::<Value>(&r.body)
                    .is_ok_and(|body| body["body"].as_str() == Some(content)))
                .count(),
            1,
            "refused content sent again: {content}"
        );
    }
    Ok(())
}
