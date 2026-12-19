//! Release-carried platform documentation convergence and inspection during
//! `instrukt install` (`project/instrukt/spec/domain/publication`).

use super::{Disposition, Report, Request, ResourceKind};
use instrukt_core::publication::{ReleaseDocsOutcome, ReleasePositionStatus};

/// Converges or inspects the release-carried platform documentation embedded in
/// the binary. Called when `InstallScope::All` is selected, after `_nats` and
/// `_transcription` may patch global `instrukt.yaml` and before admission
/// checks and runner service convergence.
pub(super) fn converge(request: &Request<'_>, report: &mut Report) {
    let Some(port) = request.release_docs else {
        return;
    };
    let paths = vec![request.home.docs_dir()];
    let owner = vec![instrukt_core::ids::RELEASE_OWNER.to_owned()];
    if request.check {
        match port.inspect(request.home) {
            Ok(inspection) => {
                if inspection.is_current() {
                    let any_release = inspection
                        .positions
                        .iter()
                        .any(|(_, s)| *s == ReleasePositionStatus::Current);
                    let superseded: Vec<String> = inspection
                        .positions
                        .iter()
                        .filter_map(|(d, s)| match s {
                            ReleasePositionStatus::Superseded { owner } => {
                                Some(format!("{d} ({owner})"))
                            }
                            _ => None,
                        })
                        .collect();
                    let (disposition, detail) = if any_release {
                        let extra = if superseded.is_empty() {
                            String::new()
                        } else {
                            format!("; superseded by checkout: {}", superseded.join(", "))
                        };
                        (
                            Disposition::Reused,
                            format!(
                                "instrukt release {} platform docs current{extra}",
                                inspection.version
                            ),
                        )
                    } else {
                        (
                            Disposition::ExternallySupplied,
                            format!(
                                "superseded by checkout publication ({})",
                                superseded.join(", ")
                            ),
                        )
                    };
                    report.resource(
                        ResourceKind::PlatformDocs,
                        disposition,
                        paths,
                        &owner,
                        detail,
                    );
                } else {
                    let findings = inspection.findings();
                    report.resource(
                        ResourceKind::PlatformDocs,
                        Disposition::Unmet,
                        paths,
                        &owner,
                        findings.join("; "),
                    );
                    for finding in findings {
                        report.finding("platform docs", finding);
                    }
                }
            }
            Err(error) => report.finding("platform docs", error),
        }
        return;
    }
    match port.converge(request.home, request.now) {
        Ok(outcome_report) => {
            let superseded_note = if outcome_report.superseded.is_empty() {
                String::new()
            } else {
                let list: Vec<String> = outcome_report
                    .superseded
                    .iter()
                    .map(|(d, owner)| format!("{d} ({owner})"))
                    .collect();
                format!("; superseded by checkout: {}", list.join(", "))
            };
            match &outcome_report.outcome {
                ReleaseDocsOutcome::Published { positions, retired } => {
                    let names: Vec<&str> = positions.iter().map(|d| d.as_str()).collect();
                    let retired_note = if retired.is_empty() {
                        String::new()
                    } else {
                        let r: Vec<&str> = retired.iter().map(|d| d.as_str()).collect();
                        format!("; retired: {}", r.join(", "))
                    };
                    report.resource(
                        ResourceKind::PlatformDocs,
                        Disposition::Installed,
                        paths,
                        &owner,
                        format!(
                            "published instrukt release {} ({}){retired_note}{superseded_note}",
                            outcome_report.version,
                            names.join(", ")
                        ),
                    );
                }
                ReleaseDocsOutcome::Unchanged { positions } => {
                    let names: Vec<&str> = positions.iter().map(|d| d.as_str()).collect();
                    report.resource(
                        ResourceKind::PlatformDocs,
                        Disposition::Reused,
                        paths,
                        &owner,
                        format!(
                            "instrukt release {} platform docs current ({}){superseded_note}",
                            outcome_report.version,
                            names.join(", ")
                        ),
                    );
                }
                ReleaseDocsOutcome::Superseded { .. } => {
                    report.resource(
                        ResourceKind::PlatformDocs,
                        Disposition::ExternallySupplied,
                        paths,
                        &owner,
                        format!(
                            "superseded by checkout publication{}",
                            superseded_note.trim_start_matches("; superseded by checkout")
                        ),
                    );
                }
            }
            for leftover in outcome_report.leftovers {
                report.notices.push(format!(
                    "platform docs: leftover staging entry could not be removed: {}",
                    leftover.display()
                ));
            }
        }
        Err(error) => report.finding("platform docs", error),
    }
}
