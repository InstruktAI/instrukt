//! `instrukt repo commit`: an attributed commit — the acting agent as
//! author, the session it ran in and the caller's declaration of human
//! involvement as trailers, and the work item when given. What the
//! environment does not resolve is left out, never guessed. In an adopted
//! project it also takes the author's review-routing choice and, for a
//! no-review choice, has work record the commit's exemption once the commit
//! exists (`project/instrukt/spec/feature/repository/attributed-commit`,
//! Review routing).

use std::path::{Component, Path};
use std::time::Instant;

use crate::config::{CONFIG_FILE_NAME, Configuration, Env, Layer, Module};
use crate::docs::{self, ValidationRequest};
use crate::git;
use crate::home::Home;
use crate::ids::{CommitSha, TodoSlug};
use crate::interfaces::{CommitExemption, CoreWiring};
use crate::publication::{self, RepositoryView, UnitsOutcome};

use super::_error::RepositoryError;
use super::_git;

/// The trailer keys instrukt owns, each with the door that supplies its
/// fact. A caller's message holding any of them is refused.
pub const OWNED_TRAILERS: [(&str, &str); 4] = [
    (
        "Session",
        "the active runtime's session variable (instrukt writes it when one is set)",
    ),
    ("Human-Involved", "`--human-involved true|false`"),
    ("Todo", "`--todo <slug>`"),
    ("Planned-Todo", "`--todo <slug>`"),
];

/// What the caller asks to commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitRequest {
    /// The caller's message: a subject and an explanatory body.
    pub message: String,
    /// The caller's declaration of whether a human was involved.
    pub human_involved: bool,
    /// The work item the commit belongs to.
    pub todo: Option<TodoSlug>,
    /// The author's review-routing choice; required in an adopted project.
    pub routing: Option<ReviewRouting>,
}

/// The either-or of `general/policy/commits`: the commit goes to the
/// independent review of a head that contains it, or it owes none for the
/// stated basis. It is never written as a trailer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewRouting {
    Review,
    Exempt(String),
}

impl ReviewRouting {
    /// The choice the command's `--review` flag and `--exempt <basis>`
    /// option state; none when neither is given, refused when both are.
    pub fn from_options(
        review: bool,
        exempt: Option<String>,
    ) -> Result<Option<Self>, RepositoryError> {
        match (review, exempt) {
            (true, Some(_)) => Err(RepositoryError::RoutingBoth),
            (true, None) => Ok(Some(Self::Review)),
            (false, Some(basis)) => Ok(Some(Self::Exempt(basis))),
            (false, None) => Ok(None),
        }
    }
}

/// What an admitted routing choice asks of the commit once it exists.
enum Admitted<'a> {
    /// Nothing is recorded: a review choice, or no choice outside an
    /// adopted project.
    Nothing,
    /// Work records the commit's exemption with this basis.
    Exemption {
        basis: &'a str,
        port: &'a dyn CommitExemption,
    },
}

/// Admits the routing choice before anything is committed: in an adopted
/// project exactly one choice with a non-empty basis, and a no-review
/// choice only while work's exemption admission is wired; outside one a
/// no-review choice is refused, since no review evidence is kept there.
fn admit_routing<'a>(
    adopted: bool,
    routing: Option<&'a ReviewRouting>,
    port: Option<&'a dyn CommitExemption>,
) -> Result<Admitted<'a>, RepositoryError> {
    match (adopted, routing) {
        (_, Some(ReviewRouting::Review)) | (false, None) => Ok(Admitted::Nothing),
        (false, Some(ReviewRouting::Exempt(_))) => Err(RepositoryError::ExemptOutsideProject),
        (true, None) => Err(RepositoryError::RoutingMissing),
        (true, Some(ReviewRouting::Exempt(basis))) if basis.trim().is_empty() => {
            Err(RepositoryError::RoutingBasisEmpty)
        }
        (true, Some(ReviewRouting::Exempt(basis))) => match port {
            Some(port) => Ok(Admitted::Exemption { basis, port }),
            None => Err(RepositoryError::ExemptionUnavailable),
        },
    }
}

/// The association a commit names with a work item.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TodoTrailer {
    Recorded(TodoSlug),
    Planned(TodoSlug),
}

/// Makes an attributed commit in the repository containing `cwd`, running
/// the project's own hooks as any commit does; returns its id. A message
/// carrying an owned trailer, and a routing choice [`admit_routing`]
/// refuses, are refused before anything is committed. A no-review choice is
/// recorded as the commit's exemption once the commit exists; when that
/// fails the commit stands and [`RepositoryError::ExemptionNotRecorded`]
/// names it with the door.
pub fn commit(
    home: &Home,
    cwd: &Path,
    env: &Env,
    wiring: &CoreWiring,
    request: &CommitRequest,
) -> Result<CommitSha, RepositoryError> {
    let started = Instant::now();
    refuse_owned_trailers(&request.message)?;
    let root = _git::root(cwd)?;
    let configuration = Configuration::load(home, Some(&root))?;
    let adopted = configuration.project()?.is_some();
    let branch = if adopted && configuration.module_enabled(Module::Todos)? {
        let branch = git::run(&root, ["branch", "--show-current"])?;
        if branch == crate::github::default_branch(&root)? {
            return Err(RepositoryError::CanonicalAuthoring);
        }
        Some(branch)
    } else {
        None
    };
    let admitted = admit_routing(
        adopted,
        request.routing.as_ref(),
        wiring.commit_exemption.as_deref(),
    )?;
    if adopted {
        doc_gate(home, &root, wiring, branch.as_deref())?;
    }
    let author = author(&configuration, env, wiring)?;
    let caller = configuration.caller(env)?;
    let session = caller.as_ref().map(ToString::to_string);
    let todo = match &request.todo {
        Some(slug) => Some(todo_trailer(&configuration, wiring, slug)?),
        None => None,
    };
    let message = compose(
        &request.message,
        session.as_deref(),
        request.human_involved,
        todo.as_ref(),
    );
    let mut args: Vec<String> = vec![
        "commit".into(),
        "--quiet".into(),
        "--cleanup=whitespace".into(),
        "--message".into(),
        message,
    ];
    if let Some(author) = &author {
        args.push(format!("--author={author}"));
    }
    git::run_with_hooks(cwd, &args)?;
    let sha = CommitSha::parse(&git::run(cwd, ["rev-parse", "HEAD"])?)?;
    tracing::debug!(
        event = "commit_created",
        sha = %sha,
        agent_author = author.is_some(),
        session = session.is_some(),
        human_involved = request.human_involved,
        duration_ms = started.elapsed().as_millis() as u64,
    );
    if let Admitted::Exemption { basis, port } = admitted {
        if let Err(cause) = port.exempt(&sha, basis, caller.as_ref()) {
            tracing::warn!(event = "commit_exemption_not_recorded", sha = %sha, error = %cause);
            return Err(RepositoryError::ExemptionNotRecorded {
                commit: sha,
                basis: basis.to_owned(),
                cause,
            });
        }
        tracing::debug!(event = "commit_exemption_recorded", sha = %sha);
    }
    Ok(sha)
}

/// Selects the target todo lens for `doc_gate` from the current git branch.
/// Only a pre-fold todo work branch (`<slug>/work`, where `<slug>` is a valid
/// [`TodoSlug`]) evaluates under `Lens::Target(<slug>)`, because only work
/// branches fold before reaching the canonical branch; all other branches land
/// unfolded and use `Lens::Current`.
fn work_branch_target(branch: &str) -> Option<TodoSlug> {
    branch
        .strip_suffix("/work")
        .and_then(|slug| TodoSlug::parse(slug).ok())
}

/// Runs the fail-fast documentation gate against the staged index whenever the
/// staged diff touches any path under `docs/`: validation, compressed-unit
/// inspection, and runtime entrypoint budgets in one aggregated pass. Unit and
/// budget checks evaluate under `Lens::Target(<slug>)` on a pre-fold
/// `<slug>/work` branch and `Lens::Current` on every other branch, reusing
/// `known_branch` when the caller already queried the current branch and
/// reading it lazily only after confirming `docs/` paths are staged.
fn doc_gate(
    home: &Home,
    root: &Path,
    wiring: &CoreWiring,
    known_branch: Option<&str>,
) -> Result<(), RepositoryError> {
    let touched = git::run_bytes(
        root,
        ["diff", "--cached", "--name-only", "-z", "--", "docs"],
    )?;
    if touched.is_empty() {
        return Ok(());
    }
    let mut diagnostics = Vec::new();
    let staged = materialize_staged_docs(root)?;
    if staged.path().join(CONFIG_FILE_NAME).is_file() {
        crate::config::bring_current(home, &Layer::Project(staged.path().to_path_buf()))?;
    }
    let todos = Configuration::load(home, Some(staged.path()))?.module_enabled(Module::Todos)?;
    let validation_wiring = CoreWiring {
        todo_existence: wiring.todo_existence.clone().filter(|_| todos),
        flavor_roles: wiring.flavor_roles.clone().filter(|_| todos),
        ..wiring.clone()
    };
    let validation = docs::validate(&ValidationRequest {
        repo_root: staged.path(),
        home,
        paths: &[],
        wiring: &validation_wiring,
    })?;
    for finding in validation.findings {
        diagnostics.push(format!("validate: {finding}"));
    }
    drop(staged);

    let target = match known_branch {
        Some(branch) => work_branch_target(branch),
        None => work_branch_target(&git::run(root, ["branch", "--show-current"])?),
    };
    let view = RepositoryView::Index { root, index: None };
    let units = publication::inspect_units_in_view(view, target.as_ref())?;
    if units.outcome() != UnitsOutcome::NothingToCompress {
        for item in &units.stale {
            diagnostics.push(format!(
                "units: stale {} ({}): renew {} declaring source_sha256 {}",
                item.source, item.file, item.unit, item.source_sha256
            ));
        }
        for item in &units.missing {
            diagnostics.push(format!(
                "units: missing {} ({}): write {} declaring source_sha256 {}",
                item.source, item.file, item.unit, item.source_sha256
            ));
        }
        for unit in &units.orphaned {
            diagnostics.push(format!(
                "units: orphaned {unit}: its source no longer exists or is outside compression scope; remove it"
            ));
        }
        for finding in &units.findings {
            diagnostics.push(format!("units: {finding}"));
        }
    }

    let budget = publication::check_budget_in_view(view, target.as_ref())?;
    if !budget.passed() {
        for entry in budget
            .entrypoints
            .iter()
            .filter(|entry| entry.over_budget())
        {
            diagnostics.push(format!(
                "budget: {}: {} B / {} B (over budget)",
                entry.runtime, entry.bytes, entry.cap
            ));
        }
        for finding in &budget.findings {
            let runtime = finding
                .runtime
                .as_deref()
                .map(|runtime| format!("{runtime}: "))
                .unwrap_or_default();
            diagnostics.push(format!(
                "budget: {runtime}{}: {}: {}",
                finding.path,
                finding.kind.code(),
                finding.kind.detail()
            ));
        }
    }

    tracing::debug!(
        event = "commit_doc_gate",
        passed = diagnostics.is_empty(),
        issues = diagnostics.len(),
    );
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(RepositoryError::DocGate { diagnostics })
    }
}

/// Materializes stage-0 regular files matching `instrukt.yaml` and `docs/`
/// from the repository's git index into a private temporary directory so
/// `docs::validate` evaluates exactly what `git commit` will record.
fn materialize_staged_docs(root: &Path) -> Result<tempfile::TempDir, RepositoryError> {
    let staged = crate::fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-commit-gate-"))
        .map_err(|source| RepositoryError::Create {
            path: std::env::temp_dir(),
            source,
        })?;
    let listing = git::run_on_index(
        root,
        None,
        ["ls-files", "--stage", "-z", "--", CONFIG_FILE_NAME, "docs"],
        b"",
    )?;
    let mut wanted: Vec<(String, String)> = Vec::new();
    for record in listing.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let record = String::from_utf8_lossy(record);
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let mut meta = meta.split(' ');
        let (Some(mode), Some(object), Some(stage)) = (meta.next(), meta.next(), meta.next())
        else {
            continue;
        };
        if stage != "0" || !matches!(mode, "100644" | "100755") {
            continue;
        }
        wanted.push((object.to_owned(), path.to_owned()));
    }
    if wanted.is_empty() {
        return Ok(staged);
    }
    let input: String = wanted
        .iter()
        .map(|(object, _)| format!("{object}\n"))
        .collect();
    let output = git::run_with_input(root, ["cat-file", "--batch"], input.as_bytes())?;
    let mut rest = output.as_slice();
    for (object, rel) in wanted {
        let (contents, after) = git::next_batch_blob(rest).ok_or_else(|| {
            RepositoryError::Publication(publication::PublicationError::UnreadableObject {
                object,
                path: rel.clone(),
            })
        })?;
        rest = after;
        let rel_path = Path::new(&rel);
        if !rel_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        {
            return Err(RepositoryError::Publication(
                publication::PublicationError::UnsafePath { path: rel },
            ));
        }
        let target = staged.path().join(rel_path);
        if let Some(parent) = target.parent() {
            crate::fsx::create_dir_all(parent).map_err(|source| RepositoryError::Create {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        crate::fsx::write(&target, contents).map_err(|source| RepositoryError::Create {
            path: target,
            source,
        })?;
    }
    Ok(staged)
}

/// The author of an attributed commit: the verified bot of the acting
/// session's recorded role, else the acting agent's configured author;
/// `None` when neither resolves, leaving git's own.
fn author(
    configuration: &Configuration,
    env: &Env,
    wiring: &CoreWiring,
) -> Result<Option<String>, RepositoryError> {
    let Some(caller) = configuration.caller(env)? else {
        return agent_author(configuration, env);
    };
    match wiring
        .session_role
        .as_ref()
        .map(|lookup| lookup.role(&caller))
        .transpose()?
        .flatten()
    {
        Some(role) => {
            let actors = wiring.github_actors.as_ref().ok_or_else(|| {
                crate::github::AppError::Setup(
                    "verified actor capability unavailable; configure github.apps".into(),
                )
            })?;
            Ok(Some(actors.actor(role.as_str())?.author()))
        }
        None => agent_author(configuration, env),
    }
}

/// Makes the root commit of the repository at `root` from everything its
/// working tree holds, on the branch it stands on: the one commit instrukt
/// composes on a default branch, because it creates that branch
/// (`project/instrukt/spec/domain/repository`, Company home adoption). It
/// is attributed as [`commit`] attributes, `Human-Involved:` as the caller
/// declares it; the repository has no hooks to run.
pub(super) fn root_commit(
    home: &Home,
    root: &Path,
    env: &Env,
    wiring: &CoreWiring,
    message: &str,
    human_involved: bool,
) -> Result<CommitSha, RepositoryError> {
    refuse_owned_trailers(message)?;
    let configuration = Configuration::load(home, Some(root))?;
    let author = author(&configuration, env, wiring)?;
    let session = session(&configuration, env)?;
    let message = compose(message, session.as_deref(), human_involved, None);
    git::run(root, ["add", "--all"])?;
    let mut args: Vec<String> = vec![
        "commit".into(),
        "--quiet".into(),
        "--cleanup=whitespace".into(),
        "--message".into(),
        message,
    ];
    if let Some(author) = &author {
        args.push(format!("--author={author}"));
    }
    git::run(root, &args)?;
    Ok(CommitSha::parse(&git::run(root, ["rev-parse", "HEAD"])?)?)
}

/// Refuses a message with a line whose key is a trailer instrukt owns, in
/// any letter case.
fn refuse_owned_trailers(message: &str) -> Result<(), RepositoryError> {
    for (index, line) in message.lines().enumerate() {
        let Some((key, _)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if let Some((owned, door)) = OWNED_TRAILERS
            .iter()
            .find(|(owned, _)| owned.eq_ignore_ascii_case(key))
        {
            return Err(RepositoryError::OwnedTrailer {
                line: index + 1,
                text: line.to_owned(),
                key: owned,
                door,
            });
        }
    }
    Ok(())
}

/// The verified agent's configured git author; `None` when agent identity
/// is unresolved. A known agent without a usable author is refused.
fn agent_author(
    configuration: &Configuration,
    env: &Env,
) -> Result<Option<String>, RepositoryError> {
    let Some(caller) = configuration.caller_identity(env)? else {
        return Ok(None);
    };
    let Some(agent) = caller.agent else {
        return Ok(None);
    };
    if configuration.agent_git_author(&agent)?.is_none() {
        return Err(RepositoryError::AgentAuthorMissing { agent });
    }
    let author = configuration.get_str(&format!("agents.{agent}.git_author"), env)?;
    if !is_name_and_email(&author) {
        return Err(RepositoryError::AgentAuthorMalformed {
            agent,
            value: author,
        });
    }
    Ok(Some(author))
}

/// `Name <email>`: anything else makes git search earlier commits for a
/// matching author, which would be a guess.
fn is_name_and_email(author: &str) -> bool {
    let Some((name, rest)) = author.split_once('<') else {
        return false;
    };
    let Some(email) = rest.strip_suffix('>') else {
        return false;
    };
    !name.trim().is_empty() && !email.trim().is_empty() && !email.contains(['<', '>'])
}

/// `<runtime>:<id>` of the active runtime; `None` when no runtime's session
/// variable is set.
fn session(configuration: &Configuration, env: &Env) -> Result<Option<String>, RepositoryError> {
    Ok(configuration
        .caller(env)?
        .map(|session| session.to_string()))
}

/// The association to write for `slug`: as given while todos is off (or the
/// project has no slug to ask about); with todos on, recorded when the item
/// exists and planned otherwise.
fn todo_trailer(
    configuration: &Configuration,
    wiring: &CoreWiring,
    slug: &TodoSlug,
) -> Result<TodoTrailer, RepositoryError> {
    if !configuration.module_enabled(Module::Todos)? {
        return Ok(TodoTrailer::Recorded(slug.clone()));
    }
    let (Some(existence), Some(project)) = (&wiring.todo_existence, configuration.project()?)
    else {
        return Ok(TodoTrailer::Recorded(slug.clone()));
    };
    Ok(if existence.todo_exists(&project, slug)? {
        TodoTrailer::Recorded(slug.clone())
    } else {
        TodoTrailer::Planned(slug.clone())
    })
}

/// The caller's message followed, after a blank line, by instrukt's
/// trailers in their fixed order.
fn compose(
    message: &str,
    session: Option<&str>,
    human_involved: bool,
    todo: Option<&TodoTrailer>,
) -> String {
    let mut out = message.trim_end().to_owned();
    out.push_str("\n\n");
    if let Some(session) = session {
        out.push_str(&format!("{}: {session}\n", OWNED_TRAILERS[0].0));
    }
    out.push_str(&format!("{}: {human_involved}\n", OWNED_TRAILERS[1].0));
    match todo {
        Some(TodoTrailer::Recorded(slug)) => {
            out.push_str(&format!("{}: {slug}\n", OWNED_TRAILERS[2].0))
        }
        Some(TodoTrailer::Planned(slug)) => {
            out.push_str(&format!("{}: {slug}\n", OWNED_TRAILERS[3].0))
        }
        None => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owned_key_is_refused_in_any_letter_case_and_others_pass() {
        assert!(refuse_owned_trailers("subject\n\nbody\nSigned-off-by: a <a@b>").is_ok());
        for (key, _) in OWNED_TRAILERS {
            let message = format!("subject\n\n{}: x", key.to_lowercase());
            match refuse_owned_trailers(&message) {
                Err(RepositoryError::OwnedTrailer {
                    line, key: refused, ..
                }) => {
                    assert_eq!(line, 3);
                    assert_eq!(refused, key);
                }
                other => panic!("{key}: {other:?}"),
            }
        }
    }

    #[test]
    fn only_name_and_email_is_taken_as_an_author() {
        assert!(is_name_and_email("Agent Smith <agent@example.test>"));
        for bad in ["agent", "<a@b>", "Agent <>", "Agent <a@b", "A <a<b>"] {
            assert!(!is_name_and_email(bad), "{bad}");
        }
    }

    #[test]
    fn trailers_follow_a_blank_line_in_their_fixed_order() {
        let slug = TodoSlug::parse("t").unwrap();
        let composed = compose(
            "subject\n\nbody\n\n",
            Some("host:1"),
            true,
            Some(&TodoTrailer::Planned(slug)),
        );
        let lines: Vec<&str> = composed.lines().collect();
        let keys: Vec<&str> = lines[4..]
            .iter()
            .map(|line| line.split_once(':').map_or("", |(key, _)| key))
            .collect();
        assert!(lines[3].is_empty());
        assert_eq!(
            keys,
            [
                OWNED_TRAILERS[0].0,
                OWNED_TRAILERS[1].0,
                OWNED_TRAILERS[3].0
            ]
        );
        let bare = compose("subject", None, false, None);
        assert_eq!(bare.lines().count(), 3);
    }

    struct Recording;

    impl CommitExemption for Recording {
        fn exempt(
            &self,
            _commit: &CommitSha,
            _basis: &str,
            _caller: Option<&crate::ids::SessionRef>,
        ) -> Result<(), crate::interfaces::InterfaceError> {
            Ok(())
        }
    }

    #[test]
    fn both_routing_options_together_are_refused() {
        assert!(matches!(
            ReviewRouting::from_options(true, Some("typo".into())),
            Err(RepositoryError::RoutingBoth)
        ));
    }

    #[test]
    fn the_review_flag_alone_is_the_review_choice() {
        assert_eq!(
            ReviewRouting::from_options(true, None).unwrap(),
            Some(ReviewRouting::Review)
        );
    }

    #[test]
    fn an_exempt_basis_alone_is_the_no_review_choice() {
        assert!(matches!(
            ReviewRouting::from_options(false, Some("typo".into())),
            Ok(Some(ReviewRouting::Exempt(_)))
        ));
    }

    #[test]
    fn neither_option_is_no_choice() {
        assert_eq!(ReviewRouting::from_options(false, None).unwrap(), None);
    }

    #[test]
    fn an_adopted_project_refuses_a_commit_without_a_choice() {
        assert!(matches!(
            admit_routing(true, None, Some(&Recording)),
            Err(RepositoryError::RoutingMissing)
        ));
    }

    #[test]
    fn an_adopted_project_refuses_an_exemption_with_a_blank_basis() {
        let blank = ReviewRouting::Exempt(" \n".into());
        assert!(matches!(
            admit_routing(true, Some(&blank), Some(&Recording)),
            Err(RepositoryError::RoutingBasisEmpty)
        ));
    }

    #[test]
    fn an_exemption_is_refused_while_works_admission_is_not_wired() {
        let exempt = ReviewRouting::Exempt("fixes a typo".into());
        assert!(matches!(
            admit_routing(true, Some(&exempt), None),
            Err(RepositoryError::ExemptionUnavailable)
        ));
    }

    #[test]
    fn an_adopted_projects_exemption_is_handed_to_works_admission() {
        let exempt = ReviewRouting::Exempt("fixes a typo".into());
        assert!(matches!(
            admit_routing(true, Some(&exempt), Some(&Recording)),
            Ok(Admitted::Exemption { .. })
        ));
    }

    #[test]
    fn outside_an_adopted_project_a_commit_needs_no_choice() {
        assert!(matches!(
            admit_routing(false, None, None),
            Ok(Admitted::Nothing)
        ));
    }

    #[test]
    fn outside_an_adopted_project_an_exemption_is_refused() {
        let exempt = ReviewRouting::Exempt("fixes a typo".into());
        assert!(matches!(
            admit_routing(false, Some(&exempt), Some(&Recording)),
            Err(RepositoryError::ExemptOutsideProject)
        ));
    }

    #[test]
    fn valid_work_branch_selects_target_slug() {
        assert_eq!(
            work_branch_target("wave/work"),
            Some(TodoSlug::parse("wave").unwrap())
        );
    }

    #[test]
    fn non_work_branch_uses_current_lens() {
        assert_eq!(work_branch_target("docs/wave"), None);
    }

    #[test]
    fn work_branch_with_invalid_slug_uses_current_lens() {
        assert_eq!(work_branch_target("BadCase/work"), None);
    }

    #[test]
    fn every_routing_refusal_names_both_options_and_the_policy() {
        let refusals = [
            RepositoryError::RoutingMissing,
            RepositoryError::RoutingBoth,
            RepositoryError::RoutingBasisEmpty,
            RepositoryError::ExemptOutsideProject,
            RepositoryError::ExemptionUnavailable,
        ]
        .map(|refusal| refusal.to_string());
        insta::assert_snapshot!("routing-refusals", refusals.join("\n\n"));
    }
}
