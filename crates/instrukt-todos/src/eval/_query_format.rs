//! Readable terminal formatting for `instrukt eval query <lens>`.

use super::_query::{
    ActivityData, BypassesData, DocsData, LensData, QueryResult, RefusalsData, SummaryData,
    WorkspacesData,
};
use super::Model;

/// Renders a [`QueryResult`] as concise, human-readable text.
pub fn render_query_text(result: &QueryResult) -> String {
    let mut out = String::new();
    out.push_str(&format!("Lens: {}\n", result.lens));
    if let Some(since) = result.since {
        out.push_str(&format!("Since: {since}\n"));
    }

    match &result.data {
        LensData::Summary(data) => render_summary(data, &mut out),
        LensData::Activity(data) => render_activity(data, &mut out),
        LensData::Bypasses(data) => render_bypasses(data, &mut out),
        LensData::Workspaces(data) => render_workspaces(data, &mut out),
        LensData::Docs(data) => render_docs(data, &mut out),
        LensData::Refusals(data) => render_refusals(data, &mut out),
    }

    if !result.limitations.is_empty() {
        out.push_str("\nLimitations:\n");
        for lim in &result.limitations {
            out.push_str(&format!("  - {lim}\n"));
        }
    }
    out
}

fn format_model(model: &Model) -> String {
    match model {
        Model::Reported { model, version } => format!("{model}/{version}"),
        Model::Unknown => "unknown".to_owned(),
        Model::NoSession => "no agent session".to_owned(),
        Model::Human => "human".to_owned(),
    }
}

fn format_pct(rate: Option<f64>) -> String {
    match rate {
        Some(v) => format!("{:.1}%", v * 100.0),
        None => "—".to_owned(),
    }
}

fn render_summary(data: &SummaryData, out: &mut String) {
    if data.scopes.is_empty() {
        out.push_str("No recorded evidence.\n");
        return;
    }
    for group in &data.scopes {
        out.push_str(&format!("\n{}\n", group.scope.heading()));
        for (idx, win) in group.windows.iter().enumerate() {
            let label = win.fingerprint.as_deref().unwrap_or("no eval fingerprint");
            out.push_str(&format!(
                "  Window {}: {} ({} .. {})\n",
                idx + 1,
                label,
                win.first,
                win.last
            ));
            if win.process_changed_from_previous {
                out.push_str("    [process change]\n");
            }
            if win.model_changed_from_previous {
                out.push_str("    [model change]\n");
            }
            for row in &win.models {
                let rt_share = match row.behavior.runtime_sessions {
                    Some(_) => format_pct(row.ungoverned_first_share),
                    None => "unavailable".to_owned(),
                };
                out.push_str(&format!(
                    "    {} | todos={} stamps={} approved={} not_approved={} | governed={} refused={} ({}) failed={} ({}) | ungoverned_first={}\n",
                    format_model(&row.model),
                    row.delivery.todos,
                    row.delivery.stamps,
                    row.delivery.approved,
                    row.delivery.not_approved,
                    row.behavior.governed_actions,
                    row.behavior.refused_actions,
                    format_pct(row.refusal_rate),
                    row.behavior.failed_actions,
                    format_pct(row.failure_rate),
                    rt_share,
                ));
            }
        }
    }
}

fn render_activity(data: &ActivityData, out: &mut String) {
    if data.groups.is_empty() && data.entries.is_empty() {
        out.push_str("No governed actions recorded.\n");
        return;
    }
    for group in &data.groups {
        out.push_str(&format!("\n{}\n", group.scope.heading()));
        for count in &group.counts {
            out.push_str(&format!(
                "  {} | total={} completed={} refused={} failed={}\n",
                count.action, count.total, count.completed, count.refused, count.failed
            ));
        }
    }
    if !data.entries.is_empty() {
        out.push_str("\nLocal governed actions:\n");
        for entry in &data.entries {
            out.push_str(&format!(
                "  {} | {} | {} | role={} | model={} | window={} | {} ({}) | outcome={}{}\n",
                entry.occurred_at,
                entry.scope.heading(),
                entry.session.as_deref().unwrap_or("—"),
                entry.role.as_deref().unwrap_or("—"),
                format_model(&entry.model),
                entry.eval_fingerprint.as_deref().unwrap_or("none"),
                entry.action,
                entry.subject.as_deref().unwrap_or("—"),
                entry.outcome,
                entry.code.map(|c| format!(" [{c}]")).unwrap_or_default(),
            ));
        }
    }
}

fn render_bypasses(data: &BypassesData, out: &mut String) {
    if !data.runtime_activity_available {
        out.push_str("Runtime activity unavailable.\n");
        return;
    }
    if data.sessions.is_empty() {
        out.push_str("No sessions with runtime activity recorded.\n");
        return;
    }
    out.push_str(&format!(
        "Sessions with no governed actions at all: {}\n",
        data.sessions_with_no_governed_actions.len()
    ));
    for sess in &data.sessions {
        out.push_str(&format!(
            "\n{} | {} | role={} | model={} | no_governed_actions={}\n",
            sess.session,
            sess.scope.heading(),
            sess.role.as_deref().unwrap_or("—"),
            format_model(&sess.model),
            sess.no_governed_actions,
        ));
        for (kind, preceding) in &sess.preceding_by_kind {
            let list = if preceding.is_empty() {
                "none".to_owned()
            } else {
                preceding
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push_str(&format!("  before first {kind}: {list}\n"));
        }
        for act in &sess.acts {
            let exit = act
                .exit_code
                .map(|c| format!(" exit={c}"))
                .unwrap_or_default();
            out.push_str(&format!(
                "  act {} | {} | {} | status={}{}\n",
                act.occurred_at,
                act.kind,
                act.target.as_deref().unwrap_or("—"),
                act.status,
                exit,
            ));
        }
    }
}

fn render_workspaces(data: &WorkspacesData, out: &mut String) {
    if data.workspaces.is_empty() {
        out.push_str("No unextracted workspaces found.\n");
        return;
    }
    for ws in &data.workspaces {
        out.push_str(&format!(
            "  {} / {} ({}, {}) | reads={} updates={} runtime_file_acts={} sessions={}\n",
            ws.scope.heading(),
            ws.slug,
            ws.status,
            ws.title,
            ws.governed_reads,
            ws.governed_updates,
            ws.runtime_file_acts,
            ws.distinct_sessions,
        ));
    }
}

fn render_docs(data: &DocsData, out: &mut String) {
    if data.scopes.is_empty() {
        out.push_str("No snippet reads recorded.\n");
        return;
    }
    for group in &data.scopes {
        out.push_str(&format!("\n{}\n", group.scope.heading()));
        for win in &group.windows {
            let label = win.fingerprint.as_deref().unwrap_or("no eval fingerprint");
            let marker = if win.is_current { " (current)" } else { "" };
            out.push_str(&format!("  Window {label}{marker}\n"));
            if win.reads.is_empty() {
                out.push_str("    Reads: none\n");
            } else {
                for r in &win.reads {
                    out.push_str(&format!("    read {} | count={}\n", r.snippet, r.reads));
                }
            }
            if let Some(unread) = &win.unread {
                if unread.is_empty() {
                    out.push_str("    Unread delivered snippets: none\n");
                } else {
                    out.push_str("    Unread delivered snippets:\n");
                    for id in unread {
                        out.push_str(&format!("      - {id}\n"));
                    }
                }
            }
        }
    }
}

fn render_refusals(data: &RefusalsData, out: &mut String) {
    if data.groups.is_empty() {
        out.push_str("No refused or failed governed actions recorded.\n");
        return;
    }
    for row in &data.groups {
        out.push_str(&format!(
            "  {} | action={} | role={} | window={} | outcome={} | code={} | count={}\n",
            row.scope.heading(),
            row.action,
            row.role.as_deref().unwrap_or("—"),
            row.eval_fingerprint.as_deref().unwrap_or("none"),
            row.outcome,
            row.code.map_or("—", crate::activity::OutcomeCode::as_str),
            row.count,
        ));
    }
}
