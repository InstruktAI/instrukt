//! Operator read-model for `instrukt events status`: retained state-database
//! facts, admission summary, proposal findings, messaging/service inspection,
//! and merged status JSON.

use instrukt_core::config::{Admitted, Candidate, Configuration};

use super::{
    _demand, _proposals, InstallationError, Report, Request, converge_demand, inspection_error,
    runner_service,
};

/// Read retained transport/activation facts without enabling events or creating groups.
/// `candidate` is what the files admit now, where they admit anything.
fn retained_event_status(
    request: &Request<'_>,
    candidate: Option<&Candidate>,
) -> Result<serde_json::Value, InstallationError> {
    let state = crate::state::RunnerState::new(request.home);
    // What the runner keeps in its state is reported whatever the files say
    // now: an invalid machine layer must not hide why the runner holds on.
    let failures = state
        .read(|conn, path| {
            let mut stmt = conn
                .prepare("SELECT event_id, state, failure FROM procedure_activations WHERE failure IS NOT NULL AND state!='set_aside'")
                .map_err(crate::state::sql(path))?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, String>(0)?,
                        "state": row.get::<_, String>(1)?,
                        "failure": row.get::<_, String>(2)?,
                    }))
                })
                .map_err(crate::state::sql(path))?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(crate::state::sql(path))
        })?
        .unwrap_or_default();
    // What the retained consumers hold whatever the files say now.
    let consumers = crate::consumers::status(request.home);
    let stopped_executions = crate::executions::Executions::new(&state).stopped()?;
    let input_findings = state
        .read(|conn, path| {
            let sql = crate::state::sql(path);
            let mut stmt = conn
                .prepare("SELECT runtime,session,input_id,state,failure,evidence_source,evidence_at FROM runtime_inputs WHERE state='unconfirmed' OR (state='accepted' AND waiting=1 AND failure IS NOT NULL) OR (kind='selection' AND state='pending' AND failure IS NOT NULL) ORDER BY rowid")
                .map_err(&sql)?;
            stmt.query_map([], |row| {
                Ok(serde_json::json!({
                    "session": format!("{}:{}", row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                    "input_id": row.get::<_, String>(2)?,
                    "state": row.get::<_, String>(3)?,
                    "failure": row.get::<_, Option<String>>(4)?,
                    "evidence_source": row.get::<_, Option<String>>(5)?,
                    "evidence_at": row.get::<_, Option<String>>(6)?,
                }))
            })
            .map_err(&sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)
        })?
        .unwrap_or_default();
    let set_aside = state
        .read(|conn, path| {
            let sql = crate::state::sql(path);
            // A mirrored activation and its input account for one retained entry.
            let rows = "SELECT event_id AS id, accepted_at AS at, failure FROM procedure_activations WHERE state='set_aside'
                UNION ALL SELECT i.input_id, i.arrived_at, i.failure FROM runtime_inputs i WHERE i.state='set_aside'
                AND NOT EXISTS (SELECT 1 FROM standing_deliveries d WHERE d.input_id=i.input_id AND d.target=(i.runtime || ':' || i.session) AND d.state='set_aside')";
            let count: u64 = conn
                .query_row(&format!("SELECT count(*) FROM ({rows})"), [], |row| {
                    row.get(0)
                })
                .map_err(&sql)?;
            let mut statement = conn
                .prepare(&format!(
                    "SELECT id,at,failure FROM ({rows}) ORDER BY julianday(at) DESC,id LIMIT ?1"
                ))
                .map_err(&sql)?;
            let recent = statement
                .query_map([crate::inputs::SET_ASIDE_STATUS_LIMIT], |row| {
                    Ok(serde_json::json!({
                        "id": row.get::<_, String>(0)?,
                        "at": row.get::<_, String>(1)?,
                        "failure": row.get::<_, Option<String>>(2)?,
                    }))
                })
                .map_err(&sql)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(sql)?;
            Ok(serde_json::json!({"count": count, "recent": recent}))
        })?
        .unwrap_or_else(|| serde_json::json!({"count": 0, "recent": []}));
    // The runner workers' current failures, while they last: the per-worker
    // failure files under `Home::runner_workers_dir` and `Home::computer_fleet_file`.
    let mut workers: Vec<serde_json::Value> = crate::state::read_worker_failures(request.home)?
        .into_iter()
        .map(crate::state::WorkerFailure::into_json)
        .collect();
    workers.extend(crate::computer_fleet::failure_status(request.home));
    workers.sort_by(|a, b| a["worker"].as_str().cmp(&b["worker"].as_str()));
    // The run loop's last skipped wake, read lock-free from
    // `Home::runner_skipped_wake_file`.
    let skipped_wake =
        crate::state::read_skipped_wake(request.home)?.map(crate::state::SkippedWake::into_json);
    // What the running runner last did with the configuration it admitted:
    // replaced its generation, or kept the one in force, read lock-free from
    // `Home::runner_admission_file`.
    let runner = crate::state::read_runner_admission(request.home)?
        .map(crate::state::RunnerAdmission::into_json);
    let conversations = conversations_status(request, candidate)?;
    let mut status = serde_json::json!({
        "runner": runner,
        "workers": workers,
        "skipped_wake": skipped_wake,
        "activation_failures": failures,
        "consumers": consumers,
        "stopped_executions": stopped_executions,
        "input_findings": input_findings,
        "set_aside": set_aside,
        "conversations": conversations,
    });
    if candidate.is_some_and(|candidate| candidate.generation.thread_retention().is_some()) {
        status["thread_retention"] = serde_json::json!({"enabled": true});
    }
    Ok(status)
}

/// The hosted company's conversations section; while the state database
/// cannot be read the company shows what is unavailable
/// (`project/instrukt/spec/feature/company/conversations`).
fn conversations_status(
    request: &Request<'_>,
    candidate: Option<&Candidate>,
) -> Result<serde_json::Value, InstallationError> {
    let admitted = candidate.map(|candidate| &candidate.generation);
    Ok(request
        .company
        .map(|company| company.status(request.home, request.now, admitted))
        .transpose()
        .map_err(|e| inspection_error("conversations", e))?
        .unwrap_or(serde_json::Value::Null))
}

pub fn events_status(request: &Request<'_>) -> Result<serde_json::Value, InstallationError> {
    let home = request
        .home
        .opened(instrukt_core::home::Opening::Diagnostic);
    let request = &Request {
        home: &home,
        ..request.clone()
    };
    // What the files admit now: each project's admitted modules, the findings
    // of what is left out, or why no generation can be admitted at all. Read
    // once, so that every section of the report tells of the same files.
    let candidate = Admitted::load(request.home);
    let mut status = match retained_event_status(request, candidate.as_ref().ok()) {
        Ok(status) => status,
        Err(InstallationError::State(crate::state::StateError::Db(
            error @ (instrukt_core::state_db::StateDbError::Newer { .. }
            | instrukt_core::state_db::StateDbError::Older { .. }
            | instrukt_core::state_db::StateDbError::Behind { .. }),
        ))) => serde_json::json!({
            "state_database": {"path": home.state_db_file(), "reason": error.to_string()},
            "conversations": conversations_status(request, candidate.as_ref().ok())?,
        }),
        Err(error) => return Err(error),
    };
    let runner = status["runner"].take();
    if let Some(fields) = status.as_object_mut() {
        fields.remove("runner");
    }
    // This computer's own machine ID, as it reads it, for comparison with the
    // other computers; reading creates no ID.
    let computer = instrukt_core::machine::existing_machine_id(request.home)
        .map_err(|e| inspection_error("machine ID", e))?
        .map(|id| id.as_str().to_owned());
    let notification_configured = candidate.as_ref().ok().and_then(|candidate| {
        candidate
            .generation
            .global()
            .runner_notify()
            .ok()
            .map(|notify| {
                matches!(
                    notify,
                    instrukt_core::config::Notify::Command(_)
                        | instrukt_core::config::Notify::Connector(_)
                )
            })
    });
    let admission = match &candidate {
        Ok(candidate) => serde_json::json!({
            "error": null,
            "runner": runner,
            "projects": candidate.generation.projects().iter().map(|project| serde_json::json!({
                "project": project.slug.as_str(),
                "todos": project.todos,
                "events": project.events,
                "history": project.history,
            })).collect::<Vec<_>>(),
            "findings": candidate.findings.iter().map(|finding| serde_json::json!({
                "document": finding.document,
                "key": finding.key,
                "message": finding.message,
            })).collect::<Vec<_>>(),
        }),
        Err(error) => {
            serde_json::json!({"error": error.to_string(), "runner": runner, "projects": [], "findings": []})
        }
    };
    let backup = crate::backup::events_status_json(request.home, request.now);
    let self_update = crate::self_update::events_status_json(request.home);
    let disk_headroom = crate::host_resources::events_status_json(request.home);
    let host_pressure = crate::host_resources::host_pressure_events_status_json(request.home);
    let outside_pull_requests = pending_outside_pull_requests_json(request.home);
    let jailed_runtime = crate::jailed::events_status_json(request.home);
    let github_sweep_only_projects = candidate
        .as_ref()
        .ok()
        .map(github_sweep_only_projects)
        .unwrap_or_default();
    if candidate.is_err() {
        // Nothing read from the full configuration can be shown: what depends
        // on it is absent, while local backup/self-update/disk-headroom standing
        // and the admission error still surface.
        return Ok(merge_status(
            status,
            serde_json::json!({
                "computer": computer,
                "ingress": null,
                "enabled_projects": null,
                "github_sweep_only_projects": null,
                "transport": null,
                "infrastructure": null,
                "findings": [],
                "admission": admission,
                "notification_configured": notification_configured,
                "runner_service": null,
                "backup": backup,
                "self_update": self_update,
                "disk_headroom": disk_headroom,
                "host_pressure": host_pressure,
                "outside_pull_requests": outside_pull_requests,
                "jailed_runtime": jailed_runtime,
            }),
        ));
    }
    let mut report = Report::default();
    if let Ok(candidate) = &candidate {
        _proposals::findings(request, candidate, &mut report);
    }
    let mut inspection = Report::default();
    let demand = _demand::read(request.home, request.cwd, &mut inspection, request.company)
        .map_err(|e| InstallationError::Demand(e.to_string()))?;
    report.findings.extend_from_slice(&inspection.findings);
    let infrastructure = converge_demand(
        &Request {
            check: true,
            scope: super::InstallScope::Events,
            release_docs: None,
            ..request.clone()
        },
        &demand,
        inspection,
    )?;
    // Only the runner service's state is shown: it is read alone, without
    // asking the runtime about anything the status leaves out.
    let mut service = Report::default();
    runner_service(
        &Request {
            check: true,
            scope: super::InstallScope::Conversations,
            ..request.clone()
        },
        &demand,
        &mut service,
    );
    let runner_service = service.runner_service;
    let config = Configuration::load_global(request.home)?;
    let global = config.get(None, request.env)?;
    let configured = global.get(instrukt_core::config::NATS_KEY).is_some();
    let readers = if (demand.events.is_empty() && demand.conversations.is_empty()) || !configured {
        vec![]
    } else {
        let (readers, findings) = crate::consumers::inspect(
            request.home,
            &config,
            !demand.events.is_empty(),
            !demand.conversations.is_empty(),
        )
        .map_err(|e| inspection_error("messaging endpoints", e))?;
        for finding in findings {
            report.finding("NATS", finding);
        }
        readers
    };
    // This computer's own two ingress settings, as it reads them.
    let setting = |key: &str| {
        global
            .get("ingress")
            .and_then(|ingress| ingress.get(key))
            .and_then(serde_yaml_ng::Value::as_str)
            .map(str::to_owned)
    };
    let tunnel = infrastructure
        .tunnel_status
        .clone()
        .unwrap_or(serde_json::Value::Null);
    let ingress_json = if tunnel.is_null() {
        serde_json::json!({"computer": setting("computer"), "reactions": setting("reactions")})
    } else {
        serde_json::json!({"computer": setting("computer"), "reactions": setting("reactions"), "tunnel": tunnel})
    };
    Ok(merge_status(
        status,
        serde_json::json!({
            "computer": computer,
            "ingress": ingress_json,
            "enabled_projects": demand.events,
            "github_sweep_only_projects": github_sweep_only_projects,
            "transport": readers,
            "infrastructure": infrastructure,
            "findings": report.findings,
            "admission": admission,
            "notification_configured": notification_configured,
            "runner_service": runner_service,
            "backup": backup,
            "self_update": self_update,
            "disk_headroom": disk_headroom,
            "host_pressure": host_pressure,
            "outside_pull_requests": outside_pull_requests,
            "jailed_runtime": jailed_runtime,
        }),
    ))
}

/// Lists currently open, undecided, assessed outside pull-request heads
/// awaiting an owner decision so owners see them in `instrukt events status`
/// even when `runner.notify` is unset (`RuntimeDefault`) or `'off'`. Excludes
/// superseded heads, decided PRs, and closed PRs, and never exposes raw private
/// model prose.
fn pending_outside_pull_requests_json(home: &instrukt_core::home::Home) -> serde_json::Value {
    let Ok(Some(db)) = instrukt_core::state_db::StateRead::open(home) else {
        return serde_json::json!([]);
    };
    let Ok(mut stmt) = db.conn().prepare(
        "SELECT o.project, o.pr_number, o.head_sha, o.pr_url, o.screening_flagged,
                json_extract(o.assessment_json, '$.recommendation'), o.notified_at
         FROM outside_pull_requests o
         WHERE o.decision IS NULL
           AND o.assessment_json IS NOT NULL
           AND NOT EXISTS (
               SELECT 1 FROM outside_pull_requests d
               WHERE d.project = o.project AND d.pr_number = o.pr_number
                 AND d.decision IS NOT NULL
           )
           AND NOT EXISTS (
               SELECT 1 FROM outside_pull_requests newer
               WHERE newer.project = o.project AND newer.pr_number = o.pr_number
                 AND newer.head_sha != o.head_sha
                 AND newer.updated_at > o.updated_at
           )
         ORDER BY o.project ASC, o.pr_number ASC, o.updated_at DESC",
    ) else {
        return serde_json::json!([]);
    };
    let state = crate::state::RunnerState::new(home);
    let mut cached_open_by_project: std::collections::BTreeMap<
        String,
        Option<std::collections::BTreeMap<u64, String>>,
    > = std::collections::BTreeMap::new();

    struct PendingRow {
        project: String,
        pr_number: u64,
        head_sha: String,
        pr_url: String,
        screening_flagged: bool,
        recommendation: String,
        notified: bool,
    }
    let candidates: Vec<PendingRow> = match stmt.query_map([], |r| {
        Ok(PendingRow {
            project: r.get(0)?,
            pr_number: r.get::<_, i64>(1)? as u64,
            head_sha: r.get(2)?,
            pr_url: r.get(3)?,
            screening_flagged: r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
            recommendation: r
                .get::<_, Option<String>>(5)?
                .unwrap_or_else(|| "unknown".to_owned()),
            notified: r.get::<_, Option<String>>(6)?.is_some(),
        })
    }) {
        Ok(iter) => iter.filter_map(Result::ok).collect(),
        Err(_) => Vec::new(),
    };

    let mut out = Vec::new();
    for row in candidates {
        let open_heads = cached_open_by_project
            .entry(row.project.clone())
            .or_insert_with(|| load_cached_open_heads(&state, &row.project));
        if let Some(open_map) = open_heads {
            match open_map.get(&row.pr_number) {
                Some(current_head) if current_head == &row.head_sha => {}
                _ => continue,
            }
        }
        out.push(serde_json::json!({
            "project": row.project,
            "pr_number": row.pr_number,
            "head_sha": row.head_sha,
            "pr_url": row.pr_url,
            "screening_flagged": row.screening_flagged,
            "recommendation": row.recommendation,
            "notified": row.notified,
            "door": format!("instrukt review outside show {}", row.pr_number),
        }));
    }
    serde_json::Value::Array(out)
}

fn load_cached_open_heads(
    state: &crate::state::RunnerState,
    project: &str,
) -> Option<std::collections::BTreeMap<u64, String>> {
    let slug = instrukt_core::ids::ProjectSlug::parse(project).ok()?;
    let pulls = crate::review::load_cached_open_pulls(state, &slug).ok()?;
    let mut map = std::collections::BTreeMap::new();
    for pull in pulls {
        if let (Some(num), Some(sha)) = (pull["number"].as_u64(), pull["head"]["sha"].as_str()) {
            map.insert(num, sha.to_owned());
        }
    }
    Some(map)
}

/// Projects admitted for runner work whose GitHub changes cannot arrive on
/// this computer (event platform inactive, or no `webhooks.<domain>` with
/// `verify: github`), so they learn GitHub changes at the sweep
/// (`project/instrukt/spec/feature/runner/event-activation`).
fn github_sweep_only_projects(
    candidate: &instrukt_core::config::Candidate,
) -> Vec<serde_json::Value> {
    let events_active = candidate.generation.events_admitted();
    let mut out = Vec::new();
    for project in candidate.generation.projects() {
        if !project.switched {
            continue;
        }
        let has_github_source = project.config.webhooks().ok().is_some_and(|sources| {
            sources.values().any(|source| {
                source.protocol().ok() == Some(instrukt_core::config::WebhookProtocol::Github)
            })
        });
        if !events_active {
            out.push(serde_json::json!({
                "project": project.slug.as_str(),
                "reason": "event platform is inactive on this computer; GitHub changes are learned at the sweep",
            }));
        } else if !has_github_source {
            out.push(serde_json::json!({
                "project": project.slug.as_str(),
                "reason": "no GitHub webhook source (webhooks.<domain> with verify: github) declared; GitHub changes are learned at the sweep",
            }));
        }
    }
    out
}

fn merge_status(
    mut retained: serde_json::Value,
    mut configured: serde_json::Value,
) -> serde_json::Value {
    if let (Some(retained), Some(configured)) =
        (retained.as_object_mut(), configured.as_object_mut())
    {
        retained.append(configured);
    }
    retained
}
