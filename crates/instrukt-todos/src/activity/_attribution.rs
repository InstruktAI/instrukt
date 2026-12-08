//! Work's implementation of the runner's [`SessionAttribution`] seam
//! (`project/instrukt/spec/feature/work/governed-activity`, Session attribution).

use instrukt_core::home::Home;
use instrukt_runner::interfaces::{AttributionScope, SessionAttribution, SessionAttributionRecord};

use super::{ActivityStore, EntryScope, SessionAttributionRow};

/// Records runner-started, woken, rolled-over, and replaced sessions into
/// `state/activity.db`'s `session_attributions` table without touching
/// `governed_actions` or failing session startup.
#[derive(Debug, Clone)]
pub struct WorkSessionAttribution {
    home: Home,
}

impl WorkSessionAttribution {
    pub fn new(home: Home) -> Self {
        Self { home }
    }
}

impl SessionAttribution for WorkSessionAttribution {
    fn record(&self, record: &SessionAttributionRecord) {
        let scope = match &record.scope {
            AttributionScope::Project(slug) => EntryScope::Project(slug.clone()),
            AttributionScope::Company(slug) => EntryScope::Company(slug.clone()),
            AttributionScope::Platform => EntryScope::Global,
        };
        let row = SessionAttributionRow {
            session_id: record.session.to_string(),
            attributed_at: record.attributed_at,
            role: record.role.to_string(),
            provider: record.provider.clone(),
            model: record.model.clone(),
            model_version: record.model_version.clone(),
            scope,
            eval_fingerprint: record.eval_fingerprint.clone(),
        };
        if let Err(error) = ActivityStore::record_attribution(&self.home, &row) {
            tracing::warn!(
                event = "session_attribution_record_dropped",
                session = %record.session,
                role = %record.role,
                error = %error,
                "could not record session attribution; session startup unaffected"
            );
        }
    }
}
