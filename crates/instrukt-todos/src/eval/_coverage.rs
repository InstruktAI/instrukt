//! Which computers a report or query covers, and how it is made from their
//! answers (`project/instrukt/spec/feature/work/eval-report`, "Computers in a
//! report", and `project/instrukt/spec/feature/work/eval-query`, "Computers
//! and companies"): the whole computer fleet unless computers are named,
//! naming narrowing it to exactly those; every covered computer appears among
//! those whose answer the report holds or as a limitation with the report's
//! reason. A company environment asks no other computer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use instrukt_core::config::{Configuration, Env};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_core::machine::{self, MachineError, MachineId};
use instrukt_core::publication::{PublicationError, PublicationStateError};
use instrukt_runner::computer_fleet::{
    self, CompatibilityRefusal, LastSeen, MAX_DEADLINE, Members, MembersUnread, Outcome,
    OutdatedSide, QueryOptions, QueryRequirements, Unopened,
};
use instrukt_runtime::RuntimeRegistry;
use jiff::Timestamp;

use super::_answer::{ANSWER_FORMAT, Answer, Request, Wording, answer_known, decode};
use super::_pool::{Part, Pooling, pool, under};
use super::_query::query_local;
use super::_query_types::{
    ActivityActionCount, ActivityData, ActivityScopeGroup, BehaviorCounts, BypassesData,
    DocReadCount, DocsData, DocsScopeGroup, DocsWindow, HomeEvalScope, Lens, LensData, QueryFilter,
    QueryResult, QueryScope, RefusalGroupRow, RefusalsData, SummaryData, SummaryModelRow,
    SummaryScopeGroup, SummaryWindow, WorkspacesData,
};
use super::_read::read;
use super::{Inputs, Model, ProjectInput, Report, Tally, minute, outside_range, report};
use crate::activity::{ActionOutcome, GovernedAction, OutcomeCode};
use crate::work::Work;

/// What a report is asked for.
pub struct Asked<'a> {
    pub home: &'a Home,
    pub work: &'a Work,
    /// The project the report is asked from and its checkout, when invoked
    /// inside a git project checkout.
    pub current: Option<(ProjectSlug, PathBuf)>,
    /// The computers named; none means the whole computer fleet.
    pub computers: &'a [MachineId],
    pub since: Option<Timestamp>,
    pub now: Timestamp,
    /// Home-level tenant isolation boundary (company homes never query the fleet).
    pub home_scope: HomeEvalScope,
}

/// What stops a report covering only this computer from being made.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("cannot read which projects this home publishes")]
    Publication(#[source] PublicationStateError),
    #[error("cannot read the recorded eval fingerprints")]
    Fingerprints(#[source] PublicationError),
    #[error("cannot read this computer's identity")]
    Machine(#[source] MachineError),
}

const FLEET_UNREACHABLE: &str = "the fleet could not be reached";
const UNREADABLE: &str = "answering in a form it cannot read";

/// The reason a covered computer has no usable answer, as this report words
/// what the fleet query observed; a refusal is worded from its own fields.
fn reason(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Answered(_) => UNREADABLE.to_owned(),
        Outcome::Unreachable => FLEET_UNREACHABLE.to_owned(),
        Outcome::NotDelivered => "the request could not be delivered".to_owned(),
        Outcome::StoreFailed => "the store failed while its answer was awaited".to_owned(),
        Outcome::NoAnswer => "answering after the wait ends".to_owned(),
        Outcome::Away => "no answer, and not seen running for over five minutes".to_owned(),
        Outcome::Incompatible(refusal) => {
            let why = match refusal {
                CompatibilityRefusal::Protocol {
                    outdated: OutdatedSide::Local,
                    local,
                    peer,
                } => format!(
                    "this computer is outdated (fleet protocol {local}, the computer's {peer})"
                ),
                CompatibilityRefusal::Protocol { local, peer, .. } => {
                    format!("it is outdated (fleet protocol {peer}, this computer's {local})")
                }
                CompatibilityRefusal::MissingCapability { missing } => format!(
                    "it is outdated, lacking the required capabilities {}",
                    missing
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                CompatibilityRefusal::UnreadablePeerMetadata => {
                    "its compatibility metadata cannot be read".to_owned()
                }
            };
            format!("the query was refused as wire-incompatible: {why}")
        }
    }
}

/// The report covering what `asked` names, or the whole computer fleet.
pub fn covering(asked: &Asked<'_>) -> Result<Report, Refused> {
    if matches!(asked.home_scope, HomeEvalScope::Company(_)) {
        let mut limitations = Vec::new();
        if !asked.computers.is_empty() {
            limitations.push(
                "A company environment asks no other computer, so this report covers only this computer."
                    .to_owned(),
            );
        }
        return single(asked, limitations);
    }

    let named = !asked.computers.is_empty();
    // A configuration that cannot be read leaves the fleet unreachable, as
    // a connection that cannot be used does.
    let fleet = Configuration::load_global(asked.home)
        .map_err(|error| tracing::warn!(event = "eval_fleet_unusable", %error))
        .and_then(|config| match computer_fleet::open(&config) {
            Ok(fleet) => Ok(Some(fleet)),
            Err(Unopened::NotConfigured) => Ok(None),
            Err(Unopened::Unusable(error)) => {
                tracing::warn!(event = "eval_fleet_unusable", %error);
                Err(())
            }
        });
    let fleet = match fleet {
        // No cluster endpoint configured: the report covering only this
        // computer, never touching it.
        Ok(None) if !named => return single(asked, Vec::new()),
        Ok(None) => None,
        Ok(Some(fleet)) => Some(fleet),
        Err(()) if !named => return single(asked, vec![only_this(FLEET_UNREACHABLE)]),
        Err(()) => None,
    };
    let own = machine::machine_id(asked.home).map_err(Refused::Machine)?;
    let mut limitations = Vec::new();
    let mut seen: BTreeMap<MachineId, LastSeen> = BTreeMap::new();
    let mut covered: BTreeSet<MachineId> = asked.computers.iter().cloned().collect();
    // Whether the other covered computers can be asked at all.
    let mut reachable = fleet.is_some();
    // With only this computer named, no other computer is asked and the
    // record has nothing to add.
    let others_named = asked.computers.iter().any(|computer| *computer != own);
    // The record as read, which the ask checks each computer against.
    let mut record: Option<Members> = None;
    if let Some(fleet) = fleet.as_ref().filter(|_| !named || others_named) {
        match fleet.members() {
            Ok(read) => {
                let unidentified = read.unidentified;
                if unidentified > 0 {
                    limitations.push(format!(
                        "{unidentified} {} on the fleet membership record name{} no computer identity; nothing was asked of {}.",
                        if unidentified == 1 { "entry" } else { "entries" },
                        if unidentified == 1 { "s" } else { "" },
                        if unidentified == 1 { "it" } else { "them" },
                    ));
                }
                for member in &read.members {
                    if !named {
                        covered.insert(member.computer.clone());
                    }
                    seen.insert(member.computer.clone(), member.last_seen);
                }
                record = Some(read);
            }
            Err(MembersUnread::Unreachable) if !named => {
                return single(asked, vec![only_this(FLEET_UNREACHABLE)]);
            }
            Err(MembersUnread::Unreachable) => reachable = false,
            Err(MembersUnread::Refused) if !named => {
                return single(
                    asked,
                    vec![only_this("the fleet membership record could not be read")],
                );
            }
            Err(MembersUnread::Refused) => {
                limitations.push("The fleet membership record could not be read.".to_owned());
            }
        }
    }
    if !named {
        covered.insert(own.clone());
    }
    let others: Vec<MachineId> = covered.iter().filter(|c| **c != own).cloned().collect();
    if others.is_empty() {
        return single(asked, limitations);
    }
    if let Some(since) = asked.since {
        limitations.insert(0, outside_range(since));
    }
    let request = Request {
        format: ANSWER_FORMAT,
        since: asked.since,
        lens: None,
        window: None,
        project: None,
        model: None,
    };
    // This computer's part is read while the others are awaited; the
    // deadline runs from the ask's start.
    let (own_part, observed) = std::thread::scope(|scope| {
        let own_part = covered.contains(&own).then(|| {
            scope.spawn(|| {
                let reading = read(asked.home, asked.work, asked.current.clone());
                let answer = answer_known(&request, &reading, Wording::Local);
                let non_projects = super::local_non_project_sections(&reading, asked.since);
                (answer, non_projects)
            })
        });
        let observed: BTreeMap<MachineId, Outcome> = match fleet.as_ref().filter(|_| reachable) {
            Some(fleet) => fleet
                .ask_with(
                    computer_fleet::EVALUATION,
                    &others,
                    &request,
                    MAX_DEADLINE,
                    QueryOptions {
                        requirements: QueryRequirements::baseline(),
                        members: record.as_ref(),
                        now: Some(asked.now),
                    },
                )
                .unwrap_or_else(|error| {
                    tracing::warn!(event = "eval_fleet_unasked", %error);
                    others
                        .iter()
                        .map(|computer| (computer.clone(), Outcome::NotDelivered))
                        .collect()
                }),
            None => others
                .iter()
                .map(|computer| (computer.clone(), Outcome::Unreachable))
                .collect(),
        };
        let own_part = own_part.map(|handle| handle.join());
        (own_part, observed)
    });
    let mut parts = Vec::new();
    let mut local_non_projects: Option<(Vec<super::ProjectReport>, Option<super::ProjectReport>)> =
        None;
    match own_part {
        Some(Ok((answer, non_projects))) => {
            parts.push(Part {
                computer: own.clone(),
                this: true,
                answer,
            });
            local_non_projects = Some(non_projects);
        }
        Some(Err(_)) => limitations.push(under(&own, "its own part could not be read.")),
        None => {}
    }
    for (computer, outcome) in observed {
        let unusable = match &outcome {
            Outcome::Answered(body) => match decode(body) {
                Ok(answer) => {
                    parts.push(Part {
                        computer,
                        this: false,
                        answer,
                    });
                    continue;
                }
                Err(error) => {
                    tracing::warn!(event = "eval_answer_unreadable", %computer, %error);
                    UNREADABLE.to_owned()
                }
            },
            other => reason(other),
        };
        let last_seen = match seen.get(&computer) {
            Some(LastSeen::At(at)) => format!("; last seen {}", minute(*at)),
            Some(LastSeen::Unknown) => "; last seen at an unknown time".to_owned(),
            None => String::new(),
        };
        limitations.push(under(&computer, &format!("{unusable}{last_seen}.")));
    }
    let mut made = pool(Pooling {
        parts: &parts,
        current: asked.current.as_ref().map(|(slug, _)| slug),
        limitations,
        since: asked.since,
        now: asked.now,
    });
    if let Some((companies, global)) = local_non_projects {
        made.companies = companies;
        made.global = global;
    }
    Ok(made)
}

/// Evaluates one lens across this computer and (in operator environments, when
/// a cluster endpoint is configured or remote computers are named) the
/// computer fleet. Remote computers contribute aggregate counts only; lists of
/// sessions, individual governed actions, runtime acts, workspaces, and
/// current-window unread snippets come from this computer alone.
pub fn query_covering(
    home: &Home,
    env: &Env,
    work: &Work,
    runtimes: &RuntimeRegistry,
    lens: Lens,
    filter: &QueryFilter,
    now: Timestamp,
) -> QueryResult {
    // Company environments ask no other computer, and `--company` targets
    // company-scoped evidence which never leaves the computer holding it.
    if matches!(filter.home_scope, HomeEvalScope::Company(_)) || filter.company.is_some() {
        let mut local = query_local(home, env, work, runtimes, lens, filter, now);
        if !filter.computers.is_empty() {
            if matches!(filter.home_scope, HomeEvalScope::Company(_)) {
                local.limitations.push(
                    "A company environment asks no other computer, so this answer covers only this computer."
                        .to_owned(),
                );
            } else {
                local.limitations.push(
                    "Company evidence never leaves the computer holding it, so this answer covers only this computer."
                        .to_owned(),
                );
            }
        }
        return local;
    }

    let named = !filter.computers.is_empty();
    let fleet = Configuration::load_global(home)
        .map_err(|error| tracing::warn!(event = "eval_fleet_unusable", %error))
        .and_then(|config| match computer_fleet::open(&config) {
            Ok(fleet) => Ok(Some(fleet)),
            Err(Unopened::NotConfigured) => Ok(None),
            Err(Unopened::Unusable(error)) => {
                tracing::warn!(event = "eval_fleet_unusable", %error);
                Err(())
            }
        });
    let fleet = match fleet {
        Ok(None) if !named => return query_local(home, env, work, runtimes, lens, filter, now),
        Ok(None) => None,
        Ok(Some(fleet)) => Some(fleet),
        Err(()) if !named => {
            let mut local = query_local(home, env, work, runtimes, lens, filter, now);
            local.limitations.push(only_this_query(FLEET_UNREACHABLE));
            return local;
        }
        Err(()) => None,
    };

    let own = match machine::machine_id(home) {
        Ok(id) => id,
        Err(error) => {
            let mut local = query_local(home, env, work, runtimes, lens, filter, now);
            local.limitations.push(format!(
                "Cannot read this computer's identity ({error}), so this answer covers only this computer."
            ));
            return local;
        }
    };

    let mut limitations = Vec::new();
    let mut seen: BTreeMap<MachineId, LastSeen> = BTreeMap::new();
    let mut covered: BTreeSet<MachineId> = filter.computers.iter().cloned().collect();
    let mut reachable = fleet.is_some();
    let others_named = filter.computers.iter().any(|computer| *computer != own);
    let mut record: Option<Members> = None;

    if let Some(fleet) = fleet.as_ref().filter(|_| !named || others_named) {
        match fleet.members() {
            Ok(read) => {
                let unidentified = read.unidentified;
                if unidentified > 0 {
                    limitations.push(format!(
                        "{unidentified} {} on the fleet membership record name{} no computer identity; nothing was asked of {}.",
                        if unidentified == 1 { "entry" } else { "entries" },
                        if unidentified == 1 { "s" } else { "" },
                        if unidentified == 1 { "it" } else { "them" },
                    ));
                }
                for member in &read.members {
                    if !named {
                        covered.insert(member.computer.clone());
                    }
                    seen.insert(member.computer.clone(), member.last_seen);
                }
                record = Some(read);
            }
            Err(MembersUnread::Unreachable) if !named => {
                let mut local = query_local(home, env, work, runtimes, lens, filter, now);
                local.limitations.push(only_this_query(FLEET_UNREACHABLE));
                return local;
            }
            Err(MembersUnread::Unreachable) => reachable = false,
            Err(MembersUnread::Refused) if !named => {
                let mut local = query_local(home, env, work, runtimes, lens, filter, now);
                local.limitations.push(only_this_query(
                    "the fleet membership record could not be read",
                ));
                return local;
            }
            Err(MembersUnread::Refused) => {
                limitations.push("The fleet membership record could not be read.".to_owned());
            }
        }
    }
    if !named {
        covered.insert(own.clone());
    }
    let others: Vec<MachineId> = covered.iter().filter(|c| **c != own).cloned().collect();
    if others.is_empty() {
        let mut local = query_local(home, env, work, runtimes, lens, filter, now);
        local.limitations.extend(limitations);
        return local;
    }

    let request = Request {
        format: ANSWER_FORMAT,
        since: filter.since,
        lens: Some(lens),
        window: filter.window.clone(),
        project: filter.project.clone(),
        model: filter.model.clone(),
    };
    let (local_result, observed) = std::thread::scope(|scope| {
        let local_handle = covered
            .contains(&own)
            .then(|| scope.spawn(|| query_local(home, env, work, runtimes, lens, filter, now)));
        let observed: BTreeMap<MachineId, Outcome> = match fleet.as_ref().filter(|_| reachable) {
            Some(fleet) => fleet
                .ask_with(
                    computer_fleet::EVALUATION,
                    &others,
                    &request,
                    MAX_DEADLINE,
                    QueryOptions {
                        requirements: QueryRequirements::baseline(),
                        members: record.as_ref(),
                        now: Some(now),
                    },
                )
                .unwrap_or_else(|error| {
                    tracing::warn!(event = "eval_fleet_unasked", %error);
                    others
                        .iter()
                        .map(|computer| (computer.clone(), Outcome::NotDelivered))
                        .collect()
                }),
            None => others
                .iter()
                .map(|computer| (computer.clone(), Outcome::Unreachable))
                .collect(),
        };
        let local_result = local_handle.and_then(|h| h.join().ok());
        (local_result, observed)
    });

    let mut remotes = Vec::new();
    for (computer, outcome) in observed {
        let unusable = match &outcome {
            Outcome::Answered(body) => match decode(body) {
                Ok(answer) => {
                    remotes.push((computer, answer));
                    continue;
                }
                Err(error) => {
                    tracing::warn!(event = "eval_answer_unreadable", %computer, %error);
                    UNREADABLE.to_owned()
                }
            },
            other => reason(other),
        };
        let last_seen = match seen.get(&computer) {
            Some(LastSeen::At(at)) => format!("; last seen {}", minute(*at)),
            Some(LastSeen::Unknown) => "; last seen at an unknown time".to_owned(),
            None => String::new(),
        };
        limitations.push(under(&computer, &format!("{unusable}{last_seen}.")));
    }

    merge_fleet_query(local_result, &remotes, lens, filter, limitations, now)
}

/// Pure merge of local lens data with remote computer aggregate answers.
pub(crate) fn merge_fleet_query(
    local: Option<QueryResult>,
    remotes: &[(MachineId, Answer)],
    lens: Lens,
    filter: &QueryFilter,
    mut extra_limitations: Vec<String>,
    now: Timestamp,
) -> QueryResult {
    for (computer, answer) in remotes {
        for lim in &answer.limitations {
            extra_limitations.push(under(computer, lim));
        }
    }

    let mut limitations = Vec::new();
    if let Some(ref l) = local {
        limitations.extend(l.limitations.iter().cloned());
    } else if let Some(since) = filter.since {
        limitations.push(outside_range(since));
    }
    limitations.extend(extra_limitations);

    let data = match lens {
        Lens::Summary => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Summary(s)) => s,
                _ => SummaryData { scopes: Vec::new() },
            };
            LensData::Summary(merge_summary(base, remotes, &mut limitations))
        }
        Lens::Activity => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Activity(a)) => a,
                _ => ActivityData {
                    groups: Vec::new(),
                    entries: Vec::new(),
                },
            };
            limitations.push(
                "Individual governed-action entries reflect this computer alone; other computers contributed grouped counts only."
                    .to_owned(),
            );
            LensData::Activity(merge_activity(base, remotes, &mut limitations))
        }
        Lens::Docs => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Docs(d)) => d,
                _ => DocsData {
                    current_fingerprint: None,
                    scopes: Vec::new(),
                },
            };
            limitations.push(
                "Unread snippet lists reflect this computer's published inventory alone; other computers contributed read counts only."
                    .to_owned(),
            );
            LensData::Docs(merge_docs(base, remotes, &mut limitations))
        }
        Lens::Refusals => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Refusals(r)) => r,
                _ => RefusalsData { groups: Vec::new() },
            };
            LensData::Refusals(merge_refusals(base, remotes, &mut limitations))
        }
        Lens::Bypasses => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Bypasses(b)) => b,
                _ => BypassesData {
                    runtime_activity_available: false,
                    sessions: Vec::new(),
                    sessions_with_no_governed_actions: Vec::new(),
                },
            };
            limitations.push(
                "Per-session bypass lists and runtime acts reflect this computer alone and are not pooled across other computers."
                    .to_owned(),
            );
            LensData::Bypasses(base)
        }
        Lens::Workspaces => {
            let base = match local.map(|r| r.data) {
                Some(LensData::Workspaces(w)) => w,
                _ => WorkspacesData {
                    workspaces: Vec::new(),
                },
            };
            limitations.push(
                "Workspace lists reflect this computer alone and are not pooled across other computers."
                    .to_owned(),
            );
            LensData::Workspaces(base)
        }
    };

    let mut seen = BTreeSet::new();
    limitations.retain(|item| seen.insert(item.clone()));

    QueryResult {
        lens,
        generated: now,
        since: filter.since,
        limitations,
        data,
    }
}

fn merge_summary(
    base: SummaryData,
    remotes: &[(MachineId, Answer)],
    limitations: &mut Vec<String>,
) -> SummaryData {
    struct PooledRow {
        delivery: Tally,
        behavior: BehaviorCounts,
    }
    struct PooledWindow {
        first: Timestamp,
        last: Timestamp,
        changed_by: BTreeSet<(ProjectSlug, CommitSha)>,
        models: BTreeMap<Model, PooledRow>,
    }

    let mut by_scope: BTreeMap<QueryScope, BTreeMap<Option<String>, PooledWindow>> =
        BTreeMap::new();
    for scope_group in base.scopes {
        let win_map = by_scope.entry(scope_group.scope).or_default();
        for w in scope_group.windows {
            let entry = win_map
                .entry(w.fingerprint)
                .or_insert_with(|| PooledWindow {
                    first: w.first,
                    last: w.last,
                    changed_by: BTreeSet::new(),
                    models: BTreeMap::new(),
                });
            entry.first = entry.first.min(w.first);
            entry.last = entry.last.max(w.last);
            entry.changed_by.extend(w.changed_by);
            for row in w.models {
                let slot = entry.models.entry(row.model).or_insert_with(|| PooledRow {
                    delivery: Tally::default(),
                    behavior: BehaviorCounts::default(),
                });
                slot.delivery += &row.delivery;
                slot.behavior.add_assign(&row.behavior);
            }
        }
    }

    for (computer, answer) in remotes {
        let mut missing_behavior = false;
        for proj in &answer.projects {
            let scope = QueryScope::Project(proj.project.clone());
            let win_map = by_scope.entry(scope).or_default();
            for set in &proj.sets {
                for row in &set.models {
                    let entry =
                        win_map
                            .entry(set.fingerprint.clone())
                            .or_insert_with(|| PooledWindow {
                                first: row.first,
                                last: row.last,
                                changed_by: BTreeSet::new(),
                                models: BTreeMap::new(),
                            });
                    entry.first = entry.first.min(row.first);
                    entry.last = entry.last.max(row.last);
                    if !set.order_unknown {
                        entry.changed_by.extend(set.changed_by.iter().cloned());
                    }
                    let slot = entry
                        .models
                        .entry(row.model.clone())
                        .or_insert_with(|| PooledRow {
                            delivery: Tally::default(),
                            behavior: BehaviorCounts::default(),
                        });
                    slot.delivery += &row.tally;
                    match &row.behavior {
                        Some(b) => slot.behavior.add_assign(b),
                        None => missing_behavior = true,
                    }
                }
            }
        }
        if missing_behavior {
            limitations.push(under(computer, "answered without behavior measures."));
        }
    }

    let mut scopes = Vec::new();
    for (scope, windows_map) in by_scope {
        let mut windows: Vec<SummaryWindow> = windows_map
            .into_iter()
            .map(|(fp, pw)| {
                let models = pw
                    .models
                    .into_iter()
                    .map(|(model, pr)| {
                        let refusal_rate = pr.behavior.refusal_rate();
                        let failure_rate = pr.behavior.failure_rate();
                        let ungoverned_first_share = pr.behavior.ungoverned_first_share();
                        SummaryModelRow {
                            model,
                            delivery: pr.delivery,
                            behavior: pr.behavior,
                            refusal_rate,
                            failure_rate,
                            ungoverned_first_share,
                        }
                    })
                    .collect();
                SummaryWindow {
                    fingerprint: fp,
                    first: pw.first,
                    last: pw.last,
                    changed_by: pw.changed_by.into_iter().collect(),
                    process_changed_from_previous: false,
                    model_changed_from_previous: false,
                    models,
                }
            })
            .collect();
        windows.sort_by(|a, b| (a.first, &a.fingerprint).cmp(&(b.first, &b.fingerprint)));
        scopes.push(SummaryScopeGroup { scope, windows });
    }
    SummaryData { scopes }
}

fn merge_activity(
    base: ActivityData,
    remotes: &[(MachineId, Answer)],
    limitations: &mut Vec<String>,
) -> ActivityData {
    let mut grouped: BTreeMap<QueryScope, BTreeMap<GovernedAction, (usize, usize, usize)>> =
        BTreeMap::new();
    for group in base.groups {
        let slot = grouped.entry(group.scope).or_default();
        for c in group.counts {
            let entry = slot.entry(c.action).or_default();
            entry.0 += c.completed;
            entry.1 += c.refused;
            entry.2 += c.failed;
        }
    }
    for (computer, answer) in remotes {
        let Some(counts) = &answer.lens_counts else {
            limitations.push(under(computer, "answered without activity lens counts."));
            continue;
        };
        for group in &counts.activity {
            let slot = grouped.entry(group.scope.clone()).or_default();
            for c in &group.counts {
                let entry = slot.entry(c.action).or_default();
                entry.0 += c.completed;
                entry.1 += c.refused;
                entry.2 += c.failed;
            }
        }
    }
    let groups = grouped
        .into_iter()
        .map(|(scope, actions)| ActivityScopeGroup {
            scope,
            counts: actions
                .into_iter()
                .map(
                    |(action, (completed, refused, failed))| ActivityActionCount {
                        action,
                        completed,
                        refused,
                        failed,
                        total: completed + refused + failed,
                    },
                )
                .collect(),
        })
        .collect();
    ActivityData {
        groups,
        entries: base.entries,
    }
}

fn merge_docs(
    base: DocsData,
    remotes: &[(MachineId, Answer)],
    limitations: &mut Vec<String>,
) -> DocsData {
    let current_fp = base.current_fingerprint.clone();
    let mut unread_by_key: BTreeMap<(QueryScope, Option<String>), Option<Vec<String>>> =
        BTreeMap::new();
    let mut reads_by_scope: BTreeMap<
        QueryScope,
        BTreeMap<Option<String>, BTreeMap<String, usize>>,
    > = BTreeMap::new();
    for group in base.scopes {
        let scope_entry = reads_by_scope.entry(group.scope.clone()).or_default();
        for w in group.windows {
            unread_by_key.insert((group.scope.clone(), w.fingerprint.clone()), w.unread);
            let slot = scope_entry.entry(w.fingerprint).or_default();
            for r in w.reads {
                *slot.entry(r.snippet).or_insert(0) += r.reads;
            }
        }
    }
    for (computer, answer) in remotes {
        let Some(counts) = &answer.lens_counts else {
            limitations.push(under(computer, "answered without docs lens counts."));
            continue;
        };
        let mut unscoped = false;
        for w in &counts.doc_reads {
            let scope = match &w.scope {
                Some(scope @ QueryScope::Project(_)) => scope.clone(),
                // Remote answers never contribute company-scoped evidence.
                Some(QueryScope::Company(_)) => continue,
                Some(QueryScope::Global) => QueryScope::Global,
                None => {
                    unscoped = true;
                    QueryScope::Global
                }
            };
            let slot = reads_by_scope
                .entry(scope)
                .or_default()
                .entry(w.fingerprint.clone())
                .or_default();
            for r in &w.reads {
                *slot.entry(r.snippet.clone()).or_insert(0) += r.reads;
            }
        }
        if unscoped {
            limitations.push(under(
                computer,
                "answered doc counts without project scope.",
            ));
        }
    }
    let scopes = reads_by_scope
        .into_iter()
        .map(|(scope, windows_map)| {
            let windows = windows_map
                .into_iter()
                .map(|(fp, counts)| {
                    let is_current = fp.is_some() && fp == current_fp;
                    let unread = unread_by_key
                        .remove(&(scope.clone(), fp.clone()))
                        .flatten()
                        .map(|list| {
                            list.into_iter()
                                .filter(|id| !counts.contains_key(id))
                                .collect()
                        });
                    let mut reads: Vec<DocReadCount> = counts
                        .into_iter()
                        .map(|(snippet, reads)| DocReadCount { snippet, reads })
                        .collect();
                    reads.sort_by(|a, b| {
                        b.reads
                            .cmp(&a.reads)
                            .then_with(|| a.snippet.cmp(&b.snippet))
                    });
                    DocsWindow {
                        fingerprint: fp,
                        is_current,
                        reads,
                        unread,
                    }
                })
                .collect();
            DocsScopeGroup { scope, windows }
        })
        .collect();
    DocsData {
        current_fingerprint: current_fp,
        scopes,
    }
}

fn merge_refusals(
    base: RefusalsData,
    remotes: &[(MachineId, Answer)],
    limitations: &mut Vec<String>,
) -> RefusalsData {
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    struct RefusalKey {
        scope: QueryScope,
        action: GovernedAction,
        role: Option<String>,
        eval_fingerprint: Option<String>,
        outcome: ActionOutcome,
        code: Option<OutcomeCode>,
    }
    let mut counts: BTreeMap<RefusalKey, usize> = BTreeMap::new();
    for g in base.groups {
        *counts
            .entry(RefusalKey {
                scope: g.scope,
                action: g.action,
                role: g.role,
                eval_fingerprint: g.eval_fingerprint,
                outcome: g.outcome,
                code: g.code,
            })
            .or_insert(0) += g.count;
    }
    for (computer, answer) in remotes {
        let Some(lens_counts) = &answer.lens_counts else {
            limitations.push(under(computer, "answered without refusal lens counts."));
            continue;
        };
        for g in &lens_counts.refusals {
            *counts
                .entry(RefusalKey {
                    scope: g.scope.clone(),
                    action: g.action,
                    role: g.role.clone(),
                    eval_fingerprint: g.eval_fingerprint.clone(),
                    outcome: g.outcome,
                    code: g.code,
                })
                .or_insert(0) += g.count;
        }
    }
    let groups = counts
        .into_iter()
        .map(|(key, count)| RefusalGroupRow {
            scope: key.scope,
            action: key.action,
            role: key.role,
            eval_fingerprint: key.eval_fingerprint,
            outcome: key.outcome,
            code: key.code,
            count,
        })
        .collect();
    RefusalsData { groups }
}

/// A report-level limitation that leaves the report covering only this
/// computer.
fn only_this(reason: &str) -> String {
    let mut reason = reason.to_owned();
    if let Some(first) = reason.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!("{reason}, so this report covers only this computer.")
}

fn only_this_query(reason: &str) -> String {
    let mut reason = reason.to_owned();
    if let Some(first) = reason.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!("{reason}, so this answer covers only this computer.")
}

/// The report covering only this computer: each project's windows in time
/// order, as [`report`] makes them, with `limitations` of its coverage
/// added.
fn single(asked: &Asked<'_>, limitations: Vec<String>) -> Result<Report, Refused> {
    let reading = read(asked.home, asked.work, asked.current.clone());
    reading.published.map_err(Refused::Publication)?;
    let fingerprints = reading.fingerprints.map_err(Refused::Fingerprints)?;
    let projects: Vec<ProjectInput<'_>> = reading
        .projects
        .iter()
        .map(|read| ProjectInput {
            project: read.project.clone(),
            records: &read.records,
            limitations: read
                .limitations
                .iter()
                .map(super::Limitation::local)
                .collect(),
        })
        .collect();
    let (activity, activity_err) = match &reading.activity {
        Ok(snap) => (Some(snap), None),
        Err(error) => (
            None,
            Some(
                super::Limitation::ActivityUnreadable {
                    error: error.clone(),
                }
                .local(),
            ),
        ),
    };
    let mut made = report(Inputs {
        projects: &projects,
        fingerprints: &fingerprints,
        since: asked.since,
        now: asked.now,
        activity,
        runtime_activity_supported: reading.runtime_activity_supported,
        home_scope: &asked.home_scope,
    });
    if let Some(err) = activity_err {
        made.limitations.push(err);
    }
    made.limitations.extend(limitations);
    Ok(made)
}

#[cfg(test)]
mod tests {
    use instrukt_core::ids::ProjectSlug;
    use instrukt_core::machine::MachineId;
    use jiff::Timestamp;

    use super::merge_fleet_query;
    use crate::activity::{ActionOutcome, GovernedAction, OutcomeCode};
    use crate::eval::_answer::{
        ANSWER_FORMAT, Answer, FleetDocWindowCounts, FleetLensCounts, ModelAnswer, ProjectAnswer,
        SetAnswer,
    };
    use crate::eval::_query_types::{
        ActivityActionCount, ActivityData, ActivityEntry, ActivityScopeGroup, BehaviorCounts,
        DocReadCount, DocsData, DocsScopeGroup, DocsWindow, HomeEvalScope, Lens, LensData,
        QueryFilter, QueryResult, QueryScope, RefusalGroupRow, RefusalsData,
    };
    use crate::eval::{Model, Tally};

    fn at(sec: i64) -> Timestamp {
        Timestamp::from_second(1_900_000_000 + sec).unwrap()
    }

    fn machine(c: char) -> MachineId {
        MachineId::parse(&c.to_string().repeat(16)).unwrap()
    }

    fn slug(s: &str) -> ProjectSlug {
        ProjectSlug::parse(s).unwrap()
    }

    fn empty_filter() -> QueryFilter {
        QueryFilter {
            since: None,
            window: None,
            project: None,
            company: None,
            model: None,
            computers: Vec::new(),
            home_scope: HomeEvalScope::Operator,
        }
    }

    #[test]
    fn fleet_activity_pools_counts_only_and_keeps_entries_local() {
        let local = QueryResult {
            lens: Lens::Activity,
            generated: at(100),
            since: None,
            limitations: Vec::new(),
            data: LensData::Activity(ActivityData {
                groups: vec![ActivityScopeGroup {
                    scope: QueryScope::Project(slug("demo")),
                    counts: vec![ActivityActionCount {
                        action: GovernedAction::DocsGet,
                        completed: 2,
                        refused: 0,
                        failed: 0,
                        total: 2,
                    }],
                }],
                entries: vec![ActivityEntry {
                    occurred_at: at(10),
                    scope: QueryScope::Project(slug("demo")),
                    session: Some("t3:local".into()),
                    role: Some("builder".into()),
                    model: Model::Unknown,
                    eval_fingerprint: Some("fp1".into()),
                    action: GovernedAction::DocsGet,
                    subject: Some("a".into()),
                    outcome: ActionOutcome::Completed,
                    code: None,
                    result_ref: None,
                }],
            }),
        };
        let remote = Answer {
            format: ANSWER_FORMAT,
            limitations: Vec::new(),
            projects: Vec::new(),
            lens_counts: Some(FleetLensCounts {
                activity: vec![ActivityScopeGroup {
                    scope: QueryScope::Project(slug("demo")),
                    counts: vec![ActivityActionCount {
                        action: GovernedAction::DocsGet,
                        completed: 3,
                        refused: 1,
                        failed: 0,
                        total: 4,
                    }],
                }],
                doc_reads: Vec::new(),
                refusals: Vec::new(),
            }),
        };
        let merged = merge_fleet_query(
            Some(local),
            &[(machine('b'), remote)],
            Lens::Activity,
            &empty_filter(),
            Vec::new(),
            at(100),
        );
        let LensData::Activity(act) = merged.data else {
            panic!("expected activity");
        };
        assert_eq!(act.groups.len(), 1);
        assert_eq!(act.groups[0].counts[0].completed, 5);
        assert_eq!(act.groups[0].counts[0].refused, 1);
        assert_eq!(act.groups[0].counts[0].total, 6);
        assert_eq!(act.entries.len(), 1, "entries stay strictly local");
        insta::assert_json_snapshot!("fleet-activity-merge-limitations", merged.limitations);
    }

    #[test]
    fn fleet_docs_and_refusals_pool_counts_and_flag_older_peer_missing_counts() {
        let local_docs = QueryResult {
            lens: Lens::Docs,
            generated: at(100),
            since: None,
            limitations: Vec::new(),
            data: LensData::Docs(DocsData {
                current_fingerprint: Some("fp1".into()),
                scopes: vec![DocsScopeGroup {
                    scope: QueryScope::Project(slug("demo")),
                    windows: vec![DocsWindow {
                        fingerprint: Some("fp1".into()),
                        is_current: true,
                        reads: vec![DocReadCount {
                            snippet: "a".into(),
                            reads: 1,
                        }],
                        unread: Some(vec!["b".into(), "c".into()]),
                    }],
                }],
            }),
        };
        let remote_docs = Answer {
            format: ANSWER_FORMAT,
            limitations: Vec::new(),
            projects: Vec::new(),
            lens_counts: Some(FleetLensCounts {
                activity: Vec::new(),
                doc_reads: vec![FleetDocWindowCounts {
                    scope: Some(QueryScope::Project(slug("demo"))),
                    fingerprint: Some("fp1".into()),
                    reads: vec![DocReadCount {
                        snippet: "b".into(),
                        reads: 2,
                    }],
                }],
                refusals: Vec::new(),
            }),
        };
        let older_peer = Answer {
            format: ANSWER_FORMAT,
            limitations: Vec::new(),
            projects: vec![ProjectAnswer {
                project: slug("demo"),
                limitations: Vec::new(),
                sets: vec![SetAnswer {
                    fingerprint: Some("fp1".into()),
                    changed_by: Vec::new(),
                    order_unknown: false,
                    models: vec![ModelAnswer {
                        model: Model::Human,
                        first: at(1),
                        last: at(2),
                        tally: Tally::default(),
                        behavior: None,
                    }],
                }],
            }],
            lens_counts: None,
        };
        let merged = merge_fleet_query(
            Some(local_docs),
            &[
                (machine('b'), remote_docs),
                (machine('c'), older_peer.clone()),
            ],
            Lens::Docs,
            &empty_filter(),
            Vec::new(),
            at(100),
        );
        let LensData::Docs(docs) = merged.data else {
            panic!("expected docs");
        };
        assert_eq!(docs.scopes.len(), 1);
        assert_eq!(docs.scopes[0].scope, QueryScope::Project(slug("demo")));
        assert_eq!(docs.scopes[0].windows[0].reads.len(), 2);
        assert_eq!(docs.scopes[0].windows[0].unread, Some(vec!["c".to_owned()]));
        insta::assert_json_snapshot!("fleet-docs-older-peer-limitations", merged.limitations);

        let merged_ref = merge_fleet_query(
            Some(QueryResult {
                lens: Lens::Refusals,
                generated: at(100),
                since: None,
                limitations: Vec::new(),
                data: LensData::Refusals(RefusalsData {
                    groups: vec![RefusalGroupRow {
                        scope: QueryScope::Project(slug("demo")),
                        action: GovernedAction::RepoCommit,
                        role: Some("builder".into()),
                        eval_fingerprint: Some("fp1".into()),
                        outcome: ActionOutcome::Refused,
                        code: Some(OutcomeCode::RoleScopeRefused),
                        count: 1,
                    }],
                }),
            }),
            &[
                (
                    machine('b'),
                    Answer {
                        format: ANSWER_FORMAT,
                        limitations: Vec::new(),
                        projects: Vec::new(),
                        lens_counts: Some(FleetLensCounts {
                            activity: Vec::new(),
                            doc_reads: Vec::new(),
                            refusals: vec![RefusalGroupRow {
                                scope: QueryScope::Project(slug("demo")),
                                action: GovernedAction::RepoCommit,
                                role: Some("builder".into()),
                                eval_fingerprint: Some("fp1".into()),
                                outcome: ActionOutcome::Refused,
                                code: Some(OutcomeCode::RoleScopeRefused),
                                count: 2,
                            }],
                        }),
                    },
                ),
                (machine('c'), older_peer),
            ],
            Lens::Refusals,
            &empty_filter(),
            Vec::new(),
            at(100),
        );
        let LensData::Refusals(refs) = merged_ref.data else {
            panic!("expected refusals");
        };
        assert_eq!(refs.groups[0].count, 3);
        insta::assert_json_snapshot!(
            "fleet-refusals-older-peer-limitations",
            merged_ref.limitations
        );
    }

    #[test]
    fn fleet_summary_pools_activity_only_remote_window_and_flags_older_peer() {
        let remote_new = Answer {
            format: ANSWER_FORMAT,
            limitations: Vec::new(),
            projects: vec![ProjectAnswer {
                project: slug("demo"),
                limitations: Vec::new(),
                sets: vec![SetAnswer {
                    fingerprint: Some("fp-remote".into()),
                    changed_by: Vec::new(),
                    order_unknown: false,
                    models: vec![ModelAnswer {
                        model: Model::Reported {
                            model: "anthropic".into(),
                            version: "claude-sonnet".into(),
                        },
                        first: at(10),
                        last: at(20),
                        tally: Tally::default(),
                        behavior: Some(BehaviorCounts {
                            governed_actions: 5,
                            refused_actions: 1,
                            failed_actions: 0,
                            runtime_sessions: Some(2),
                            ungoverned_first_sessions: Some(1),
                        }),
                    }],
                }],
            }],
            lens_counts: None,
        };
        let remote_old = Answer {
            format: ANSWER_FORMAT,
            limitations: Vec::new(),
            projects: vec![ProjectAnswer {
                project: slug("demo"),
                limitations: Vec::new(),
                sets: vec![SetAnswer {
                    fingerprint: Some("fp-remote".into()),
                    changed_by: Vec::new(),
                    order_unknown: false,
                    models: vec![ModelAnswer {
                        model: Model::Reported {
                            model: "anthropic".into(),
                            version: "claude-sonnet".into(),
                        },
                        first: at(5),
                        last: at(15),
                        tally: Tally {
                            todos: 1,
                            stamps: 1,
                            ..Tally::default()
                        },
                        behavior: None,
                    }],
                }],
            }],
            lens_counts: None,
        };
        let merged = merge_fleet_query(
            None,
            &[(machine('b'), remote_new), (machine('c'), remote_old)],
            Lens::Summary,
            &empty_filter(),
            Vec::new(),
            at(100),
        );
        let LensData::Summary(summary) = merged.data else {
            panic!("expected summary");
        };
        assert_eq!(summary.scopes.len(), 1);
        let win = &summary.scopes[0].windows[0];
        assert_eq!((win.first, win.last), (at(5), at(20)));
        assert_eq!(win.models[0].delivery.todos, 1);
        assert_eq!(win.models[0].behavior.governed_actions, 5);
        assert_eq!(win.models[0].behavior.runtime_sessions, Some(2));
        insta::assert_json_snapshot!("fleet-summary-older-peer-limitations", merged.limitations);
    }
}
