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

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use instrukt_core::fsx::LockGuard;
    use instrukt_core::ids::{ProjectSlug, RoleName, SessionRef};
    use jiff::Timestamp;

    use super::*;

    #[test]
    fn session_attribution_records_metadata_writes_zero_governed_actions_and_fails_open_when_locked()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        let sink = WorkSessionAttribution::new(home.clone());
        let ts: Timestamp = "2026-12-08T08:00:00Z".parse().unwrap();

        let rec = SessionAttributionRecord {
            session: SessionRef::parse("t3:sess-company-1").unwrap(),
            attributed_at: ts,
            role: RoleName::parse("company-agent").unwrap(),
            provider: Some("claudeAgent".into()),
            model: Some("claude-sonnet-5-5".into()),
            model_version: None,
            scope: AttributionScope::Company(ProjectSlug::parse("acme").unwrap()),
            eval_fingerprint: Some("sha256:fp1".into()),
        };
        sink.record(&rec);

        let snap = ActivityStore::read_all(&home).unwrap();
        assert_eq!(snap.governed_actions.len(), 0);
        assert_eq!(snap.session_attributions.len(), 1);
        assert_eq!(snap.session_attributions[0].session_id, "t3:sess-company-1");
        assert_eq!(
            snap.session_attributions[0].provider.as_deref(),
            Some("claudeAgent")
        );
        assert_eq!(
            snap.session_attributions[0].model.as_deref(),
            Some("claude-sonnet-5-5")
        );
        assert_eq!(
            snap.session_attributions[0].eval_fingerprint.as_deref(),
            Some("sha256:fp1")
        );

        // Holding state/activity.lock externally causes fail-open (no panic/error).
        let _held = LockGuard::acquire(&home.activity_lock_file(), Duration::from_secs(1)).unwrap();
        let rec2 = SessionAttributionRecord {
            session: SessionRef::parse("t3:sess-blocked").unwrap(),
            ..rec
        };
        sink.record(&rec2);

        // Previous row remains intact; blocked write was dropped cleanly.
        let snap2 = ActivityStore::read_all(&home).unwrap();
        assert_eq!(snap2.session_attributions.len(), 1);
        assert_eq!(snap2.governed_actions.len(), 0);
    }
}
