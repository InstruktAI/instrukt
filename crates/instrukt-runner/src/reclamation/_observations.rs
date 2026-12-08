//! Structured per-pass reclamation observations classifying every producer
//! outcome into stuck (`ReclamationCause`), normal wait, or incomplete
//! (`project/instrukt/spec/domain/runner`, *Maintenance attention*).

use std::collections::BTreeMap;

use instrukt_core::config::RegenerablePath;
use instrukt_core::ids::ProjectSlug;

use crate::interfaces::{DeliveredKeepKind, DeliveredKept, DeliveredResource, SectionOutcome};
use crate::maintenance::{ReclamationCause, ReclamationOwedItem};

use super::Left;

/// Closed hold vocabulary for ad-hoc worktree waiting and post-merge reclamation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AdHocHold {
    Locked(String),
    Uncommitted,
    MissingRuntimeCapability { runtime: String, capability: String },
    ActiveSession { session: String, reason: String },
    MovedOffSubmittedHead,
    Transient(String),
}

impl std::fmt::Display for AdHocHold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Locked(reason) if reason.is_empty() => f.write_str("worktree is locked"),
            Self::Locked(reason) => write!(f, "worktree is locked ({reason})"),
            Self::Uncommitted => f.write_str("worktree holds uncommitted changes"),
            Self::MissingRuntimeCapability {
                runtime,
                capability,
            } => write!(
                f,
                "runtime `{runtime}` lacks required `{capability}` capability"
            ),
            Self::ActiveSession { session, reason } => {
                write!(f, "active session {session} ({reason})")
            }
            Self::MovedOffSubmittedHead => {
                f.write_str("worktree moved off submitted branch or head during move-aside")
            }
            Self::Transient(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for AdHocHold {}

/// Ad-hoc hold paired with its complete log detail (including any restore note
/// from `move_aside_and_remove`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AdHocError {
    pub(super) hold: AdHocHold,
    pub(super) detail: String,
}

impl From<AdHocHold> for AdHocError {
    fn from(hold: AdHocHold) -> Self {
        let detail = hold.to_string();
        Self { hold, detail }
    }
}

impl std::fmt::Display for AdHocError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}

/// Per-project reclamation findings accumulated across one complete pass.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ProjectPassObservation {
    pub owed: Vec<ReclamationOwedItem>,
    pub incomplete: bool,
}

/// Whole-pass collector carried from inline `read_standings` + `stage_idle`
/// into `Deferred::run`, evaluated once per complete non-incomplete project.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PassObservations {
    projects: BTreeMap<ProjectSlug, ProjectPassObservation>,
}

impl PassObservations {
    pub fn ensure_project(&mut self, project: &ProjectSlug) {
        self.projects.entry(project.clone()).or_default();
    }

    pub fn mark_incomplete(&mut self, project: &ProjectSlug) {
        self.projects.entry(project.clone()).or_default().incomplete = true;
    }

    fn record_stuck(&mut self, project: &ProjectSlug, what: String, cause: ReclamationCause) {
        self.projects
            .entry(project.clone())
            .or_default()
            .owed
            .push(ReclamationOwedItem { what, cause });
    }

    pub fn record_left(
        &mut self,
        project: &ProjectSlug,
        worktree: &str,
        entry: &RegenerablePath,
        left: &Left,
    ) {
        let what = format!("{worktree} ({entry})");
        match left {
            Left::Untracked => self.record_stuck(project, what, ReclamationCause::Uncommitted),
            Left::Tracked => self.record_stuck(project, what, ReclamationCause::Tracked),
            Left::NotIgnored => self.record_stuck(project, what, ReclamationCause::NotIgnored),
            Left::GitDirectory => self.record_stuck(project, what, ReclamationCause::GitDirectory),
            Left::ThroughLink(_) => self.record_stuck(project, what, ReclamationCause::ThroughLink),
            Left::Absent => {}
            Left::Unanswered(_) | Left::NotMoved(_) => self.mark_incomplete(project),
        }
    }

    pub fn record_section(&mut self, project: &ProjectSlug, outcome: &SectionOutcome) {
        match outcome {
            SectionOutcome::Ran | SectionOutcome::Held(_) | SectionOutcome::NotRecorded => {}
            SectionOutcome::RecordChanged => self.mark_incomplete(project),
        }
    }

    pub fn record_delivered_kept(
        &mut self,
        project: &ProjectSlug,
        resource: &DeliveredResource,
        kept: &DeliveredKept,
    ) {
        match kept.kind {
            DeliveredKeepKind::Uncommitted => {
                self.record_stuck(project, resource.to_string(), ReclamationCause::Uncommitted)
            }
            DeliveredKeepKind::Locked => {
                self.record_stuck(project, resource.to_string(), ReclamationCause::Locked)
            }
            DeliveredKeepKind::OpenAttempt
            | DeliveredKeepKind::NotOurs
            | DeliveredKeepKind::BranchCheckedOut
            | DeliveredKeepKind::BranchAdvanced => {}
            DeliveredKeepKind::TransientFailure => self.mark_incomplete(project),
        }
    }

    pub(super) fn record_ad_hoc_hold(
        &mut self,
        project: &ProjectSlug,
        what: &str,
        hold: &AdHocHold,
    ) {
        match hold {
            AdHocHold::Uncommitted => {
                self.record_stuck(project, what.to_owned(), ReclamationCause::Uncommitted)
            }
            AdHocHold::Locked(_) => {
                self.record_stuck(project, what.to_owned(), ReclamationCause::Locked)
            }
            AdHocHold::MissingRuntimeCapability { .. } => self.record_stuck(
                project,
                what.to_owned(),
                ReclamationCause::RuntimeActivityUnsupported,
            ),
            AdHocHold::ActiveSession { .. } | AdHocHold::MovedOffSubmittedHead => {}
            AdHocHold::Transient(_) => self.mark_incomplete(project),
        }
    }

    pub fn into_projects(self) -> BTreeMap<ProjectSlug, ProjectPassObservation> {
        self.projects
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::interfaces::WorktreeHolder;
    use instrukt_core::ids::{RoleName, SessionRef};

    use super::*;

    fn slug() -> ProjectSlug {
        ProjectSlug::parse("acme").unwrap()
    }

    fn path() -> RegenerablePath {
        RegenerablePath::parse("target").unwrap()
    }

    fn delivered_resource() -> DeliveredResource {
        DeliveredResource::Worktree(PathBuf::from("/wt/todo-1"))
    }

    fn observe_left(left: Left) -> ProjectPassObservation {
        let p = slug();
        let entry = path();
        let mut obs = PassObservations::default();
        obs.ensure_project(&p);
        obs.record_left(&p, "/wt", &entry, &left);
        obs.into_projects().remove(&p).unwrap()
    }

    fn observe_delivered(kind: DeliveredKeepKind) -> ProjectPassObservation {
        let p = slug();
        let mut obs = PassObservations::default();
        obs.ensure_project(&p);
        obs.record_delivered_kept(
            &p,
            &delivered_resource(),
            &DeliveredKept {
                kind,
                detail: "detail".into(),
            },
        );
        obs.into_projects().remove(&p).unwrap()
    }

    fn observe_ad_hoc(hold: AdHocHold) -> ProjectPassObservation {
        let p = slug();
        let mut obs = PassObservations::default();
        obs.ensure_project(&p);
        obs.record_ad_hoc_hold(&p, "ad-hoc worktree /wt", &hold);
        obs.into_projects().remove(&p).unwrap()
    }

    #[test]
    fn left_untracked_records_uncommitted_cause() {
        let proj = observe_left(Left::Untracked);
        assert!(!proj.incomplete);
        assert_eq!(proj.owed.len(), 1);
        assert_eq!(proj.owed[0].cause, ReclamationCause::Uncommitted);
    }

    #[test]
    fn left_tracked_records_tracked_cause() {
        let proj = observe_left(Left::Tracked);
        assert!(!proj.incomplete);
        assert_eq!(proj.owed.len(), 1);
        assert_eq!(proj.owed[0].cause, ReclamationCause::Tracked);
    }

    #[test]
    fn left_not_ignored_records_not_ignored_cause() {
        let proj = observe_left(Left::NotIgnored);
        assert!(!proj.incomplete);
        assert_eq!(proj.owed.len(), 1);
        assert_eq!(proj.owed[0].cause, ReclamationCause::NotIgnored);
    }

    #[test]
    fn left_git_directory_records_git_directory_cause() {
        let proj = observe_left(Left::GitDirectory);
        assert!(!proj.incomplete);
        assert_eq!(proj.owed.len(), 1);
        assert_eq!(proj.owed[0].cause, ReclamationCause::GitDirectory);
    }

    #[test]
    fn left_through_link_records_through_link_cause() {
        let proj = observe_left(Left::ThroughLink(PathBuf::from("/wt/target")));
        assert!(!proj.incomplete);
        assert_eq!(proj.owed.len(), 1);
        assert_eq!(proj.owed[0].cause, ReclamationCause::ThroughLink);
    }

    #[test]
    fn left_absent_waits_without_marking_stuck_or_incomplete() {
        let proj = observe_left(Left::Absent);
        assert!(!proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn left_unanswered_marks_pass_incomplete() {
        let proj = observe_left(Left::Unanswered("io".into()));
        assert!(proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn left_not_moved_marks_pass_incomplete() {
        let proj = observe_left(Left::NotMoved("busy".into()));
        assert!(proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn section_held_and_not_recorded_wait_while_record_changed_marks_incomplete() {
        let p = slug();
        let mut sec = PassObservations::default();
        sec.ensure_project(&p);
        sec.record_section(&p, &SectionOutcome::Ran);
        sec.record_section(
            &p,
            &SectionOutcome::Held(WorktreeHolder::Attempt {
                role: RoleName::parse("builder").unwrap(),
                attempt: 1,
                session: Some(SessionRef::parse("t3:1").unwrap()),
            }),
        );
        sec.record_section(&p, &SectionOutcome::NotRecorded);
        let snap = sec.clone().into_projects();
        assert!(!snap[&p].incomplete && snap[&p].owed.is_empty());
        sec.record_section(&p, &SectionOutcome::RecordChanged);
        assert!(sec.into_projects()[&p].incomplete);
    }

    #[test]
    fn delivered_uncommitted_records_uncommitted_cause() {
        let proj = observe_delivered(DeliveredKeepKind::Uncommitted);
        assert!(!proj.incomplete);
        assert_eq!(
            proj.owed.first().map(|item| item.cause),
            Some(ReclamationCause::Uncommitted)
        );
    }

    #[test]
    fn delivered_locked_records_locked_cause() {
        let proj = observe_delivered(DeliveredKeepKind::Locked);
        assert!(!proj.incomplete);
        assert_eq!(
            proj.owed.first().map(|item| item.cause),
            Some(ReclamationCause::Locked)
        );
    }

    #[test]
    fn delivered_open_attempt_waits_without_marking_stuck_or_incomplete() {
        let proj = observe_delivered(DeliveredKeepKind::OpenAttempt);
        assert!(!proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn delivered_transient_failure_marks_pass_incomplete() {
        let proj = observe_delivered(DeliveredKeepKind::TransientFailure);
        assert!(proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn ad_hoc_uncommitted_records_uncommitted_cause() {
        let proj = observe_ad_hoc(AdHocHold::Uncommitted);
        assert!(!proj.incomplete);
        assert_eq!(
            proj.owed.first().map(|item| item.cause),
            Some(ReclamationCause::Uncommitted)
        );
    }

    #[test]
    fn ad_hoc_locked_records_locked_cause() {
        let proj = observe_ad_hoc(AdHocHold::Locked("reason".into()));
        assert!(!proj.incomplete);
        assert_eq!(
            proj.owed.first().map(|item| item.cause),
            Some(ReclamationCause::Locked)
        );
    }

    #[test]
    fn ad_hoc_missing_runtime_capability_records_unsupported_cause() {
        let proj = observe_ad_hoc(AdHocHold::MissingRuntimeCapability {
            runtime: "t3".into(),
            capability: "worktree-activity".into(),
        });
        assert!(!proj.incomplete);
        assert_eq!(
            proj.owed.first().map(|item| item.cause),
            Some(ReclamationCause::RuntimeActivityUnsupported)
        );
    }

    #[test]
    fn ad_hoc_active_session_waits_without_marking_stuck_or_incomplete() {
        let proj = observe_ad_hoc(AdHocHold::ActiveSession {
            session: "t3:1".into(),
            reason: "running".into(),
        });
        assert!(!proj.incomplete);
        assert!(proj.owed.is_empty());
    }

    #[test]
    fn ad_hoc_transient_marks_pass_incomplete() {
        let proj = observe_ad_hoc(AdHocHold::Transient("git failed".into()));
        assert!(proj.incomplete);
        assert!(proj.owed.is_empty());
    }
}
