//! Outside contribution intake: classification, checkout-free isolated
//! comparison, and mechanical contribution-bar evaluation
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

pub mod _bar;
pub mod _comparison;
pub(crate) mod _pass;

pub use _bar::{
    BarEvaluation, BarMiss, ChangeInventory, ComparisonDigestInput, GitlinkChange,
    HiddenCharLocation, ModeChange, NontextChange, comparison_digest, evaluate, first_hidden_char,
};
pub use _comparison::{
    ClassificationContext, ComparedContribution, ContributionPullClass, OutsidePullCandidate,
    classify_pull, compare_candidate,
};
pub(crate) use _pass::{ContributionPassInputs, pass, prepare};
