//! Live T3 project snapshot HTTP lookup and native thread launch resolution.
use std::path::{Path, PathBuf};

use instrukt_core::config::{AgentSelection, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::SessionRef;
use instrukt_runtime::{
    ExecutionRootCause, ExecutionRootMode, ExecutionRootStatus, LaunchInteractionMode,
    LaunchRuntimeMode, ResolvedLaunchModes, RuntimeEnvironment, RuntimeError, RuntimeStart,
    TurnFile,
};
use serde_json::json;

use super::_rpc::{
    AttachmentsPlacement, OperateOutcome, OperateRpc, Token, operate_rpc_with_files,
};
use super::{Access, Issuing, ReadTokenLease, TIMEOUT, server_endpoint};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LiveProject {
    pub id: String,
    pub root: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
enum ProjectsFetchError {
    Unauthorized,
    Cause(ExecutionRootCause),
}

impl ProjectsFetchError {
    fn into_cause(self) -> ExecutionRootCause {
        match self {
            Self::Unauthorized => ExecutionRootCause::Unreachable,
            Self::Cause(cause) => cause,
        }
    }
}

fn classify_projects_response(
    status: reqwest::StatusCode,
    body: &str,
) -> Result<Vec<LiveProject>, ProjectsFetchError> {
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(ProjectsFetchError::Unauthorized);
    }
    if !status.is_success() {
        return Err(ProjectsFetchError::Cause(ExecutionRootCause::Unreachable));
    }
    parse_live_projects(body).map_err(ProjectsFetchError::Cause)
}

fn root_unavailable(checkout: &Path, cause: ExecutionRootCause) -> RuntimeError {
    RuntimeError::ExecutionRootUnavailable {
        checkout: checkout.to_path_buf(),
        cause,
    }
}

pub(crate) fn canonical_root(path: &Path) -> Option<PathBuf> {
    let mut cur = std::path::absolute(path).ok()?;
    let mut tail = Vec::new();
    while !cur.exists() {
        tail.push(cur.file_name()?.to_os_string());
        if !cur.pop() {
            break;
        }
    }
    let mut base = cur.canonicalize().unwrap_or(cur);
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    Some(base)
}

fn fetch_live_projects(
    endpoint: &url::Url,
    token: &str,
) -> Result<Vec<LiveProject>, ProjectsFetchError> {
    let mut origin = endpoint.clone();
    origin
        .set_scheme("http")
        .map_err(|_| ProjectsFetchError::Cause(ExecutionRootCause::MalformedMetadata))?;
    origin.set_path("/api/projects");
    origin.set_query(None);
    let client = instrukt_outside::http::shared_no_redirect_client().map_err(|error| {
        tracing::warn!(event = "t3_project_snapshot_failed", %error);
        ProjectsFetchError::Cause(ExecutionRootCause::Unreachable)
    })?;
    let url = origin.as_str().to_owned();
    let bearer = format!("Bearer {token}");
    let (status, text) = instrukt_outside::runtime::block_on(async {
        let response = client
            .get(&url)
            .timeout(TIMEOUT)
            .header(reqwest::header::AUTHORIZATION, bearer.as_str())
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
        let status = response.status();
        let text = if status.is_success() {
            response
                .text()
                .await
                .map_err(|error| error.without_url().to_string())?
        } else {
            String::new()
        };
        Ok::<_, String>((status, text))
    })
    .map_err(|error| {
        tracing::warn!(event = "t3_project_snapshot_failed", %error);
        ProjectsFetchError::Cause(ExecutionRootCause::Unreachable)
    })?
    .map_err(|error| {
        tracing::warn!(event = "t3_project_snapshot_failed", %error);
        ProjectsFetchError::Cause(ExecutionRootCause::Unreachable)
    })?;
    if !status.is_success() {
        tracing::warn!(
            event = "t3_project_snapshot_failed",
            error = %format!("HTTP {status}")
        );
    }
    classify_projects_response(status, &text)
}

fn parse_live_projects(text: &str) -> Result<Vec<LiveProject>, ExecutionRootCause> {
    let malformed = ExecutionRootCause::MalformedMetadata;
    let snapshot: serde_json::Value = serde_json::from_str(text).map_err(|_| malformed)?;
    let mut live = Vec::new();
    for project in snapshot["projects"].as_array().ok_or(malformed)? {
        let id = project["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or(malformed)?;
        let root = project["workspaceRoot"].as_str().ok_or(malformed)?;
        let deleted = project.get("deletedAt").ok_or(malformed)?;
        if deleted.is_null() {
            live.push(LiveProject {
                id: id.to_owned(),
                root: root.into(),
            });
        }
    }
    Ok(live)
}

fn exact_project_id_in(
    projects: &[LiveProject],
    checkout: &Path,
) -> Result<Option<String>, RuntimeError> {
    let wanted = canonical_root(checkout)
        .ok_or_else(|| root_unavailable(checkout, ExecutionRootCause::MalformedMetadata))?;
    let mut found = None;
    for project in projects {
        let Some(root) = canonical_root(&project.root) else {
            continue;
        };
        if root == wanted {
            if found.is_some() {
                return Err(root_unavailable(
                    checkout,
                    ExecutionRootCause::DuplicateRoots,
                ));
            }
            found = Some(project);
        }
    }
    Ok(found.map(|project| project.id.clone()))
}

pub(crate) fn exact_project_id(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
    checkout: &Path,
) -> Result<Option<String>, RuntimeError> {
    Listing::read(home, env, lease).project_id(checkout)
}

/// T3's live projects as its server listed them at one moment, or why it
/// could not.
pub(crate) struct Listing(Result<Vec<LiveProject>, ExecutionRootCause>);

impl Listing {
    pub(crate) fn read(home: &Home, env: &Env, lease: Option<&ReadTokenLease>) -> Self {
        Self(live_projects(home, env, lease))
    }

    /// The id of the one project rooted exactly at `checkout`; a listing
    /// that could not be had names its cause for `checkout`.
    fn project_id(&self, checkout: &Path) -> Result<Option<String>, RuntimeError> {
        match &self.0 {
            Ok(projects) => exact_project_id_in(projects, checkout),
            Err(cause) => Err(root_unavailable(checkout, *cause)),
        }
    }

    /// What it says of `root`.
    pub(crate) fn status(&self, root: &Path) -> Result<ExecutionRootStatus, RuntimeError> {
        Ok(ExecutionRootStatus {
            project_id: self.project_id(root)?,
            created: false,
        })
    }

    /// What it says of a `root` T3 was asked to add just before.
    pub(crate) fn added(
        &self,
        root: &Path,
        created: bool,
    ) -> Result<ExecutionRootStatus, RuntimeError> {
        let found = self.status(root)?;
        if found.project_id.is_none() {
            return Err(root_unavailable(root, ExecutionRootCause::AdditionRefused));
        }
        Ok(ExecutionRootStatus { created, ..found })
    }
}

/// The status of each of `roots` from one listing, and from a second one
/// when `mode` had `add` ask T3 for a missing project. Without roots T3 is
/// not asked.
pub(crate) fn execution_roots(
    roots: &[&Path],
    mode: ExecutionRootMode,
    list: impl Fn() -> Listing,
    add: impl Fn(&Path) -> Result<bool, RuntimeError>,
) -> Vec<Result<ExecutionRootStatus, RuntimeError>> {
    if roots.is_empty() {
        return Vec::new();
    }
    let listing = list();
    let mut answers: Vec<_> = roots.iter().map(|root| listing.status(root)).collect();
    if mode == ExecutionRootMode::Check {
        return answers;
    }
    let added: Vec<_> = roots
        .iter()
        .zip(&mut answers)
        .filter(|(_, answer)| matches!(answer, Ok(found) if found.project_id.is_none()))
        .map(|(root, answer)| (root, answer, add(root)))
        .collect();
    if !added.is_empty() {
        let listing = list();
        for (root, answer, created) in added {
            *answer = created.and_then(|created| listing.added(root, created));
        }
    }
    answers
}

/// T3's live projects, as its server lists them now.
fn live_projects(
    home: &Home,
    env: &Env,
    lease: Option<&ReadTokenLease>,
) -> Result<Vec<LiveProject>, ExecutionRootCause> {
    let endpoint = server_endpoint(home, env).map_err(|_| {
        if crate::_t3_home::T3Home::discover(home, env)
            .descriptor()
            .exists()
        {
            ExecutionRootCause::MalformedMetadata
        } else {
            ExecutionRootCause::Unreachable
        }
    })?;
    if let Some(lease) = lease {
        let token = lease
            .get_or_issue(TIMEOUT)
            .map_err(|_| ExecutionRootCause::Unreachable)?;
        return match fetch_live_projects(&endpoint, &token.secret) {
            Err(ProjectsFetchError::Unauthorized) => {
                lease.invalidate_if_matching(&token.secret);
                let fresh = lease
                    .get_or_issue(TIMEOUT)
                    .map_err(|_| ExecutionRootCause::Unreachable)?;
                fetch_live_projects(&endpoint, &fresh.secret)
            }
            fetched => fetched,
        }
        .map_err(ProjectsFetchError::into_cause);
    }
    let token = Token::issue_scoped(
        &Issuing::default(),
        "orchestration:read",
        "instrukt-project-snapshot",
    )
    .map_err(|_| ExecutionRootCause::Unreachable)?;
    let fetched = fetch_live_projects(&endpoint, &token.secret);
    if let Err(cleanup) = token.revoke_quick() {
        tracing::warn!(event = "t3_project_snapshot_token_cleanup_failed", %cleanup);
    }
    fetched.map_err(ProjectsFetchError::into_cause)
}

pub(crate) fn resolve_launch(
    access: Access<'_>,
    input: &RuntimeStart,
    existing: Option<&SessionRef>,
) -> Result<RuntimeStart, RuntimeError> {
    let server = access.admit("orchestration:read", "instrukt-launch-metadata")?;
    let result = (|| {
        let mut request = input.clone();
        if request
            .native_launch
            .as_ref()
            .is_none_or(|launch| launch.project_id.is_empty())
        {
            let projects = fetch_live_projects(&server.endpoint, server.secret())
                .map_err(|err| root_unavailable(&request.checkout, err.into_cause()))?;
            let project_id = exact_project_id_in(&projects, &request.checkout)?
                .ok_or_else(|| root_unavailable(&request.checkout, ExecutionRootCause::Missing))?;
            let launch = request.native_launch.as_mut().ok_or_else(|| {
                launch_error("native IDs must be reserved before metadata acquisition")
            })?;
            launch.project_id = project_id;
        }
        if request.launch_modes.is_none() {
            let modes = if let Some(session) = existing {
                let projection = server
                    .call(
                        "orchestration.getThreadProjection",
                        "thread projection",
                        json!({"threadId": session.id}),
                        TIMEOUT,
                        &mut || Ok(()),
                    )
                    .map_err(|err| err.into_dispatch().into_inner())?;
                let thread = projection
                    .get("thread")
                    .ok_or_else(|| launch_error("missing legacy thread projection"))?;
                if thread["id"].as_str() != Some(session.id.as_str()) {
                    return Err(launch_error(
                        "legacy projection differs from the bound native ID",
                    ));
                }
                if thread["projectId"].as_str()
                    != request
                        .native_launch
                        .as_ref()
                        .map(|launch| launch.project_id.as_str())
                {
                    return Err(launch_error(
                        "legacy native project contradicts retained/resolved project",
                    ));
                }
                ResolvedLaunchModes {
                    runtime: serde_json::from_value(thread["runtimeMode"].clone())
                        .map_err(|e| launch_error(&format!("legacy runtime mode: {e}")))?,
                    interaction: serde_json::from_value(thread["interactionMode"].clone())
                        .map_err(|e| launch_error(&format!("legacy interaction mode: {e}")))?,
                    source: "native legacy thread projection".into(),
                }
            } else {
                let config = server
                    .call(
                        "server.getConfig",
                        "readiness",
                        json!({}),
                        TIMEOUT,
                        &mut || Ok(()),
                    )
                    .map_err(|err| err.into_dispatch().into_inner())?;
                let settings = &config["settings"];
                let project_id = &request
                    .native_launch
                    .as_ref()
                    .ok_or_else(|| launch_error("missing native identity"))?
                    .project_id;
                let effective = settings
                    .pointer(&format!(
                        "/projectSettingsOverrides/{}/defaultRuntimeMode",
                        project_id.replace('~', "~0").replace('/', "~1")
                    ))
                    .unwrap_or(&settings["defaultRuntimeMode"]);
                let mut mode: LaunchRuntimeMode = serde_json::from_value(effective.clone())
                    .map_err(|e| launch_error(&format!("effective runtime mode: {e}")))?;
                let mut source =
                    "native effective project runtime default; standalone default interaction"
                        .to_owned();
                let ceiling = match config.pointer("/managedPolicy/limits/maxRuntimeMode") {
                    Some(value) => serde_json::from_value(value.clone())
                        .map_err(|e| launch_error(&format!("managed runtime ceiling: {e}")))?,
                    None => LaunchRuntimeMode::FullAccess,
                };
                if mode > ceiling {
                    mode = ceiling;
                    source.push_str(
                        "; native caught project-default escalation uses managed ceiling",
                    );
                }
                let selection = request
                    .selection
                    .as_ref()
                    .ok_or_else(|| launch_error("missing model selection"))?;
                let provider = admitted_provider(&config, selection)?;
                if let Some(value) = provider.get("supportedRuntimeModes") {
                    let supported: Vec<LaunchRuntimeMode> =
                        serde_json::from_value(value.clone())
                            .map_err(|e| launch_error(&format!("supported runtime modes: {e}")))?;
                    if !supported.is_empty() && !supported.contains(&mode) {
                        mode = supported
                            .into_iter()
                            .filter(|candidate| *candidate <= mode)
                            .max()
                            .unwrap_or(LaunchRuntimeMode::ApprovalRequired);
                        source.push_str("; native provider inherited-mode adaptation");
                    }
                }
                ResolvedLaunchModes {
                    runtime: mode,
                    interaction: LaunchInteractionMode::Default,
                    source,
                }
            };
            request.launch_modes = Some(modes);
        }
        Ok(request)
    })();
    server.finish("t3_launch_metadata_token_cleanup_failed");
    result
}

/// The native provider instance `selection` names, once its model takes the
/// selection's options.
fn admitted_provider<'a>(
    config: &'a serde_json::Value,
    selection: &AgentSelection,
) -> Result<&'a serde_json::Value, RuntimeError> {
    let provider = config["providers"]
        .as_array()
        .ok_or_else(|| launch_error("missing providers"))?
        .iter()
        .find(|p| p["instanceId"].as_str() == Some(selection.instance.as_str()))
        .ok_or_else(|| launch_error("selected native provider instance missing"))?;
    crate::_t3_options::admit(provider, selection)?;
    Ok(provider)
}

/// The identity of a server, by which linked servers address it, and its name.
pub(crate) fn environment(access: Access<'_>) -> Result<RuntimeEnvironment, RuntimeError> {
    let server = access.admit("orchestration:read", "instrukt-launch-metadata")?;
    let config = server
        .call(
            "server.getConfig",
            "readiness",
            json!({}),
            TIMEOUT,
            &mut || Ok(()),
        )
        .map_err(|err| err.into_dispatch().into_inner());
    server.finish("t3_launch_metadata_token_cleanup_failed");
    let environment = &config?["environment"];
    let text = |field: &str| {
        environment[field]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    Ok(RuntimeEnvironment {
        id: text("environmentId")
            .ok_or_else(|| super::refused("the server names no environment of its own"))?,
        label: text("label"),
    })
}

/// Checks a selection for a live thread as a launch with it is checked.
pub(crate) fn admit_selection(
    access: Access<'_>,
    selection: &AgentSelection,
) -> Result<(), RuntimeError> {
    let server = access.admit("orchestration:read", "instrukt-launch-metadata")?;
    let config = server
        .call(
            "server.getConfig",
            "readiness",
            json!({}),
            TIMEOUT,
            &mut || Ok(()),
        )
        .map_err(|err| err.into_dispatch().into_inner());
    server.finish("t3_launch_metadata_token_cleanup_failed");
    admitted_provider(&config?, selection).map(|_| ())
}

fn launch_error(cause: &str) -> RuntimeError {
    RuntimeError::Failed {
        runtime: "t3".into(),
        operation: "launch".into(),
        detail: cause.into(),
    }
}

pub(crate) fn launch(
    access: Access<'_>,
    payload: serde_json::Value,
    files: &[TurnFile],
) -> Result<serde_json::Value, RuntimeError> {
    let rpc_result = match operate_rpc_with_files(
        OperateRpc {
            access,
            token_label: "instrukt-keyed-launch",
            rpc_tag: "orchestration.launchThread",
            operation: "launch",
            placement: AttachmentsPlacement::InitialMessage,
            cleanup_event: "t3_launch_token_cleanup_failed",
        },
        payload,
        files,
        &mut || Ok(()),
    ) {
        OperateOutcome::PreRpc(error) => return Err(error),
        OperateOutcome::Rpc(result) => result,
    };
    rpc_result.map_err(|error| match error.into_dispatch().into_inner() {
        refused @ RuntimeError::Refused(_) => refused,
        other => launch_error(&other.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use instrukt_runtime::{ExecutionRootCause, ExecutionRootMode, RuntimeError};
    use serde_json::json;

    use super::{
        Listing, LiveProject, ProjectsFetchError, classify_projects_response, exact_project_id_in,
        execution_roots, parse_live_projects,
    };

    fn snapshot_of(roots: &[(&str, &Path, bool)]) -> Vec<LiveProject> {
        let projects: Vec<_> = roots
            .iter()
            .map(|(id, root, deleted)| {
                json!({"id": id, "workspaceRoot": root, "deletedAt": if *deleted { json!("2026-11-01T00:00:00Z") } else { json!(null) }})
            })
            .collect();
        parse_live_projects(&json!({ "projects": projects }).to_string()).unwrap()
    }

    #[test]
    fn exact_project_root_matching_rules() {
        let root = std::env::temp_dir().join(format!(
            "instrukt-runtime-t3-root-test-{}",
            std::process::id()
        ));
        let home = root.join("home");
        let company = home.join(".instrukt/companies/acme");
        instrukt_core::fsx::create_dir_all(&company).unwrap();
        let projects = snapshot_of(&[("home", &home, false), ("acme", &company, false)]);
        assert_eq!(
            exact_project_id_in(&projects, &company).unwrap(),
            Some("acme".to_owned())
        );
        let ancestor_only = snapshot_of(&[("home", &home, false)]);
        assert_eq!(exact_project_id_in(&ancestor_only, &company).unwrap(), None);
        let dup = snapshot_of(&[("one", &company, false), ("two", &company, false)]);
        assert!(matches!(
            exact_project_id_in(&dup, &company),
            Err(RuntimeError::ExecutionRootUnavailable {
                cause: ExecutionRootCause::DuplicateRoots,
                ..
            })
        ));
        let deleted = snapshot_of(&[("gone", &company, true)]);
        assert_eq!(exact_project_id_in(&deleted, &company).unwrap(), None);
        let _ = instrukt_core::fsx::remove_dir_all(&root);
    }

    #[test]
    fn roots_are_answered_from_one_listing_and_a_second_after_an_addition() {
        let (kept, missing) = (Path::new("/srv/kept"), Path::new("/srv/missing"));
        let listings = std::cell::Cell::new(0);
        let list = || {
            listings.set(listings.get() + 1);
            let rows = [("kept", kept, false), ("new", missing, false)];
            Listing(Ok(snapshot_of(&rows[..listings.get()])))
        };
        let refuse = |_: &Path| -> Result<bool, RuntimeError> { panic!("nothing is missing") };

        // No root to ask about: T3 is not asked.
        assert!(execution_roots(&[], ExecutionRootMode::Ensure, list, refuse).is_empty());
        assert_eq!(listings.get(), 0);

        let answers = execution_roots(&[kept, missing], ExecutionRootMode::Ensure, list, |root| {
            assert_eq!(root, missing);
            Ok(true)
        });
        let found: Vec<_> = answers
            .into_iter()
            .map(|answer| {
                answer
                    .map(|status| (status.project_id, status.created))
                    .unwrap()
            })
            .collect();
        assert_eq!(
            found,
            [(Some("kept".into()), false), (Some("new".into()), true)]
        );
        assert_eq!(listings.get(), 2);
    }

    #[test]
    fn classify_projects_response_distinguishes_unauthorized_unreachable_and_malformed() {
        let valid_body = json!({
            "projects": [
                {"id": "proj-1", "workspaceRoot": "/srv/repo", "deletedAt": null},
                {"id": "proj-2", "workspaceRoot": "/srv/gone", "deletedAt": "2026-11-01T00:00:00Z"}
            ]
        })
        .to_string();
        assert_eq!(
            classify_projects_response(reqwest::StatusCode::OK, &valid_body),
            Ok(vec![LiveProject {
                id: "proj-1".into(),
                root: PathBuf::from("/srv/repo"),
            }])
        );
        assert_eq!(
            classify_projects_response(reqwest::StatusCode::UNAUTHORIZED, ""),
            Err(ProjectsFetchError::Unauthorized)
        );
        assert_eq!(
            ProjectsFetchError::Unauthorized.into_cause(),
            ExecutionRootCause::Unreachable
        );
        assert_eq!(
            classify_projects_response(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "oops"),
            Err(ProjectsFetchError::Cause(ExecutionRootCause::Unreachable))
        );
        assert_eq!(
            classify_projects_response(reqwest::StatusCode::OK, "{not-json"),
            Err(ProjectsFetchError::Cause(
                ExecutionRootCause::MalformedMetadata
            ))
        );
    }
}
