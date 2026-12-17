//! Outside contribution intake: classification, checkout-free isolated
//! comparison, and mechanical contribution-bar evaluation
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

pub mod _bar;
pub mod _checks;
pub mod _comparison;
pub(crate) mod _pass;

pub use _bar::{
    BarEvaluation, BarMiss, ChangeInventory, ComparisonDigestInput, GitlinkChange,
    HiddenCharLocation, ModeChange, NontextChange, comparison_digest, evaluate, first_hidden_char,
};
pub use _checks::{
    AggregatedHeadCheck, CONTRIBUTION_BAR_CHECK_NAME, HeadCheckInput, aggregate_head_check,
    check_external_id, find_verified_run,
};
pub use _comparison::{
    ClassificationContext, ComparedContribution, ContributionPullClass, OutsidePullCandidate,
    classify_pull, compare_candidate,
};
pub(crate) use _pass::{ContributionPassInputs, pass, prepare};
