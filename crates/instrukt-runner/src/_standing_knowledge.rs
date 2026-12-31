//! What a delivery to a standing session says about the knowledge published
//! when it was composed.
//!
//! The session outlives publications, and only it knows what it has read. A
//! delivery therefore states the current revision, the closure read states
//! the revision it returned, and the session compares the two.

use instrukt_core::docs::{ReadAccess, closure_revision, company_revision};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, SessionRef, SnippetId};
use instrukt_core::index::IndexEntry;
use instrukt_core::state_db::rusqlite::{OptionalExtension as _, params};

use crate::state::{self, RunnerState, StateError};

/// Shared event-handling procedure delivered for only-at-entry standing sessions.
pub(crate) const EVENT_HANDLING_OVERVIEW: &str = "general/procedure/event-handling/overview";

/// Shared event-handling procedure delivered for interruptible standing sessions
/// (its closure already requires [`EVENT_HANDLING_OVERVIEW`]).
pub(crate) const EVENT_HANDLING_INTERRUPTIBLE: &str =
    "general/procedure/event-handling/interruptible";

/// The applicable shared event-handling procedure for a standing responsibility's
/// fixed `interruptible` delivery setting.
pub(crate) const fn shared_event_handling(interruptible: bool) -> &'static str {
    if interruptible {
        EVENT_HANDLING_INTERRUPTIBLE
    } else {
        EVENT_HANDLING_OVERVIEW
    }
}

/// The paragraph that precedes the entries of every delivery to the session
/// answering `procedure` for `exact_home`.
pub(crate) fn notice(
    config_home: &Home,
    procedure: &str,
    exact_home: &str,
    interruptible: bool,
) -> String {
    let company = exact_home
        .strip_prefix("company:")
        .map(ProjectSlug::parse)
        .transpose();
    let closure_of = |target: &str| {
        company
            .as_ref()
            .map_err(ToString::to_string)
            .and_then(|company| {
                let access = company
                    .clone()
                    .map_or(ReadAccess::Full, ReadAccess::Company);
                let id = SnippetId::parse(target).map_err(|error| error.to_string())?;
                closure_revision(config_home, &id, &access).map_err(|error| error.to_string())
            })
    };
    let shared = shared_event_handling(interruptible);
    let include_shared = procedure != shared;
    let of_shared = include_shared.then(|| closure_of(shared));
    let of_procedure = closure_of(procedure);
    let of_company = match &company {
        Ok(Some(company)) => {
            Some(company_revision(config_home, company).map_err(|error| error.to_string()))
        }
        Ok(None) => None,
        Err(error) => Some(Err(error.to_string())),
    };
    let incomplete = of_procedure.is_err()
        || matches!(of_shared, Some(Err(_)))
        || matches!(of_company, Some(Err(_)));

    let mut text = String::from("Published knowledge when this was composed\n");
    if let Some(revision) = of_shared {
        text.push_str(&format!(
            "Shared event handling `{shared}`: revision {}\n",
            stated(shared, exact_home, revision)
        ));
    }
    text.push_str(&format!(
        "Procedure `{procedure}`: revision {}\n",
        stated(procedure, exact_home, of_procedure)
    ));
    if let Some(revision) = of_company {
        text.push_str(&format!(
            "Documents of this company: revision {}\n",
            stated(procedure, exact_home, revision)
        ));
    }
    if include_shared {
        text.push_str(&format!(
            "`instrukt docs get {shared} --closure` and `instrukt docs get {procedure} --closure` each state the revision they return. For each one, unless the last full read of it stated its revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.\n"
        ));
    } else {
        text.push_str(&format!(
            "`instrukt docs get {procedure} --closure` states the revision it returns. Unless the last one you read in full stated the revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.\n"
        ));
    }
    if exact_home.starts_with("company:") {
        text.push_str("Read a company document again before relying on it when you last read it under another revision of this company's documents.\n");
    }
    if incomplete {
        text.push_str("Where a revision is unavailable, make that read yourself. Until it succeeds, leave the work that depends on it unfinished and report the read that failed.\n");
    }
    text
}

fn stated(procedure: &str, exact_home: &str, revision: Result<String, String>) -> String {
    revision.unwrap_or_else(|error| {
        tracing::warn!(
            event = "standing_knowledge_unavailable",
            procedure,
            home = exact_home,
            error
        );
        "unavailable".to_owned()
    })
}

/// The notice for what waits to be delivered to `target`, or nothing when no
/// input waits or the session holds no standing responsibility.
pub(crate) fn for_waiting(
    state: &RunnerState,
    target: &SessionRef,
) -> Result<Option<String>, StateError> {
    let held = state
        .read(|conn, path| {
            let row = conn
                .query_row(
                    "SELECT procedure,exact_home,declaration FROM procedure_responsibilities
                     WHERE session=?1 AND EXISTS (
                       SELECT 1 FROM runtime_inputs
                       WHERE runtime=?2 AND session=?3 AND state='pending'
                         AND kind NOT IN ('github_mention','task','selection'))",
                    params![
                        target.to_string(),
                        target.runtime.as_str(),
                        target.id.as_str()
                    ],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(state::sql(path))?;
            row.map(|(procedure, home, declaration)| {
                let entry: IndexEntry = serde_json::from_str(&declaration)
                    .map_err(|error| state::invalid(path, error))?;
                Ok((procedure, home, entry.interruptible))
            })
            .transpose()
        })?
        .flatten();
    Ok(held.map(|(procedure, home, interruptible)| {
        notice(state.home(), &procedure, &home, interruptible)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::index::{GlobalIndex, IndexScope};
    use std::path::PathBuf;

    fn write_snippet(
        home: &Home,
        id: &str,
        domain: &str,
        rel_path: &str,
        required_reads: Vec<String>,
        body: &str,
    ) -> IndexEntry {
        let dest = home.docs_dir().join(rel_path);
        std::fs::create_dir_all(dest.parent().expect("parent dir")).expect("create docs dir");
        std::fs::write(&dest, body).expect("write snippet");
        IndexEntry {
            id: SnippetId::parse(id).expect("valid id"),
            description: "Synthetic test snippet.".into(),
            taxonomy: "procedure".into(),
            scope: IndexScope::Global,
            domain: domain.into(),
            path: PathBuf::from(rel_path),
            source_project: ProjectSlug::parse("docs-repo").expect("slug"),
            visibility: None,
            delivered_by: Vec::new(),
            superseded_by: Vec::new(),
            activation_trigger: None,
            role: None,
            subscriptions: Vec::new(),
            subscription_home: None,
            subscription_identity: Default::default(),
            subscription_attendance: Default::default(),
            required_reads,
            parameters: Vec::new(),
            interruptible: true,
            default_schedule: None,
            default_catch_up: None,
            default_subscriptions: Vec::new(),
            jail: None,
            content_sha256: None,
            compressed_source_sha256: None,
            compressed_content_sha256: None,
        }
    }

    fn published_home(include_shared: bool) -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().expect("temp home");
        let home = Home::at_user_home(dir.path().to_path_buf());
        let mut snippets = vec![write_snippet(
            &home,
            "reactions/procedure/respond",
            "reactions",
            "reactions/procedure/respond.md",
            Vec::new(),
            "---\ndescription: Handle events.\n---\n\n# Respond — Procedure\n\n## Goal\n\nHandle.\n",
        )];
        if include_shared {
            snippets.push(write_snippet(
                &home,
                EVENT_HANDLING_OVERVIEW,
                "general",
                "general/procedure/event-handling/overview.md",
                Vec::new(),
                "---\ndescription: Common event handling.\n---\n\n# Overview — Procedure\n\n## Goal\n\nCommon.\n",
            ));
            snippets.push(write_snippet(
                &home,
                EVENT_HANDLING_INTERRUPTIBLE,
                "general",
                "general/procedure/event-handling/interruptible.md",
                vec![EVENT_HANDLING_OVERVIEW.into()],
                "---\ndescription: Interruptible event handling.\n---\n\n# Interruptible — Procedure\n\n## Required reads\n\n- general/procedure/event-handling/overview\n\n## Goal\n\nInterruptible.\n",
            ));
        }
        let index = GlobalIndex {
            snippets,
            ..GlobalIndex::default()
        };
        let index_path = home.index_file();
        std::fs::create_dir_all(index_path.parent().expect("state dir")).expect("create state dir");
        std::fs::write(
            &index_path,
            serde_yaml_ng::to_string(&index).expect("serialize index"),
        )
        .expect("write index");
        (dir, home)
    }

    #[test]
    fn shared_event_handling_selects_interruptible_or_overview() {
        assert_eq!(shared_event_handling(true), EVENT_HANDLING_INTERRUPTIBLE);
        assert_eq!(shared_event_handling(false), EVENT_HANDLING_OVERVIEW);
    }

    #[test]
    fn notice_tracks_shared_and_avoids_duplication_when_procedure_is_shared() {
        let (_dir, home) = published_home(true);
        let access = ReadAccess::Full;
        let rev_overview = closure_revision(
            &home,
            &SnippetId::parse(EVENT_HANDLING_OVERVIEW).expect("overview id"),
            &access,
        )
        .expect("overview revision");
        let rev_interruptible = closure_revision(
            &home,
            &SnippetId::parse(EVENT_HANDLING_INTERRUPTIBLE).expect("interruptible id"),
            &access,
        )
        .expect("interruptible revision");
        let rev_respond = closure_revision(
            &home,
            &SnippetId::parse("reactions/procedure/respond").expect("respond id"),
            &access,
        )
        .expect("respond revision");

        let normalize = |text: String| {
            text.replace(&rev_interruptible, "<rev-interruptible>")
                .replace(&rev_overview, "<rev-overview>")
                .replace(&rev_respond, "<rev-respond>")
        };

        let interruptible = normalize(notice(
            &home,
            "reactions/procedure/respond",
            "project:docs-repo",
            true,
        ));
        insta::assert_snapshot!(interruptible, @r#"
        Published knowledge when this was composed
        Shared event handling `general/procedure/event-handling/interruptible`: revision <rev-interruptible>
        Procedure `reactions/procedure/respond`: revision <rev-respond>
        `instrukt docs get general/procedure/event-handling/interruptible --closure` and `instrukt docs get reactions/procedure/respond --closure` each state the revision they return. For each one, unless the last full read of it stated its revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.
        "#);

        let entry_only = normalize(notice(
            &home,
            "reactions/procedure/respond",
            "project:docs-repo",
            false,
        ));
        insta::assert_snapshot!(entry_only, @r#"
        Published knowledge when this was composed
        Shared event handling `general/procedure/event-handling/overview`: revision <rev-overview>
        Procedure `reactions/procedure/respond`: revision <rev-respond>
        `instrukt docs get general/procedure/event-handling/overview --closure` and `instrukt docs get reactions/procedure/respond --closure` each state the revision they return. For each one, unless the last full read of it stated its revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.
        "#);

        let self_shared = normalize(notice(
            &home,
            EVENT_HANDLING_OVERVIEW,
            "project:docs-repo",
            false,
        ));
        insta::assert_snapshot!(self_shared, @r#"
        Published knowledge when this was composed
        Procedure `general/procedure/event-handling/overview`: revision <rev-overview>
        `instrukt docs get general/procedure/event-handling/overview --closure` states the revision it returns. Unless the last one you read in full stated the revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.
        "#);
    }

    #[test]
    fn notice_reports_unavailable_shared_guidance_without_failing() {
        let (_dir, home) = published_home(false);
        let rev_respond = closure_revision(
            &home,
            &SnippetId::parse("reactions/procedure/respond").expect("respond id"),
            &ReadAccess::Full,
        )
        .expect("respond revision");
        let rendered = notice(
            &home,
            "reactions/procedure/respond",
            "project:docs-repo",
            false,
        )
        .replace(&rev_respond, "<rev-respond>");
        insta::assert_snapshot!(rendered, @r#"
        Published knowledge when this was composed
        Shared event handling `general/procedure/event-handling/overview`: revision unavailable
        Procedure `reactions/procedure/respond`: revision <rev-respond>
        `instrukt docs get general/procedure/event-handling/overview --closure` and `instrukt docs get reactions/procedure/respond --closure` each state the revision they return. For each one, unless the last full read of it stated its revision above and is still in front of you, read it again before handling any entry, and with it each domain and system read it names as omitted.
        Where a revision is unavailable, make that read yourself. Until it succeeds, leave the work that depends on it unfinished and report the read that failed.
        "#);
    }
}
