//! Self-contained HTML rendering for `instrukt eval report`
//! (`project/instrukt/spec/feature/work/eval-report`).

use std::collections::BTreeSet;

use super::{BehaviorCounts, Model, ProjectReport, Report, Window, day, minute};

/// The report as a self-contained HTML page.
pub fn render_html(report: &Report) -> String {
    let mut body = String::new();
    body.push_str(&format!(
        "<h1>Evaluation report</h1>\n<p class=\"meta\">Generated {}{}.</p>\n",
        minute(report.generated),
        report
            .since
            .map(|since| format!(", from {}", day(since)))
            .unwrap_or_default()
    ));
    if report.is_empty() {
        body.push_str(
            "<p class=\"empty\">No recorded evidence: there is nothing to compare yet. Outcomes and behavior measures appear here once evidence passes through the record.</p>\n",
        );
    }
    body.push_str(&limits("Limitations", &report.limitations));
    if !report.computers.is_empty() {
        body.push_str("<section class=\"computers\">\n<h2>Computers</h2>\n<p>The computers whose outcomes this report holds:</p>\n<ul>\n");
        for computer in &report.computers {
            body.push_str(&format!(
                "<li><code>{}</code>{}</li>\n",
                escape(computer.computer.as_str()),
                if computer.this {
                    " (this computer)"
                } else {
                    ""
                }
            ));
        }
        body.push_str("</ul>\n</section>\n");
    }
    for project in &report.projects {
        render_scope_section(
            &mut body,
            "project",
            &format!("Project {}", escape(project.project.as_str())),
            project,
            report.pooled,
        );
    }
    for company in &report.companies {
        render_scope_section(
            &mut body,
            "company",
            &format!("Company {}", escape(company.project.as_str())),
            company,
            false,
        );
    }
    if let Some(global) = &report.global {
        render_scope_section(&mut body, "global", "Global", global, false);
    }
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>Evaluation report</title>\n<style>{STYLE}</style>\n</head>\n<body>\n{body}</body>\n</html>\n"
    )
}

fn render_scope_section(
    body: &mut String,
    class: &str,
    heading: &str,
    subject: &ProjectReport,
    pooled: bool,
) {
    body.push_str(&format!(
        "<section class=\"{class}\">\n<h2>{heading}</h2>\n"
    ));
    body.push_str(&limits("Limitations", &subject.limitations));
    if subject.windows.is_empty() {
        body.push_str("<p class=\"empty\">No recorded evidence.</p>\n");
    }
    // Pooled windows claim no sequence: nothing is compared with the window before.
    let mut previous: Option<&Window> = None;
    for (number, window) in subject.windows.iter().enumerate() {
        body.push_str(&render_window(number + 1, window, previous, pooled));
        if !pooled {
            previous = Some(window);
        }
    }
    body.push_str("</section>\n");
}

/// A titled list of limitations; nothing when there are none.
fn limits(title: &str, limitations: &[String]) -> String {
    if limitations.is_empty() {
        return String::new();
    }
    let mut out = format!("<section class=\"limits\">\n<h3>{title}</h3>\n<ul>\n");
    for limitation in limitations {
        out.push_str(&format!("<li>{}</li>\n", escape(limitation)));
    }
    out.push_str("</ul>\n</section>\n");
    out
}

fn render_window(
    number: usize,
    window: &Window,
    previous: Option<&Window>,
    pooled: bool,
) -> String {
    let mut out = format!(
        "<article class=\"window\">\n<h3>Window {number}: {}</h3>\n<p class=\"meta\">{} – {}</p>\n",
        match &window.fingerprint {
            Some(fingerprint) => format!("eval set <code>{}</code>", escape(fingerprint)),
            None => "no eval fingerprint".to_owned(),
        },
        minute(window.first),
        minute(window.last)
    );
    // A change is named only between two known eval sets; a window that
    // copied none says so in its limitations instead.
    let known = |w: &Window| w.fingerprint.clone();
    if previous.is_some_and(
        |previous| matches!((known(previous), known(window)), (Some(a), Some(b)) if a != b),
    ) {
        out.push_str(
            "<p class=\"change\">Process change: the eval set differs from the previous window's.</p>\n",
        );
    }
    if !window.changed_by.is_empty() {
        out.push_str(if pooled {
            "<p>Commits recorded setting this eval set:</p>\n<ul class=\"commits\">\n"
        } else {
            "<p>Eval set changed to this one by:</p>\n<ul class=\"commits\">\n"
        });
        for (project, commit) in &window.changed_by {
            out.push_str(&format!(
                "<li>{} <code>{}</code></li>\n",
                escape(project.as_str()),
                escape(commit.as_str())
            ));
        }
        out.push_str("</ul>\n");
    }
    if let Some(previous) = previous {
        let models = |w: &Window| -> BTreeSet<Model> {
            w.models
                .iter()
                .map(|r| r.model.clone())
                .filter(|m| *m != Model::Human)
                .collect()
        };
        let (before, now) = (models(previous), models(window));
        if !before.is_empty() && !now.is_empty() && before != now {
            out.push_str("<p class=\"change\">Model change: the models used differ from the previous window's.</p>\n");
        }
    }
    out.push_str(
        "<table>\n<thead><tr><th>Model</th><th>Version</th><th>Todos</th><th>Stamps</th>\
         <th>Approved</th><th>Not approved</th><th>Reviews</th><th>Rounds</th>\
         <th>Findings reports</th><th>Returns for repair</th><th>Human intervention</th>\
         <th>Governed actions</th><th>Ungoverned-first share</th><th>Refusal rate</th><th>Failure rate</th></tr></thead>\n<tbody>\n",
    );
    for row in &window.models {
        let (model, version) = match &row.model {
            Model::Reported { model, version } => (escape(model), escape(version)),
            Model::Unknown => ("unknown".to_owned(), "unknown".to_owned()),
            Model::NoSession => ("no agent session".to_owned(), "—".to_owned()),
            Model::Human => ("human".to_owned(), "—".to_owned()),
        };
        let t = &row.tally;
        let governed = row
            .behavior
            .as_ref()
            .map_or_else(|| "—".to_owned(), |b| b.governed_actions.to_string());
        let ungoverned = row
            .behavior
            .as_ref()
            .and_then(BehaviorCounts::ungoverned_first_share)
            .map_or_else(|| "—".to_owned(), format_pct);
        let refusal = row
            .behavior
            .as_ref()
            .and_then(BehaviorCounts::refusal_rate)
            .map_or_else(|| "—".to_owned(), format_pct);
        let failure = row
            .behavior
            .as_ref()
            .and_then(BehaviorCounts::failure_rate)
            .map_or_else(|| "—".to_owned(), format_pct);
        out.push_str(&format!(
            "<tr><td>{model}</td><td>{version}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td>\
             <td>{governed}</td><td>{ungoverned}</td><td>{refusal}</td><td>{failure}</td></tr>\n",
            t.todos,
            t.stamps,
            t.approved,
            t.not_approved,
            t.reviews,
            t.rounds,
            t.findings,
            t.returns,
            t.human
        ));
    }
    out.push_str("</tbody>\n</table>\n");
    if !window.limitations.is_empty() {
        out.push_str("<ul class=\"limits\">\n");
        for limitation in &window.limitations {
            out.push_str(&format!("<li>{}</li>\n", escape(limitation)));
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</article>\n");
    out
}

fn format_pct(ratio: f64) -> String {
    format!("{:.1}%", ratio * 100.0)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const STYLE: &str = "\
:root{color-scheme:light dark;--fg:#1d1d1f;--bg:#fff;--muted:#6e6e73;--line:#d2d2d7;--note:#8a5a00}\
@media (prefers-color-scheme:dark){:root{--fg:#f5f5f7;--bg:#1d1d1f;--muted:#a1a1a6;--line:#424245;--note:#ffcc66}}\
body{font:15px/1.5 system-ui,sans-serif;color:var(--fg);background:var(--bg);margin:0 auto;max-width:72rem;padding:1rem}\
table{border-collapse:collapse;width:100%;overflow-x:auto;display:block}\
th,td{border-bottom:1px solid var(--line);padding:.3rem .5rem;text-align:left;white-space:nowrap}\
.meta{color:var(--muted)}.change,.limits{color:var(--note)}code{font-size:.9em}";
