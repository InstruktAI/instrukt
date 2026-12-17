//! Outside contribution intake: classification, checkout-free isolated
//! comparison, and mechanical contribution-bar evaluation
//! (`project/instrukt/spec/feature/runner/outside-contributions`).

pub mod _advice;
pub mod _bar;
pub mod _checks;
pub mod _comparison;
pub(crate) mod _pass;

pub use _advice::{
    ASSESSMENT_MAX_TOKENS, AdvicePayload, AdviceProgressEntry, AdviceProgressMap, AdviceStage,
    ConfirmedOffer, MAX_OFFER_COMMENT_BYTES, OFFER_MARKER_PREFIX, OFFER_MARKER_SUFFIX, OfferMarker,
    OfferRenderInput, ParsedAssessment, Recommendation, SingleAdviceOutcome,
    build_assessment_prompt, build_screening_text, find_confirmed_offer, format_inert_model_block,
    generate_offer_id, parse_assessment_answer, parse_offer_marker, render_offer_comment,
};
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
