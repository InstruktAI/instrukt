//! One release evaluation, shared by pinned CI and nightly branch dispatch.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "isolated contract acceptance test"
)]
#[path = "../support/t3_contract.rs"]
mod release;
use crate::{
    common::{
        self, TestEnv,
        t3_readiness::{IssuedSession, SessionLabel, SessionScope},
    },
    fixtures::t3::FakeT3,
};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_core::home::Home;
use instrukt_runtime::RuntimeAdapter as _;
use serde_json::{Value, json};
use std::{fs, path::Path};

// spec: project/instrukt/spec/feature/runtime/t3-contract UC-TC1
#[test]
fn a_release_and_its_fake_are_checked_without_a_model_account() {
    if let Ok(stage) = std::env::var("T3_CONTRACT_STAGE") {
        let root = std::env::var("T3_CONTRACT_ROOT").unwrap();
        let root = Path::new(&root);
        assert_eq!(
            Home::from_env().unwrap().root(),
            root.join("home/.instrukt"),
            "contract worker requires its disposable Instrukt root"
        );
        assert_eq!(
            std::env::var_os("T3CODE_HOME").map(std::path::PathBuf::from),
            Some(root.join("home/.t3")),
            "contract worker requires its disposable base"
        );
        assert!(
            root.join("runtime-bin/t3")
                .canonicalize()
                .unwrap()
                .starts_with(root),
            "contract worker cannot use an installed T3"
        );
        let result = match stage.as_str() {
            "real" => release::real(root),
            "overlay" => release::overlay(root),
            "fake" => (|| -> anyhow::Result<()> {
                let advertised = release::authenticated_environment()?;
                let readiness = release::readiness()?;
                let adapter =
                    instrukt_runtime_t3::T3::long_lived(instrukt_core::config::Env::from_process());
                release::cli(
                    &["thread", "send", "--", "contract-thread", "-"],
                    Some("contract queued input"),
                )?;
                let mut read_token = release::Token::scoped(&["orchestration:read"])?;
                release::verify_projection_and_family_wire_parity(
                    &read_token.secret,
                    "contract-thread",
                )?;
                read_token.revoke()?;
                let result = release::observe(&adapter, "contract-thread")?;
                let websocket = release::websocket_dispatch(&adapter, "contract-thread")?;
                let shown: Value = serde_json::from_str(&release::cli(
                    &["thread", "show", "--json", "contract-thread"],
                    None,
                )?)?;
                let project_id = shown["thread"]["projectId"].as_str().unwrap();
                let turn_files =
                    release::turn_files_contract(&adapter, root, project_id, "contract-thread")?;
                let native_launch = release::native_launch_contract(root, project_id)?;
                let admission_refusals = release::admission_refusals(root)?;
                let retention = release::retention(&root.join("project"))?;
                let projects = release::project_boundary(&adapter, root, &root.join("project"))?;
                let project_clone =
                    release::project_clone_contract(&adapter, root, &root.join("project"))?;
                let selection_change = release::selection_change_contract(&adapter)?;
                let exhausted_run = release::exhausted_run_contract(&adapter)?;
                let worktree_activity =
                    release::worktree_activity_contract(&adapter, root, &root.join("project"))?;
                let worktree_activity_controls = release::fake_worktree_activity_controls(
                    &adapter,
                    root,
                    &root.join("project"),
                )?;
                let behavioral_activity = release::behavioral_activity(
                    &adapter,
                    &root.join("project"),
                    "contract-thread",
                )?;
                let steering = release::fake_steering(&adapter, root)?;
                // Revoke the leased read token explicitly before finishing the worker stage.
                adapter.shutdown();
                fs::write(
                    root.join("fake.json"),
                    json!({"authenticated_environment":advertised,"admission_refusals":admission_refusals,"adapter":result,"readiness":readiness,"steering":steering,"websocket_dispatch":websocket,"turn_files":turn_files,"native_launch":native_launch,"retention":retention,"projects":projects,"project_clone":project_clone,"selection_change":selection_change,"exhausted_run":exhausted_run,"worktree_activity":worktree_activity,"worktree_activity_controls":worktree_activity_controls,"behavioral_activity":behavioral_activity}).to_string(),
                )?;
                Ok(())
            })(),
            other => Err(anyhow::anyhow!("unknown contract stage: {other}")),
        };
        assert!(result.is_ok(), "{stage} boundary failed: {result:?}");
        return;
    }
    let version = release::VERSION.trim();
    let mut manifest = json!({"version":version,"instrukt_revision":option_env!("GITHUB_SHA"),"upstream_sha":std::env::var("T3_CONTRACT_UPSTREAM_SHA").ok(),"outcome":"failure","operation":"fixture prerequisites","exclusions":["provider execution and successful CLI start","ready-thread consumption and completed-turn relay","provider-generated assistant/reasoning/tool/diff/subagent payloads","authenticated provider quota/account behavior","worktree launch with an opening model turn","a thread change that carries a usage limit, and the accepted continuation of its run"],"fake_operations":{"readiness translation":"not verified","version":"not verified","auth session issue/revoke":"not verified","thread list/show":"not verified","thread send":"not verified","thread start":"provider-dependent success path unverified","consume/finish":"provider-entry/completion fixture control, not live verified","fault flags":"fault injection, not vendor behavior","worktree preparation":"fixture control: a new-worktree launch answers preparing and T3 finishes only at the test's explicit step, never on reads; completed preparation is not live verified"}});
    manifest["original_code_revision"] = json!(std::env::var("T3_CONTRACT_ORIGINAL_REVISION").ok());
    manifest["candidate_inputs"] = std::env::var("T3_CONTRACT_CANDIDATE_INPUTS")
        .ok()
        .map(|input| {
            serde_json::from_str::<Value>(&input).expect("candidate input provenance JSON")
        })
        .unwrap_or(Value::Null);
    let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut env = TestEnv::new();
        manifest["operation"] = json!("release acquisition/checksum");
        let binary = release::download(&env, version).expect("release acquisition and checksum");
        manifest["release"] =
            serde_json::from_slice(&fs::read(env.path("release.json")).unwrap()).unwrap();
        fs::remove_file(env.path("runtime-bin/t3")).unwrap();
        std::os::unix::fs::symlink(&binary, env.path("runtime-bin/t3")).unwrap();
        let t3_base = env.home().join(".t3");
        env.set_env("T3CODE_HOME", t3_base.to_str().unwrap());
        env.set_env("T3CODE_NO_BROWSER", "true");
        env.set_env("T3CODE_TELEMETRY_ENABLED", "false");
        let project = env.git_repo("project");
        project.write(
            "instrukt.yaml",
            &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: contract\n"),
        );
        project.commit("feat: disposable contract project");
        fs::create_dir_all(env.instrukt_home()).unwrap();
        fs::write(
            env.instrukt_home().join("instrukt.yaml"),
            "schema_version: 19\nrunner: {runtime: t3}\nmodules: {history: true}\n",
        )
        .unwrap();
        let mut overlay_env = TestEnv::new();
        release::stage_binary(&binary, &overlay_env).expect("overlay release binary");
        let overlay_t3_base = overlay_env.home().join(".t3");
        overlay_env.set_env("T3CODE_HOME", overlay_t3_base.to_str().unwrap());
        overlay_env.set_env("T3CODE_NO_BROWSER", "true");
        overlay_env.set_env("T3CODE_TELEMETRY_ENABLED", "false");
        let overlay_project = overlay_env.git_repo("project");
        overlay_project.write(
            "instrukt.yaml",
            &format!("schema_version: {PROJECT_SCHEMA_VERSION}\nproject: contract\n"),
        );
        overlay_project.commit("feat: disposable overlay contract project");
        // The owner of `docs/system/` the overlay-link check publishes.
        crate::fixtures::documented::project(
            &overlay_env,
            "docs-owner",
            &[
                (
                    "docs/system/index.yaml",
                    "compression: off\nexpanded:\n  - system/policy/contract\n".to_owned(),
                ),
                (
                    "docs/system/policy/contract.md",
                    crate::fixtures::documented::snippet(
                        "policy",
                        "Contract",
                        "The contract check's doctrine.",
                        "",
                        &[],
                        "Every agent reads this.\n",
                    ),
                ),
            ],
        );
        fs::create_dir_all(overlay_env.instrukt_home()).unwrap();
        fs::write(
            overlay_env.instrukt_home().join("instrukt.yaml"),
            "schema_version: 19\nrunner: {runtime: t3}\n",
        )
        .unwrap();
        manifest["operation"] =
            json!("real CLI, readiness, projection, input and overlay-link boundaries");
        let real_command = release::worker_command(&env, "real", &env.path("")).unwrap();
        let overlay_command =
            release::worker_command(&overlay_env, "overlay", &overlay_env.path("")).unwrap();
        let (real_result, overlay_result) = std::thread::scope(|scope| {
            let real_handle = scope.spawn(|| release::run_worker(real_command, "real"));
            let overlay_handle = scope.spawn(|| release::run_worker(overlay_command, "overlay"));
            (
                real_handle.join().expect("real contract worker thread"),
                overlay_handle
                    .join()
                    .expect("overlay contract worker thread"),
            )
        });
        if let Ok(bytes) = fs::read(env.path("release.json")) {
            manifest["release"] = serde_json::from_slice(&bytes).expect("actual release evidence");
        }
        manifest["worker_failures"] = json!({
            "real": real_result.as_ref().err().map(|error| format!("{error:#}")),
            "overlay": overlay_result.as_ref().err().map(|error| format!("{error:#}"))
        });
        match (real_result, overlay_result) {
            (Ok(()), Ok(())) => {}
            (Err(real_err), Ok(())) => {
                manifest["operation"] =
                    json!("real CLI, readiness, projection and input boundaries");
                panic!("real boundary failed: {real_err:?}");
            }
            (Ok(()), Err(overlay_err)) => {
                manifest["operation"] = json!("real overlay-link boundaries");
                panic!("overlay boundary failed: {overlay_err:?}");
            }
            (Err(real_err), Err(overlay_err)) => {
                panic!(
                    "real and overlay boundaries failed:\nreal: {real_err:?}\noverlay: {overlay_err:?}"
                );
            }
        }
        let real: Value =
            serde_json::from_slice(&fs::read(env.path("real.json")).unwrap()).unwrap();
        if real["retention"]["purge_qualified"] == true {
            let bytes = fs::read(env.path("purge-timing.json")).unwrap();
            manifest["native_cleanup_timing"] = serde_json::from_slice(&bytes).unwrap();
        }
        // Keep native evidence even if a later fake comparison fails.
        manifest["retention"] = real["retention"].clone();
        let overlay_links: Value =
            serde_json::from_slice(&fs::read(overlay_env.path("overlay.json")).unwrap()).unwrap();
        let mut fake_env = TestEnv::new();
        let fake_base = fake_env.home().join(".t3");
        fake_env.set_env("T3CODE_HOME", fake_base.to_str().unwrap());
        let fake = FakeT3::create(&fake_env);
        fake.release(&format!("t3 v{version}"));
        common::t3_readiness::update(&fake_env, |value| {
            value["providers"] = real["readiness"]["providers"].clone();
            value["environment"] = real["authenticated_environment"].clone();
            value["environment"]["environmentId"] = json!("fake-contract-environment");
        });
        let project = fake_env.git_repo("project");
        project.commit("feat: fake boundary project");
        fake.register_project(
            project.path(),
            real["fixture"]["thread"]["projectId"].as_str().unwrap(),
        );
        fake.seed(
            "contract-thread",
            project.path(),
            "contract · instrukt:contract",
            "contract deferred input",
        );
        for (name, value) in real["fixture"]["thread"].as_object().unwrap() {
            fake.change("contract-thread", name, value.clone());
        }
        fake.change(
            "contract-thread",
            "messages",
            real["fixture"]["messages"].clone(),
        );
        // Migrate the fake projection schema before any thread projection so
        // `orchestration_v2_projection_messages.updated_at` is populated for every row.
        fake.migrate_projection();
        // Worktree-activity fixture threads matching the real worker's setup.
        let fake_idle_wt = fake_env.path("wt-idle");
        let fake_active_wt = fake_env.path("wt-active");
        fs::create_dir_all(&fake_idle_wt).unwrap();
        fs::create_dir_all(&fake_active_wt).unwrap();
        fake.seed(
            release::WORKTREE_IDLE_THREAD,
            project.path(),
            "contract wt idle",
            "",
        );
        fake.change(release::WORKTREE_IDLE_THREAD, "messages", json!([]));
        fake.set_status(release::WORKTREE_IDLE_THREAD, "idle");
        fake.change(
            release::WORKTREE_IDLE_THREAD,
            "worktreePath",
            json!(fake_idle_wt),
        );
        fake.change(
            release::WORKTREE_IDLE_THREAD,
            "branch",
            json!("contract/wt-idle"),
        );
        fake.project(&fake_env, release::WORKTREE_IDLE_THREAD);

        fake.seed(
            release::WORKTREE_ACTIVE_THREAD,
            project.path(),
            "contract wt active",
            "contract wt active input",
        );
        fake.set_status(release::WORKTREE_ACTIVE_THREAD, "preparing");
        fake.change(
            release::WORKTREE_ACTIVE_THREAD,
            "providerInstanceId",
            json!("codex"),
        );
        fake.change(
            release::WORKTREE_ACTIVE_THREAD,
            "worktreePath",
            json!(fake_active_wt),
        );
        fake.change(
            release::WORKTREE_ACTIVE_THREAD,
            "branch",
            json!("contract/wt-active"),
        );
        fake.project(&fake_env, release::WORKTREE_ACTIVE_THREAD);

        // The retention fixture thread: settled long enough ago and opened
        // since, through the fake's controls for what the release reaches
        // with management commands.
        fake.next_thread_id(release::RETENTION_THREAD);
        let retained = fake.developer_starts_in(project.path());
        fake.settle_at(&retained, "2026-11-10T12:00:00Z");
        fake.opened_at(&retained, "2026-11-10T12:30:00Z");
        if real["retention"]["purge_qualified"] == true {
            fake.seed(
                release::RETENTION_EXTERNAL,
                project.path(),
                "external deletion",
                "",
            );
            for (id, side) in [
                (release::RETENTION_SIDE, true),
                (release::RETENTION_FORK, false),
            ] {
                fake.seed(id, project.path(), "contract fork", "");
                fake.change(id, "messages", json!([]));
                fake.settle_at(id, "2026-11-10T12:00:00Z");
                fake.fork_from(id, &retained, side);
            }
        }
        manifest["operation"] =
            json!("fake readiness, queued input, transcript and steering boundaries");
        let fake_result = release::worker(&fake_env, "fake", &fake_env.path(""));
        manifest["worker_failures"]["fake"] =
            json!(fake_result.as_ref().err().map(|error| format!("{error:#}")));
        fake_result.unwrap();
        let mut live_reads = 0usize;
        let mut project_snapshots = 0usize;
        for entry in fs::read_dir(fake_env.path("t3-readiness/tokens")).unwrap() {
            let token = IssuedSession::read(&entry.unwrap().path());
            match token.label {
                SessionLabel::LiveRead => {
                    assert_eq!(token.scope, SessionScope::Read);
                    assert!(token.revoked, "leased live-read session must be revoked");
                    live_reads += 1;
                }
                SessionLabel::ProjectSnapshot => {
                    assert_eq!(token.scope, SessionScope::Read);
                    assert!(
                        token.revoked,
                        "one-shot project-snapshot session must be revoked"
                    );
                    project_snapshots += 1;
                }
                _ => {}
            }
        }
        assert_eq!(
            live_reads, 1,
            "multi-read contract phases must reuse one leased instrukt-live-read session"
        );
        assert_eq!(
            project_snapshots, 1,
            "only the intentional one-shot project check may issue instrukt-project-snapshot"
        );
        let emulated: Value =
            serde_json::from_slice(&fs::read(fake_env.path("fake.json")).unwrap()).unwrap();
        manifest["controlled_admission_refusals"] = emulated["admission_refusals"].clone();
        manifest["operation"] = json!("fake persisted input/run relationship comparison");
        assert!(
            real["adapter"]["relationships"] == emulated["adapter"]["relationships"],
            "fake persisted input/run relationships differ"
        );
        manifest["operation"] = json!("project snapshot, project add and ancestor-only launch");
        assert_eq!(real["projects"], emulated["projects"]);
        manifest["projects"] = real["projects"].clone();
        manifest["fake_operations"]["project add/snapshot"] = json!(
            "compared check, ensure with the title T3 gives a root and a company home's repository-name title, duplicate refusal, reuse and ancestor-only pending launch"
        );
        manifest["operation"] = json!("selection change of a live thread");
        assert_eq!(
            real["selection_change"]["idle_other_instance"]["instanceId"],
            "claudeAgent"
        );
        assert_eq!(real["selection_change"], emulated["selection_change"]);
        manifest["selection_change"] = real["selection_change"].clone();
        manifest["fake_operations"]["thread.model-selection.set"] = json!(
            "compared an idle thread taking another instance, model and options, a change within the instance while a run is active, the refusal of another instance while a run is active and its replay for the same command ID, and the refusals of an unknown instance and a missing thread; the handover of the conversation at the next turn needs a provider and is not live verified"
        );
        manifest["operation"] = json!("thread changes and the continuation of a run");
        assert_eq!(
            real["exhausted_run"],
            json!({
                "missing_family_threads": [],
                "threads_sent_first": false,
                "caught_up_before_change": true,
                "change_after_head": true,
                "null_failure_class": true,
                "change_sent_again": false,
                "watch_reports_gap": [true],
                "continuation_refused": {
                    "tag": "Failure",
                    "name": "OrchestratorDispatchError",
                    "detail": "This thread can no longer be resumed from that run.",
                },
            })
        );
        assert_eq!(real["exhausted_run"], emulated["exhausted_run"]);
        manifest["exhausted_run"] = real["exhausted_run"].clone();
        manifest["fake_operations"]["orchestration.subscribeShell"] = json!(
            "compared a subscription after the newest event, which catches up without sending the threads, then sends a thread's change once with its sequence and null failure class; a change that carries a usage limit needs a provider and is not live verified"
        );
        manifest["fake_operations"]["message.dispatch continuation"] = json!(
            "compared the refusal of a run the thread did not execute, with the selection unchanged; an accepted continuation needs a run a provider ended on its usage limit and is not live verified"
        );
        manifest["operation"] = json!("live worktree_activity observation");
        assert_eq!(
            real["worktree_activity"],
            json!({
                "supports": true,
                "unregistered_idle": true,
                "idle_with_hint": true,
                "idle_without_hint": true,
                "active_with_hint": format!("active:{}", release::WORKTREE_ACTIVE_THREAD),
                "active_without_hint": format!("active:{}", release::WORKTREE_ACTIVE_THREAD),
                "other_worktree_idle": true,
                "missing_hint_idle": true,
                "deleted_idle": true,
            })
        );
        assert_eq!(real["worktree_activity"], emulated["worktree_activity"]);
        manifest["worktree_activity"] = real["worktree_activity"].clone();
        manifest["worktree_activity_controls"] = emulated["worktree_activity_controls"].clone();
        manifest["fake_operations"]["worktree_activity"] = json!(
            "compared unregistered checkout Idle, idle/other/missing-hint/deleted Idle, and active deferred-start Active (with and without hint) on both boundaries; provider-dependent shell signals (pendingRuntimeRequest, pendingBackgroundTasks, blockedOnThreadWait, activityRunStatus, delegated subagents) and fault injection are exercised as fake controls"
        );
        manifest["operation"] = json!("project clone start, tracking, reuse, and retry cooldown");
        assert_eq!(
            real["project_clone"],
            json!({
                "supports": true,
                "id_matches_start": true,
                "under_new_projects_root": true,
                "repeated_same": true,
                "reused_existing_project_id": true,
                "failed_has_reason": true,
                "stayed_failed_within_cooldown": true,
                "retried_after_cooldown": true,
            })
        );
        assert_eq!(real["project_clone"], emulated["project_clone"]);
        manifest["project_clone"] = real["project_clone"].clone();
        manifest["fake_operations"]["project_clone"] = json!(
            "compared projectClone.start, subscribeProjectClones, newProjectsRoot folder placement, existing empty-folder projectId reuse, failure reason, cooldown deferral, and projectClone.retry after cooldown on both boundaries"
        );
        manifest["operation"] = json!("WebSocket queued dispatch, replay, and required fields");
        assert_eq!(real["native_launch"], emulated["native_launch"]);
        manifest["native_launch"] = real["native_launch"].clone();
        assert_eq!(real["websocket_dispatch"], emulated["websocket_dispatch"]);
        manifest["websocket_dispatch"] = real["websocket_dispatch"].clone();
        manifest["operation"] =
            json!("Turn-file upload, claim, delete, replay, and pre-send declared-limit refusal");
        assert_eq!(real["turn_files"], emulated["turn_files"]);
        manifest["turn_files"] = real["turn_files"].clone();
        manifest["fake_operations"]["turn_files"] = json!(
            "compared attachments.createUploadUrl, signed HTTP upload, thread claim on both launch and dispatch, pending-upload deletion limited to issued uploads (preserving an unrelated staged pending upload), identical commandId replay without double-claiming, and pre-send over-80-MiB PNG refusal with zero server uploads or receipts"
        );
        manifest["fake_operations"]["WebSocket dispatch"] = json!(
            "compared queued acceptance, duplicate suppression and rejection of omitted provenance"
        );
        manifest["operation"] =
            json!("production purge admission, fixed-command replay and content cleanup");
        assert_eq!(real["retention"], emulated["retention"]);
        manifest["retention"] = real["retention"].clone();
        manifest["fake_operations"]["thread purge"] = json!(
            "compared production admission, changed-activity/pin refusal, side-chat loss, live-fork content preservation, deleted-source release, derived-identity replay and native attribution after restart and marker-plus-row-absence cleanup; fake cleanup scheduling is synchronous; unsupported platforms earn no purge qualification"
        );
        manifest["fake_operations"]["settle/pin/open"] = json!(
            "fixture controls for what the release reaches with thread.settle, thread.pin and thread.visit; their projection is compared through the production purge boundary"
        );
        manifest["operation"] = json!(
            "behavioral activity source read, purge revision parity, settledness and cursor advancement"
        );
        assert_eq!(real["behavioral_activity"], emulated["behavioral_activity"]);
        assert_eq!(real["behavioral_activity"]["supports"], json!(true));
        assert_eq!(real["behavioral_activity"]["observed_thread"], json!(true));
        assert_eq!(
            real["behavioral_activity"]["observed_idle_thread"],
            json!(true)
        );
        assert_eq!(
            real["behavioral_activity"]["observed_active_thread"],
            json!(true)
        );
        assert_eq!(real["behavioral_activity"]["idle_settled"], json!(true));
        assert_eq!(real["behavioral_activity"]["unchanged_empty"], json!(true));
        if real["retention"]["purge_qualified"] == json!(true) {
            assert_eq!(
                real["behavioral_activity"]["execution_revision_matches_purge"],
                json!(true)
            );
            assert_eq!(
                real["behavioral_activity"]["idle_execution_revision_matches_purge"],
                json!(true)
            );
        }
        manifest["behavioral_activity"] = real["behavioral_activity"].clone();
        manifest["fake_operations"]["behavioral_activity"] = json!(
            "compared capability advertisement, read-only projection observation across contract/idle/active threads, exact execution_revision parity against ThreadPurge::observe, idle/active settledness, empty provider-free acts shape, and idempotent cursor advancement on both boundaries; provider-generated turn_items (command_execution, file_change, file_search, web_search, mcp_tool_call) require live provider execution and are explicitly excluded here and covered by SQLite projection tests"
        );
        let mut observed = real["adapter"].clone();
        let mut fake_observed = emulated["adapter"].clone();
        for value in [&mut observed, &mut fake_observed] {
            value.as_object_mut().unwrap().remove("relationships");
        }
        assert!(
            observed == fake_observed,
            "fake input observation or selected thread metadata differs"
        );
        manifest["operation"] =
            json!("fake readiness translation and revoked-credential denial comparison");
        assert!(
            real["readiness"]["translated"] == emulated["readiness"]["translated"],
            "fake translated readiness profiles differ"
        );
        assert!(
            real["readiness"]["revoked_denied"] == emulated["readiness"]["revoked_denied"],
            "fake revoked credential denial differs"
        );
        observed["input_relationships_compared"] =
            json!(real["adapter"]["relationships"].as_array().unwrap().len());
        manifest["observations"] = observed;
        manifest["readiness"] = json!({"explicitly_unready":real["readiness"]["explicitly_unready"],"translated":real["readiness"]["translated"],"real_revoked_denied":real["readiness"]["revoked_denied"],"fake_revoked_denied":emulated["readiness"]["revoked_denied"]});
        manifest["configured_homes"] = real["configured"].clone();
        manifest["overlay_links"] = overlay_links;
        manifest["steering_fixture"] = emulated["steering"].clone();
        manifest["fake_operations"]["version"] = json!(
            "CLI diagnostic response only; optional purge separately selects the authenticated advertised evaluated pin/platform"
        );
        manifest["fake_operations"]["auth session issue/revoke"] = json!(
            "compared read-scoped acquisition and revoked credential denial on both boundaries; fake signature is fixture-only"
        );
        manifest["fake_operations"]["thread list/show"] = json!(
            "compared fixture listing membership, selected decoded metadata and every bounded transcript field, including text and run relationships"
        );
        manifest["fake_operations"]["thread send"] = json!(
            "compared queued acceptance, transcript visibility and consumed persisted input/run fields"
        );
        manifest["fake_operations"]["readiness translation"] = json!(
            "compared normalized profiles and checked explicit native unready facts against translated unavailability; cause wording is not compared"
        );
        manifest["outcome"] = json!("success");
        manifest["operation"] = json!("complete");
    }));
    if let Some(destination) = std::env::var_os("T3_CONTRACT_REPORT") {
        fs::write(destination, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    }
    if let Err(failure) = checked {
        std::panic::resume_unwind(failure);
    }
}
