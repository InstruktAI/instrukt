//! Outside contribution intake: classification, checkout-free isolated
//! comparison, and mechanical contribution-bar evaluation
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

mod _advice;
mod _bar;
mod _checks;
mod _comparison;
mod _pass;

pub(crate) use _advice::AdviceProgressMap;
pub use _advice::{OFFER_MARKER_PREFIX, OFFER_MARKER_SUFFIX};
pub use _bar::{ComparisonDigestInput, comparison_digest};
pub use _checks::CONTRIBUTION_BAR_CHECK_NAME;
pub(crate) use _pass::{ContributionPassInputs, pass, prepare};
