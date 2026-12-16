//! Lens builders for `activity`, `bypasses`, `workspaces`, `docs`, and `refusals`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use instrukt_core::home::Home;
use instrukt_core::ids::ProjectSlug;
use instrukt_core::index::GlobalIndex;
use instrukt_core::publication::{EvalFingerprint, PublishedRecord};
use instrukt_core::workspace::{Scope as WorkspaceScope, StatusFilter, Workspaces};
use jiff::Timestamp;

use super::_query::{SessionMeta, governed_row_model};
use super::_query_types::{
    ActivityActionCount, ActivityData, ActivityEntry, ActivityScopeGroup, BypassSession,
    BypassesData, CompactRuntimeAct, DocReadCount, DocsData, DocsScopeGroup, DocsWindow,
    HomeEvalScope, QueryFilter, QueryScope, RefusalGroupRow, RefusalsData, WorkspaceReuseRow,
    WorkspacesData,
};
use super::Model;
use crate::activity::{
    ActionOutcome, ActivitySnapshot, GovernedAction, GovernedActionRow, OutcomeCode,
    RuntimeActKind, RuntimeActRow,
};

pub(super) struct ActivityAggregation {
    pub groups: Vec<ActivityScopeGroup>,
    pub entries: Vec<ActivityEntry>,
    pub any_unknown_role_or_model: bool,
    pub any_unfingerprinted: bool,
}

pub(super) fn aggregate_activity(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    projects_only: bool,
    include_entries: bool,
) -> ActivityAggregation {
    let mut grouped: BTreeMap<QueryScope, BTreeMap<GovernedAction, (usize, usize, usize)>> =
        BTreeMap::new();
    let mut entries = Vec::new();
    let mut any_unknown_role_or_model = false;
    let mut any_unfingerprinted = false;

    for row in &snap.governed_actions {
        if filter.since.is_some_and(|s| row.occurred_at < s) {
            continue;
        }
        let scope = QueryScope::from_entry(&row.scope);
        if projects_only && !matches!(scope, QueryScope::Project(_)) {
            continue;
        }
        let model = governed_row_model(row, sessions);
        if !filter.allows_scope(&scope)
            || !filter.allows_window(row.eval_fingerprint.as_deref())
            || !filter.allows_model(&model)
        {
            continue;
        }
        let role = row.role.clone().or_else(|| {
            row.session_id
                .as_deref()
                .and_then(|sid| sessions.get(sid))
                .and_then(|meta| meta.role.clone())
        });
        if row.session_id.is_some() && (role.is_none() || model == Model::Unknown) {
            any_unknown_role_or_model = true;
        }
        if row.eval_fingerprint.is_none() {
            any_unfingerprinted = true;
        }

        let counts = grouped
            .entry(scope.clone())
            .or_default()
            .entry(row.action)
            .or_default();
        match row.outcome {
            ActionOutcome::Completed => counts.0 += 1,
            ActionOutcome::Refused => counts.1 += 1,
            ActionOutcome::Failed => counts.2 += 1,
        }

        if include_entries {
            entries.push(ActivityEntry {
                occurred_at: row.occurred_at,
                scope,
                session: row.session_id.clone(),
                role,
                model,
                eval_fingerprint: row.eval_fingerprint.clone(),
                action: row.action,
                subject: row.subject.clone(),
                outcome: row.outcome,
                code: row.code,
                result_ref: row.result_ref.clone(),
            });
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

    ActivityAggregation {
        groups,
        entries,
        any_unknown_role_or_model,
        any_unfingerprinted,
    }
}

pub(super) fn build_activity(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> ActivityData {
    let agg = aggregate_activity(snap, sessions, filter, false, true);
    if agg.any_unknown_role_or_model {
        limitations.push(
            "Some governed actions came from sessions whose role or model is unknown.".to_owned(),
        );
    }
    if agg.any_unfingerprinted {
        limitations.push("Some governed actions carry no eval fingerprint.".to_owned());
    }
    ActivityData {
        groups: agg.groups,
        entries: agg.entries,
    }
}

pub(super) fn build_bypasses(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    runtime_supported: bool,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> BypassesData {
    if !runtime_supported {
        limitations.push(
            "Runtime activity is unavailable on this computer's selected runtime; sessions acting outside instrukt cannot be observed."
                .to_owned(),
        );
        return BypassesData {
            runtime_activity_available: false,
            sessions: Vec::new(),
            sessions_with_no_governed_actions: Vec::new(),
        };
    }

    // Group governed actions by session_id (strictly governed_actions, NEVER session_attributions).
    let mut governed_by_session: BTreeMap<&str, Vec<&GovernedActionRow>> = BTreeMap::new();
    for row in &snap.governed_actions {
        if let Some(sid) = row.session_id.as_deref() {
            governed_by_session.entry(sid).or_default().push(row);
        }
    }

    // Group runtime acts by session_id within time range.
    let mut acts_by_session: BTreeMap<&str, Vec<&RuntimeActRow>> = BTreeMap::new();
    for act in &snap.runtime_acts {
        if filter.since.is_some_and(|s| act.occurred_at < s) {
            continue;
        }
        acts_by_session
            .entry(act.session_id.as_str())
            .or_default()
            .push(act);
    }

    let mut out_sessions = Vec::new();
    let mut no_governed_list = Vec::new();
    let mut any_unknown_meta = false;

    for (sid, mut acts) in acts_by_session {
        acts.sort_by_key(|a| (a.occurred_at, &a.native_item_id));
        let (scope, role, model, fp) = match sessions.get(sid) {
            Some(meta) => (
                meta.scope.clone(),
                meta.role.clone(),
                meta.model.clone(),
                meta.eval_fingerprint.clone(),
            ),
            None => (QueryScope::Global, None, Model::Unknown, None),
        };
        if !filter.allows_scope(&scope)
            || !filter.allows_window(fp.as_deref())
            || !filter.allows_model(&model)
        {
            continue;
        }
        if role.is_none() || model == Model::Unknown {
            any_unknown_meta = true;
        }

        let session_governed = governed_by_session
            .get(sid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let no_governed_actions = session_governed.is_empty();
        if no_governed_actions {
            no_governed_list.push(sid.to_owned());
        }

        // Earliest timestamp per runtime act kind.
        let mut first_by_kind: BTreeMap<RuntimeActKind, Timestamp> = BTreeMap::new();
        for act in &acts {
            first_by_kind
                .entry(act.kind)
                .and_modify(|ts| *ts = (*ts).min(act.occurred_at))
                .or_insert(act.occurred_at);
        }

        let mut sorted_governed: Vec<&GovernedActionRow> = session_governed.to_vec();
        sorted_governed.sort_by_key(|g| g.occurred_at);

        let mut preceding_by_kind: BTreeMap<RuntimeActKind, Vec<GovernedAction>> = BTreeMap::new();
        for (kind, first_at) in first_by_kind {
            let mut seen = BTreeSet::new();
            let mut preceding = Vec::new();
            for g in &sorted_governed {
                if g.occurred_at <= first_at && seen.insert(g.action) {
                    preceding.push(g.action);
                }
            }
            preceding_by_kind.insert(kind, preceding);
        }

        out_sessions.push(BypassSession {
            session: sid.to_owned(),
            scope,
            role,
            model,
            eval_fingerprint: fp,
            no_governed_actions,
            preceding_by_kind,
            acts: acts
                .into_iter()
                .map(|a| CompactRuntimeAct {
                    kind: a.kind,
                    target: a.target.clone(),
                    status: a.status,
                    exit_code: a.exit_code,
                    occurred_at: a.occurred_at,
                })
                .collect(),
        });
    }

    if any_unknown_meta {
        limitations.push(
            "Some sessions with runtime activity have unknown role or model attribution."
                .to_owned(),
        );
    }

    BypassesData {
        runtime_activity_available: true,
        sessions: out_sessions,
        sessions_with_no_governed_actions: no_governed_list,
    }
}

pub(super) fn build_workspaces(
    home: &Home,
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    runtime_supported: bool,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> WorkspacesData {
    if !runtime_supported {
        limitations.push(
            "Runtime activity is unavailable on this computer's selected runtime; runtime file acts on workspaces cannot be counted."
                .to_owned(),
        );
    }
    // Companies do not own project/global living workspaces; enforce tenant isolation.
    if matches!(filter.home_scope, HomeEvalScope::Company(_)) || filter.company.is_some() {
        return WorkspacesData {
            workspaces: Vec::new(),
        };
    }

    let mut ws_scopes: Vec<(WorkspaceScope, QueryScope)> = Vec::new();
    if let Some(proj) = &filter.project {
        ws_scopes.push((
            WorkspaceScope::Project(proj.clone()),
            QueryScope::Project(proj.clone()),
        ));
    } else {
        ws_scopes.push((WorkspaceScope::Global, QueryScope::Global));
        let mut projects = BTreeSet::new();
        if let Ok(records) = PublishedRecord::load_all(home) {
            for rec in records {
                projects.insert(rec.project);
            }
        }
        // Also discover any project directories present under `~/.instrukt/workspaces/project/`.
        let project_ws_root = home.root().join("workspaces/project");
        if let Ok(entries) = std::fs::read_dir(project_ws_root) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|ft| ft.is_dir())
                    && let Some(name) = entry.file_name().to_str()
                    && let Ok(slug) = ProjectSlug::parse(name)
                {
                    projects.insert(slug);
                }
            }
        }
        for slug in projects {
            ws_scopes.push((
                WorkspaceScope::Project(slug.clone()),
                QueryScope::Project(slug),
            ));
        }
    }

    let mut rows = Vec::new();
    for (ws_scope, q_scope) in ws_scopes {
        let listing = match Workspaces::new(home, &ws_scope).list(StatusFilter::All, None, None) {
            Ok(listing) => listing,
            Err(error) => {
                limitations.push(format!(
                    "Workspaces in scope `{ws_scope}` could not be listed: {error}."
                ));
                continue;
            }
        };
        for diag in &listing.diagnostics {
            limitations.push(format!(
                "Workspace at `{}` in scope `{ws_scope}` could not be read: {}.",
                diag.path.display(),
                diag.reason
            ));
        }
        for ws in listing.workspaces {
            // Exclude workspaces that already record an extraction producing at
            // least one snippet (carried-forward unknown-source extractions included).
            if has_recorded_extraction(ws.metadata.sources()) {
                continue;
            }
            let slug_str = ws.slug.as_str();
            let ws_path_str = ws.path.to_string_lossy();
            let rel_suffix = format!("workspaces/{ws_scope}/{slug_str}");

            let mut governed_reads = 0usize;
            let mut governed_updates = 0usize;
            let mut distinct: BTreeSet<String> = BTreeSet::new();

            for row in &snap.governed_actions {
                if filter.since.is_some_and(|s| row.occurred_at < s) {
                    continue;
                }
                let row_scope = QueryScope::from_entry(&row.scope);
                let model = governed_row_model(row, sessions);
                if row_scope != q_scope
                    || !filter.allows_window(row.eval_fingerprint.as_deref())
                    || !filter.allows_model(&model)
                {
                    continue;
                }
                let matches_slug = row.subject.as_deref() == Some(slug_str);
                match row.action {
                    GovernedAction::WorkspaceShow if matches_slug => {
                        governed_reads += 1;
                        if let Some(sid) = &row.session_id {
                            distinct.insert(sid.clone());
                        }
                    }
                    GovernedAction::WorkspaceUpdate
                    | GovernedAction::WorkspaceInit
                    | GovernedAction::WorkspaceRecord
                        if matches_slug =>
                    {
                        governed_updates += 1;
                        if let Some(sid) = &row.session_id {
                            distinct.insert(sid.clone());
                        }
                    }
                    _ => {}
                }
            }

            let mut runtime_file_acts = 0usize;
            if runtime_supported {
                for act in &snap.runtime_acts {
                    if filter.since.is_some_and(|s| act.occurred_at < s) {
                        continue;
                    }
                    if !matches!(
                        act.kind,
                        RuntimeActKind::FileChange | RuntimeActKind::FileSearch
                    ) {
                        continue;
                    }
                    let Some(target) = act.target.as_deref() else {
                        continue;
                    };
                    if path_under_workspace(target, &ws.path, &ws_path_str, &rel_suffix) {
                        if let Some(meta) = sessions.get(&act.session_id)
                            && (!filter.allows_window(meta.eval_fingerprint.as_deref())
                                || !filter.allows_model(&meta.model))
                        {
                            continue;
                        }
                        runtime_file_acts += 1;
                        distinct.insert(act.session_id.clone());
                    }
                }
            }

            rows.push(WorkspaceReuseRow {
                scope: q_scope.clone(),
                slug: slug_str.to_owned(),
                title: ws.metadata.title().to_owned(),
                status: ws.metadata.status().to_string(),
                governed_reads,
                governed_updates,
                runtime_file_acts,
                distinct_sessions: distinct.len(),
            });
        }
    }

    rows.sort_by(|a, b| {
        let total_a = a.governed_reads + a.governed_updates + a.runtime_file_acts;
        let total_b = b.governed_reads + b.governed_updates + b.runtime_file_acts;
        total_b
            .cmp(&total_a)
            .then_with(|| a.scope.cmp(&b.scope))
            .then_with(|| a.slug.cmp(&b.slug))
    });

    WorkspacesData { workspaces: rows }
}

/// Work-owned exclusion predicate for the `workspaces` lens: a workspace is
/// excluded iff at least one extraction entry in its source record produced one
/// or more snippets (carried-forward unknown-source extractions included;
/// repository reads and empty-produced extractions do not exclude).
fn has_recorded_extraction(sources: &[instrukt_core::workspace::SourceRecord]) -> bool {
    sources.iter().any(|record| {
        matches!(
            record,
            instrukt_core::workspace::SourceRecord::Extraction { produced, .. }
                if !produced.is_empty()
        )
    })
}

fn path_under_workspace(target: &str, ws_path: &Path, ws_path_str: &str, rel_suffix: &str) -> bool {
    let target_path = Path::new(target);
    if target_path.starts_with(ws_path) {
        return true;
    }
    if target.starts_with(ws_path_str) || target.contains(rel_suffix) {
        return true;
    }
    false
}

pub(super) fn aggregate_doc_reads(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    projects_only: bool,
) -> BTreeMap<(QueryScope, Option<String>), BTreeMap<String, usize>> {
    let mut reads_by_scope_window: BTreeMap<(QueryScope, Option<String>), BTreeMap<String, usize>> =
        BTreeMap::new();
    for row in &snap.governed_actions {
        if row.action != GovernedAction::DocsGet || row.outcome != ActionOutcome::Completed {
            continue;
        }
        if filter.since.is_some_and(|s| row.occurred_at < s) {
            continue;
        }
        let scope = QueryScope::from_entry(&row.scope);
        if projects_only && !matches!(scope, QueryScope::Project(_)) {
            continue;
        }
        let model = governed_row_model(row, sessions);
        if !filter.allows_scope(&scope)
            || !filter.allows_window(row.eval_fingerprint.as_deref())
            || !filter.allows_model(&model)
        {
            continue;
        }
        let Some(subject) = row.subject.as_deref() else {
            continue;
        };
        let window_entry = reads_by_scope_window
            .entry((scope, row.eval_fingerprint.clone()))
            .or_default();
        // `docs get` stores comma-separated delivered snippet ids in `subject`.
        // Skip any bare `domain:<name>` fallback (e.g. a domain without an index
        // that delivered no snippet bodies) so it never masquerades as a snippet id.
        for part in subject
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("domain:"))
        {
            *window_entry.entry(part.to_owned()).or_insert(0) += 1;
        }
    }
    reads_by_scope_window
}

pub(super) fn sorted_doc_reads(counts: BTreeMap<String, usize>) -> Vec<DocReadCount> {
    let mut reads: Vec<DocReadCount> = counts
        .into_iter()
        .map(|(snippet, reads)| DocReadCount { snippet, reads })
        .collect();
    reads.sort_by(|a, b| {
        b.reads
            .cmp(&a.reads)
            .then_with(|| a.snippet.cmp(&b.snippet))
    });
    reads
}

pub(super) fn build_docs(
    home: &Home,
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> DocsData {
    let current_fp = match EvalFingerprint::current(home) {
        Ok(Some(fp)) => Some(fp.fingerprint),
        Ok(None) => None,
        Err(error) => {
            limitations.push(format!("Current eval fingerprint cannot be read: {error}."));
            None
        }
    };

    let delivered_snippets: Option<Vec<String>> = match GlobalIndex::load(home) {
        Ok(Some(index)) => {
            let mut ids: Vec<String> = index
                .snippets
                .iter()
                .filter(|entry| entry.delivered_by.is_empty())
                .map(|entry| entry.id.as_str().to_owned())
                .collect();
            ids.sort();
            ids.dedup();
            Some(ids)
        }
        Ok(None) => None,
        Err(error) => {
            limitations.push(format!(
                "Published global index cannot be read, so unread snippets cannot be listed: {error}."
            ));
            None
        }
    };

    let reads_by_scope_window = aggregate_doc_reads(snap, sessions, filter, false);
    let mut by_scope: BTreeMap<QueryScope, BTreeMap<Option<String>, BTreeMap<String, usize>>> =
        BTreeMap::new();
    for ((scope, fp), counts) in reads_by_scope_window {
        by_scope.entry(scope).or_default().insert(fp, counts);
    }

    // Ensure the current window is represented per relevant scope when it
    // matches `--window` and we have a published inventory, so unread snippets
    // are visible per project or company without pooling across scopes.
    if let Some(cur) = &current_fp
        && filter.allows_window(Some(cur.as_str()))
        && delivered_snippets.is_some()
    {
        for windows in by_scope.values_mut() {
            windows.entry(Some(cur.clone())).or_default();
        }
        if let Some(slug) = &filter.project {
            let scope = QueryScope::Project(slug.clone());
            if filter.allows_scope(&scope) {
                by_scope
                    .entry(scope)
                    .or_default()
                    .entry(Some(cur.clone()))
                    .or_default();
            }
        }
        if let Some(slug) = &filter.company {
            let scope = QueryScope::Company(slug.clone());
            if filter.allows_scope(&scope) {
                by_scope
                    .entry(scope)
                    .or_default()
                    .entry(Some(cur.clone()))
                    .or_default();
            }
        }
        match &filter.home_scope {
            HomeEvalScope::Company(slug) => {
                let scope = QueryScope::Company(slug.clone());
                if filter.allows_scope(&scope) {
                    by_scope
                        .entry(scope)
                        .or_default()
                        .entry(Some(cur.clone()))
                        .or_default();
                }
            }
            HomeEvalScope::Operator => {
                if let Ok(records) = PublishedRecord::load_all(home) {
                    for record in records {
                        let scope = QueryScope::Project(record.project);
                        if filter.allows_scope(&scope) {
                            by_scope
                                .entry(scope)
                                .or_default()
                                .entry(Some(cur.clone()))
                                .or_default();
                        }
                    }
                }
            }
        }
    }

    let mut has_non_current = false;
    let mut scopes = Vec::new();
    for (scope, windows_map) in by_scope {
        let mut windows = Vec::new();
        for (fp, counts) in windows_map {
            let is_current = fp.is_some() && fp == current_fp;
            if !is_current {
                has_non_current = true;
            }
            let unread = if is_current {
                delivered_snippets.as_ref().map(|all| {
                    all.iter()
                        .filter(|id| !counts.contains_key(id.as_str()))
                        .cloned()
                        .collect::<Vec<_>>()
                })
            } else {
                None
            };
            windows.push(DocsWindow {
                fingerprint: fp,
                is_current,
                reads: sorted_doc_reads(counts),
                unread,
            });
        }
        scopes.push(DocsScopeGroup { scope, windows });
    }

    if has_non_current {
        limitations.push(
            "Unread snippets cannot be listed for earlier or unfingerprinted doctrine windows because per-window snippet inventories are not kept."
                .to_owned(),
        );
    }

    DocsData {
        current_fingerprint: current_fp,
        scopes,
    }
}

pub(super) fn aggregate_refusals(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    projects_only: bool,
) -> (Vec<RefusalGroupRow>, bool) {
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
    let mut any_unknown_role = false;

    for row in &snap.governed_actions {
        if !matches!(row.outcome, ActionOutcome::Refused | ActionOutcome::Failed) {
            continue;
        }
        if filter.since.is_some_and(|s| row.occurred_at < s) {
            continue;
        }
        let scope = QueryScope::from_entry(&row.scope);
        if projects_only && !matches!(scope, QueryScope::Project(_)) {
            continue;
        }
        let model = governed_row_model(row, sessions);
        if !filter.allows_scope(&scope)
            || !filter.allows_window(row.eval_fingerprint.as_deref())
            || !filter.allows_model(&model)
        {
            continue;
        }
        let role = row.role.clone().or_else(|| {
            row.session_id
                .as_deref()
                .and_then(|sid| sessions.get(sid))
                .and_then(|meta| meta.role.clone())
        });
        if row.session_id.is_some() && role.is_none() {
            any_unknown_role = true;
        }
        *counts
            .entry(RefusalKey {
                scope,
                action: row.action,
                role,
                eval_fingerprint: row.eval_fingerprint.clone(),
                outcome: row.outcome,
                code: row.code,
            })
            .or_insert(0) += 1;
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

    (groups, any_unknown_role)
}

pub(super) fn build_refusals(
    snap: &ActivitySnapshot,
    sessions: &BTreeMap<String, SessionMeta>,
    filter: &QueryFilter,
    limitations: &mut Vec<String>,
) -> RefusalsData {
    let (groups, any_unknown_role) = aggregate_refusals(snap, sessions, filter, false);
    if any_unknown_role {
        limitations.push(
            "Some refused or failed actions came from sessions with unknown role.".to_owned(),
        );
    }
    RefusalsData { groups }
}

#[cfg(test)]
mod tests {
    use instrukt_core::{
        ids::{CommitSha, SnippetId},
        workspace::{ContentIdentity, NotePath, Repository, SourceRecord},
    };
    use jiff::Timestamp;

    use super::has_recorded_extraction;

    fn snippet(raw: &str) -> SnippetId {
        SnippetId::parse(raw).expect("valid snippet id")
    }

    fn ts() -> Timestamp {
        "2030-01-01T00:00:00Z".parse().expect("valid timestamp")
    }

    #[test]
    fn workspaces_lens_does_not_exclude_empty_sources() {
        assert!(!has_recorded_extraction(&[]));
    }

    #[test]
    fn workspaces_lens_excludes_recorded_extraction_with_produced_snippets() {
        let extracted = SourceRecord::Extraction {
            origin: instrukt_core::workspace::ExtractionOrigin::Recorded {
                note: NotePath::parse("index.md").unwrap(),
                identity: ContentIdentity::parse(
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                )
                .unwrap(),
                handled_at: ts(),
            },
            produced: vec![snippet("sdlc/policy/testing")],
        };
        assert!(has_recorded_extraction(&[extracted]));
    }

    #[test]
    fn workspaces_lens_excludes_unknown_source_extraction_with_produced_snippets() {
        let carried = SourceRecord::Extraction {
            origin: instrukt_core::workspace::ExtractionOrigin::UnknownSource,
            produced: vec![snippet("sdlc/policy/testing")],
        };
        assert!(has_recorded_extraction(&[carried]));
    }

    #[test]
    fn workspaces_lens_does_not_exclude_repository_read_with_produced_snippets() {
        let repo_read = SourceRecord::RepositoryRead {
            repo: Repository::parse("code.example/team/repo").unwrap(),
            revision: CommitSha::parse("0123456789abcdef0123456789abcdef01234567").unwrap(),
            handled_at: ts(),
            produced: vec![snippet("sdlc/policy/testing")],
        };
        assert!(!has_recorded_extraction(&[repo_read]));
    }

    #[test]
    fn workspaces_lens_does_not_exclude_extraction_with_no_produced_snippets() {
        let empty_extraction = SourceRecord::Extraction {
            origin: instrukt_core::workspace::ExtractionOrigin::Recorded {
                note: NotePath::parse("index.md").unwrap(),
                identity: ContentIdentity::parse(
                    "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789",
                )
                .unwrap(),
                handled_at: ts(),
            },
            produced: vec![],
        };
        assert!(!has_recorded_extraction(&[empty_extraction]));
    }
}
