//! Adopted `InstruktAI/instrukt` checkout eligibility for local `edge`
//! self-updates (`project/instrukt/spec/domain/runner`, Preparing a local
//! candidate).
//!
//! Registration and adoption establish eligibility only — a local checkout
//! never supplies executable bytes or overrides the canonical remote source.

use instrukt_core::config::Admitted;
use instrukt_core::github::{self, ResolveError};
use instrukt_core::home::Home;
use instrukt_core::repository;

use super::_poll::RELEASE_REPOSITORY;

/// Whether this home currently has a registered, adopted `InstruktAI/instrukt`
/// checkout qualifying it for local `edge` builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckoutEligibility {
    /// At least one registered project resolves to `InstruktAI/instrukt` and
    /// its repository hooks are all current and executable.
    Eligible,
    /// No registered project qualifies (absent, different repository, or
    /// missing/outdated/damaged/non-executable hooks).
    NotEligible,
    /// A registered `InstruktAI/instrukt` project could not be inspected cleanly.
    Unreadable(String),
}

/// Cheap local-only hint used on `instrukt tick` to decide whether the due
/// `edge` self-update pass should be handed off to the finite maintenance
/// worker. Never runs Git or network I/O.
pub(crate) fn may_have_adopted_checkout(admitted: &Admitted) -> bool {
    !admitted.projects().is_empty()
}

/// Evaluates actual adopted-checkout eligibility across `admitted.projects()`
/// (including registered projects outside `considered`) without running any
/// remote Git fetch or trusting project slug alone.
pub(crate) fn check_adopted_checkout(
    home: &Home,
    admitted: &Admitted,
    api_url: &str,
) -> CheckoutEligibility {
    let mut unreadable: Option<String> = None;
    for project in admitted.projects() {
        if !project.checkout.is_dir() {
            continue;
        }
        let configured_matches = project
            .config
            .github_repository()
            .ok()
            .flatten()
            .is_some_and(|repo| repo.eq_ignore_ascii_case(RELEASE_REPOSITORY));
        let repo = match github::repository(&project.config, api_url, &project.checkout) {
            Ok(repo) => repo,
            Err(ResolveError::NoRepository { .. }) => continue,
            Err(err) => {
                if configured_matches && unreadable.is_none() {
                    unreadable = Some(format!("cannot verify checkout repository identity: {err}"));
                }
                continue;
            }
        };
        if !repo.eq_ignore_ascii_case(RELEASE_REPOSITORY) {
            continue;
        }
        match repository::hooks_status(home, &project.checkout) {
            Ok(status) if status.all_current_and_executable() => {
                return CheckoutEligibility::Eligible;
            }
            Ok(_) => {}
            Err(err) => {
                if unreadable.is_none() {
                    unreadable = Some(format!("cannot read checkout hook status: {err}"));
                }
            }
        }
    }
    match unreadable {
        Some(reason) => CheckoutEligibility::Unreadable(reason),
        None => CheckoutEligibility::NotEligible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, PROJECT_SCHEMA_VERSION};
    use instrukt_core::{fsx, git};

    fn make_home() -> (tempfile::TempDir, Home) {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        std::fs::create_dir_all(home.state_dir()).unwrap();
        let yaml = format!("schema_version: {GLOBAL_SCHEMA_VERSION}\nchannel: edge\n");
        fsx::atomic_write(&home.global_config(), yaml.as_bytes()).unwrap();
        (dir, home)
    }

    fn init_repo(dir: &std::path::Path, project_slug: &str, github_repo: &str) {
        std::fs::create_dir_all(dir).unwrap();
        git::run(dir, ["init", "-q", "--initial-branch=main"]).unwrap();
        git::run(dir, ["config", "user.name", "Test"]).unwrap();
        git::run(dir, ["config", "user.email", "test@example.test"]).unwrap();
        git::run(dir, ["config", "commit.gpgsign", "false"]).unwrap();
        let yaml = format!(
            "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: {project_slug}\ngithub:\n  repository: {github_repo}\n"
        );
        std::fs::write(dir.join("instrukt.yaml"), yaml).unwrap();
        git::run(dir, ["add", "."]).unwrap();
        git::run(dir, ["commit", "-q", "-m", "seed"]).unwrap();
    }

    fn register_project(home: &Home, slug: &str, checkout: &std::path::Path) {
        let commit = git::run(checkout, ["rev-parse", "HEAD"]).unwrap();
        let pub_dir = home.publication_state_dir();
        std::fs::create_dir_all(&pub_dir).unwrap();
        let yaml = format!(
            "project: {slug}\ncommit: {}\ncheckout: {}\n",
            commit.trim(),
            checkout.display()
        );
        std::fs::write(pub_dir.join(format!("{slug}.yaml")), yaml).unwrap();
    }

    #[test]
    fn eligibility_requires_registered_repo_match_and_current_executable_hooks() {
        let (dir, home) = make_home();

        // Matching slug alone with unrelated GitHub repo does not qualify.
        let wrong_repo = dir.path().join("wrong");
        init_repo(&wrong_repo, "instrukt", "OtherOrg/instrukt");
        repository::install_hooks(&home, &wrong_repo).unwrap();
        register_project(&home, "instrukt", &wrong_repo);
        let admitted = Admitted::load(&home).unwrap().generation;
        assert!(may_have_adopted_checkout(&admitted));
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );

        // Matching canonical repo with incomplete/removed hooks does not qualify.
        let real_repo = dir.path().join("real");
        init_repo(&real_repo, "my-alias", RELEASE_REPOSITORY);
        register_project(&home, "my-alias", &real_repo);
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );

        // Installing current executable hooks qualifies even with a non-matching slug
        // and with todos/events switched off (outside `considered`).
        repository::install_hooks(&home, &real_repo).unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::Eligible
        );

        // Removing the checkout loses eligibility cleanly.
        std::fs::remove_dir_all(&real_repo).unwrap();
        let admitted = Admitted::load(&home).unwrap().generation;
        assert_eq!(
            check_adopted_checkout(&home, &admitted, "https://api.github.com"),
            CheckoutEligibility::NotEligible
        );
    }
}
