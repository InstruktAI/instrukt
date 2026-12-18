//! Runner-owned start boundary for nightly product feedback curation.
//!
//! Feedback curator starts live under the home's platform root with keys
//! prefixed by [`FEEDBACK_KEY_PREFIX`] and no project or worktree scope.
//! Generic keyed-start and manual-remember paths refuse [`FEEDBACK_KIND`] so
//! caller-controlled keys can neither mint nor replace a curator binding.

use std::path::{Path, PathBuf};

use instrukt_core::home::Home;

use super::{KeyGuard, Launch, note, start_with_work};
use crate::runtime::{RuntimeAdapter, RuntimeAssignment, RuntimeStart};
use crate::sessions::SessionsError;
use crate::state::{self, StateError};

/// Semantic key prefix for runner-owned feedback curation starts.
pub const FEEDBACK_KEY_PREFIX: &str = "instrukt:feedback:";

/// Binding kind reserved for runner-owned feedback curation starts.
pub(crate) const FEEDBACK_KIND: &str = "feedback";

/// Delivered procedure executed by the feedback curator thread.
pub const FEEDBACK_CURATION_PROCEDURE: &str = "general/procedure/feedback-curation";

/// Whether `key` is a valid `instrukt:feedback:<64 lowercase hex>` semantic key.
pub fn is_valid_feedback_key(key: &str) -> bool {
    key.strip_prefix(FEEDBACK_KEY_PREFIX).is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Construct a validated `instrukt:feedback:<digest>` semantic key.
pub fn feedback_key(digest_hex: &str) -> Result<String, SessionsError> {
    let key = format!("{FEEDBACK_KEY_PREFIX}{digest_hex}");
    if !is_valid_feedback_key(&key) {
        return Err(SessionsError::Refused(
            "feedback start key requires a 64-character lowercase SHA-256 hex digest".into(),
        ));
    }
    Ok(key)
}

/// Private proof that a `kind = 'feedback'` binding was admitted through
/// [`start_feedback`] under the registered platform root.
pub(crate) struct FeedbackStartOwner {
    key: String,
    platform_root: PathBuf,
}

impl FeedbackStartOwner {
    pub(super) fn key(&self) -> &str {
        &self.key
    }

    pub(super) fn verify(
        home: &Home,
        request: &RuntimeStart,
        project: Option<&str>,
    ) -> Result<Self, SessionsError> {
        if !is_valid_feedback_key(&request.key) {
            return Err(SessionsError::Refused(format!(
                "invalid feedback start key `{}`",
                request.key
            )));
        }
        if project.is_some() {
            return Err(SessionsError::Refused(
                "feedback curation starts cannot carry project scope".into(),
            ));
        }
        if request.worktree.is_some() {
            return Err(SessionsError::Refused(
                "feedback curation starts cannot request a git worktree".into(),
            ));
        }
        let platform_root = home.platform_dir();
        if request.checkout != platform_root {
            return Err(SessionsError::Refused(format!(
                "feedback curation starts must run under the platform home `{}`",
                platform_root.display()
            )));
        }
        Ok(Self {
            key: request.key.clone(),
            platform_root,
        })
    }

    pub(super) fn verify_binding(
        &self,
        input: &RuntimeStart,
        project: Option<&str>,
    ) -> Result<(), SessionsError> {
        if input.key != self.key
            || project.is_some()
            || input.worktree.is_some()
            || input.checkout != self.platform_root
        {
            return Err(SessionsError::Refused(format!(
                "feedback start `{}` contradicts its platform owner boundary",
                input.key
            )));
        }
        Ok(())
    }

    pub(super) fn verify_state_binding(
        &self,
        path: &Path,
        input: &RuntimeStart,
        project: Option<&str>,
    ) -> Result<(), StateError> {
        if input.key != self.key
            || project.is_some()
            || input.worktree.is_some()
            || input.checkout != self.platform_root
        {
            return Err(state::invalid(
                path,
                format!(
                    "feedback start `{}` contradicts its platform owner boundary",
                    input.key
                ),
            ));
        }
        Ok(())
    }
}

/// Refuse any `kind = 'feedback'` key on generic start, recovery or succession
/// paths so only [`start_feedback`] can mint or update a curator binding.
pub(super) fn reject_feedback_key(key: &str) -> Result<(), SessionsError> {
    if super::kind(key) == FEEDBACK_KIND {
        return Err(SessionsError::Refused(format!(
            "`{key}` is reserved for runner-owned feedback curation starts"
        )));
    }
    Ok(())
}

/// Start or reuse a verified runner-owned feedback curation thread under the
/// machine's registered platform checkout.
pub fn start_feedback(
    adapter: &dyn RuntimeAdapter,
    assignment: &RuntimeAssignment<'_>,
) -> Result<Launch, SessionsError> {
    let owner = FeedbackStartOwner::verify(
        assignment.invocation.home(),
        assignment.request,
        assignment.project,
    )?;
    let guard = KeyGuard::claim_feedback(assignment.invocation, adapter, owner, assignment.now)?;
    let result = start_with_work(adapter, assignment, &guard, None);
    note(
        &guard.state,
        adapter.runtime_name(),
        &assignment.request.key,
        assignment.now,
        result.as_ref().map(|_| ()),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::{feedback_key, is_valid_feedback_key};

    #[test]
    fn feedback_key_requires_exact_64_lowercase_hex() {
        let valid = "a".repeat(64);
        assert!(feedback_key(&valid).is_ok());
        assert!(is_valid_feedback_key(&format!("instrukt:feedback:{valid}")));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}",
            "A".repeat(64)
        )));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}",
            "a".repeat(63)
        )));
        assert!(!is_valid_feedback_key(&format!(
            "instrukt:feedback:{}:extra",
            "a".repeat(64)
        )));
        assert!(feedback_key("not-hex").is_err());
    }
}
