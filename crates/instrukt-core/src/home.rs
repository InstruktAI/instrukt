//! The home: `~/.instrukt`, the fixed place on this computer holding
//! publication and state (architecture overview, "The home").
//!
//! Every path into the home is named here, so no context spells a home path
//! of its own. `INSTRUKT_HOME` selects an isolated root; otherwise the root
//! sits below `HOME`. Secrets belong to the selected Instrukt root.

use std::path::{Path, PathBuf};

use crate::ids::{DomainName, ProjectSlug};

/// The directory name of the home below the user's home directory.
pub const HOME_DIR_NAME: &str = ".instrukt";

pub const WORKSPACES_DIR_NAME: &str = "workspaces";
pub const WORKSPACE_LOCK_FILE_NAME: &str = "workspace.lock";

/// The home could not be located.
#[derive(Debug, thiserror::Error)]
pub enum HomeError {
    #[error("HOME is not set; instrukt locates its home at $HOME/{HOME_DIR_NAME}")]
    HomeUnset,
    #[error("development execution requires a distinct INSTRUKT_HOME")]
    DevelopmentNeedsIsolation,
    #[error(
        "development builds refuse to run against the live home {}; use `scripts/dev-instrukt` or set INSTRUKT_HOME to an isolated directory",
        live.display()
    )]
    DevelopmentLiveHome { live: PathBuf },
}

/// How one command opens the home, decided once per command by its catalog
/// owner. Owners never read the command: they read the opening's
/// properties ([`Opening::older_documents`], [`Opening::store_access`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opening {
    /// A command that writes: older machine-owned documents and owned stores
    /// behind this build are refused; stores are read live; the entry writes.
    Write,
    /// A command that only reads, live: refuses what is behind, writes nothing.
    Read,
    /// A read that leaves stores and their side files as found: refuses what
    /// is behind and reads stores from a sidecar-free image. A command that
    /// learns after admission that it writes turns writing then.
    Quiet,
    /// The diagnostic reads: older machine-owned documents read converted in
    /// memory, stores from a sidecar-free image; nothing is ever migrated.
    Diagnostic,
    /// The upgrade boundary (`instrukt install`, `instrukt backup restore`):
    /// reads older documents converted in memory until it has migrated them,
    /// and reads stores live.
    Boundary,
}

/// What a read does with a machine-owned document older than this build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OlderDocuments {
    /// Refuse it, naming the `instrukt install` door.
    Refuse,
    /// Read it converted in memory; nothing is written.
    ConvertInMemory,
}

/// How a lock-free read reaches an owned store's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreAccess {
    /// Through SQLite on disk, seeing later commits.
    Live,
    /// Through an in-memory image that leaves the file and its side files as
    /// found.
    Snapshot,
}

impl Opening {
    pub fn older_documents(self) -> OlderDocuments {
        match self {
            Self::Diagnostic | Self::Boundary => OlderDocuments::ConvertInMemory,
            Self::Write | Self::Read | Self::Quiet => OlderDocuments::Refuse,
        }
    }

    pub fn store_access(self) -> StoreAccess {
        match self {
            Self::Quiet | Self::Diagnostic => StoreAccess::Snapshot,
            Self::Write | Self::Read | Self::Boundary => StoreAccess::Live,
        }
    }
}

/// Paths into one home, with the [`Opening`] its command opened it with.
/// Holds no open resources; creating one touches nothing on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Home {
    user_home: PathBuf,
    root: PathBuf,
    state_dir: PathBuf,
    machine_user_home: PathBuf,
    development: bool,
    opening: Opening,
}

// Resolve an existing ancestor even when first use has not created the
// state directory yet.
fn canonical_location(path: &Path) -> PathBuf {
    match path.canonicalize() {
        Ok(path) => path,
        Err(_) => match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => canonical_location(parent).join(name),
            _ => path.to_path_buf(),
        },
    }
}

impl Home {
    /// The home of the user whose `HOME` the process runs with.
    pub fn from_env() -> Result<Self, HomeError> {
        Self::from_env_with(
            crate::BUILD,
            std::env::var_os("HOME").map(PathBuf::from),
            std::env::var_os("INSTRUKT_HOME").map(PathBuf::from),
            std::env::var_os("INSTRUKT_DEVELOPMENT").as_deref() == Some(std::ffi::OsStr::new("1")),
        )
    }

    fn from_env_with(
        build: crate::BuildIdentity,
        home: Option<PathBuf>,
        instrukt_home: Option<PathBuf>,
        development: bool,
    ) -> Result<Self, HomeError> {
        match home {
            Some(home) if !home.as_os_str().is_empty() => {
                let mut selected = Self::at_user_home(home);
                if let Some(root) = instrukt_home.filter(|s| !s.as_os_str().is_empty()) {
                    selected.root = root;
                    selected.state_dir = canonical_location(&selected.root.join("state"));
                }
                let live = selected.machine_user_home.join(HOME_DIR_NAME);
                if build == crate::BuildIdentity::Development
                    && crate::fsx::path_under(&selected.root, &live)
                {
                    return Err(HomeError::DevelopmentLiveHome { live });
                }
                if development {
                    if crate::fsx::path_under(&selected.root, &live) {
                        return Err(HomeError::DevelopmentNeedsIsolation);
                    }
                    selected.user_home = selected.root.join("user");
                    selected.development = true;
                }
                Ok(selected)
            }
            _ => Err(HomeError::HomeUnset),
        }
    }

    /// The home below an explicit user home directory.
    pub fn at_user_home(user_home: PathBuf) -> Self {
        let root = user_home.join(HOME_DIR_NAME);
        Self {
            machine_user_home: user_home.clone(),
            user_home,
            state_dir: canonical_location(&root.join("state")),
            root,
            development: false,
            opening: Opening::Write,
        }
    }

    /// This home as a command opened with `opening` reaches it.
    pub fn opened(&self, opening: Opening) -> Self {
        let mut home = self.clone();
        home.opening = opening;
        home
    }

    pub fn opening(&self) -> Opening {
        self.opening
    }

    pub fn machine_user_home(&self) -> &Path {
        &self.machine_user_home
    }
    pub fn is_development(&self) -> bool {
        self.development
    }

    pub fn secrets_file(&self) -> PathBuf {
        self.root.join("secrets.env")
    }

    pub fn agents_file(&self) -> PathBuf {
        self.root.join("agents.yaml")
    }

    pub fn agents_deployment_file(&self) -> PathBuf {
        self.state_dir().join("agents-deployment.json")
    }

    /// The user-scope output root: the machine user's home in installed use,
    /// or the private user directory inside the development home.
    pub fn user_home(&self) -> &Path {
        &self.user_home
    }

    /// `~/.instrukt`.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `~/.instrukt/instrukt.yaml` — the global configuration layer.
    pub fn global_config(&self) -> PathBuf {
        self.root.join("instrukt.yaml")
    }

    /// `~/.instrukt/companies/` — one folder per company home on this
    /// computer (`company-homes`).
    pub fn companies_dir(&self) -> PathBuf {
        self.root.join("companies")
    }

    /// `~/.instrukt/companies/<name>/` — one company's home.
    pub fn company_dir(&self, company: &ProjectSlug) -> PathBuf {
        self.companies_dir().join(company.as_str())
    }

    /// The database of the company's knowledge proposals, in the home's local
    /// state folder that its ignore lines keep out of its repository
    /// (`project/instrukt/spec/domain/company`).
    pub fn knowledge_proposals_db_file(&self, company: &ProjectSlug) -> PathBuf {
        self.company_dir(company)
            .join(".instrukt")
            .join("knowledge-proposals.db")
    }

    /// The lock the recordings of the company's proposal store take turns
    /// on, beside its database.
    pub fn knowledge_proposals_lock_file(&self, company: &ProjectSlug) -> PathBuf {
        self.company_dir(company)
            .join(".instrukt")
            .join("knowledge-proposals.lock")
    }

    /// `~/.instrukt/companies/<name>/secrets.env` — the company's own
    /// protected secrets.
    pub fn company_secrets_file(&self, company: &ProjectSlug) -> PathBuf {
        self.company_dir(company).join("secrets.env")
    }

    /// `~/.instrukt/docs/` — the published tree: `general/` and one
    /// directory per published domain, beside `project/<slug>/`.
    pub fn docs_dir(&self) -> PathBuf {
        self.root.join("docs")
    }

    /// `~/.instrukt/docs/<domain>/` — one published position: a domain's,
    /// or `general/`.
    pub fn domain_dir(&self, domain: &DomainName) -> PathBuf {
        self.docs_dir().join(domain.as_str())
    }

    /// The committed project position in the published store.
    pub fn project_docs_dir(&self, project: &ProjectSlug) -> PathBuf {
        self.docs_dir().join("project").join(project.as_str())
    }

    /// `~/.instrukt/state/index.yaml` — the global index.
    /// Publication keeps these paths relative to the original home root so
    /// its confinement check can inspect the original path components.
    pub fn index_file(&self) -> PathBuf {
        self.root.join("state").join("index.yaml")
    }

    /// `~/.instrukt/rendered/` — the uncompressed copies of the global agent
    /// files, which no agent runtime loads.
    pub fn rendered_dir(&self) -> PathBuf {
        self.root.join("rendered")
    }

    /// `~/.instrukt/state/`.
    pub fn state_dir(&self) -> PathBuf {
        self.state_dir.clone()
    }

    /// `~/.instrukt/state/publication/` — per project, the published commit
    /// and checkout path.
    pub fn publication_state_dir(&self) -> PathBuf {
        self.root.join("state").join("publication")
    }

    /// `~/.instrukt/state/publication/claims/` — the ownership record: per
    /// published position, the project that owns it on this computer.
    pub fn claims_dir(&self) -> PathBuf {
        self.publication_state_dir().join("claims")
    }

    /// `~/.instrukt/state/hook-runs/<key>/` — each hook section's last run
    /// in one repository, keyed by its git common directory.
    pub fn hook_runs_dir(&self, key: &str) -> PathBuf {
        self.state_dir().join("hook-runs").join(key)
    }

    /// `~/.instrukt/state/hooks/` — where an earlier release kept hook runs
    /// per project; the first hook run that finds it removes it.
    pub fn retired_hook_records_dir(&self) -> PathBuf {
        self.state_dir().join("hooks")
    }

    /// `~/.instrukt/state/instrukt.db` — the state database: the local
    /// work record and the runner's state (`state-database`).
    pub fn state_db_file(&self) -> PathBuf {
        self.state_dir().join("instrukt.db")
    }

    /// `~/.instrukt/state/writer.lock` — the per-computer writer lock every
    /// state-database write runs under.
    pub fn writer_lock_file(&self) -> PathBuf {
        self.state_dir().join("writer.lock")
    }

    /// `~/.instrukt/state/reflection.lock` — the per-computer reflection
    /// lock: GitHub reflection holds it across its requests and takes the
    /// writer lock only for each local transaction recording what it learned
    /// (lock order reflection → writer).
    pub fn reflection_lock_file(&self) -> PathBuf {
        self.state_dir().join("reflection.lock")
    }

    /// `~/.instrukt/state/withdrawal.lock` — held by a withdrawal while its
    /// recorded intent is open, so a withdrawal in progress is told apart
    /// from an interrupted one; taken before the writer lock and never while
    /// it is held.
    pub fn withdrawal_lock_file(&self) -> PathBuf {
        self.state_dir().join("withdrawal.lock")
    }

    /// `~/.instrukt/state/delivered-release.lock` — held by work for the
    /// length of one release of a delivered todo's worktree and work branch,
    /// across its git and network steps, outside the writer lock; taken
    /// without waiting, so one such release runs at a time.
    pub fn delivered_release_lock_file(&self) -> PathBuf {
        self.state_dir().join("delivered-release.lock")
    }

    /// `~/.instrukt/state/ad-hoc-release.lock` — held by runner deferred
    /// reclamation across ad-hoc waiting and post-merge git, runtime,
    /// filesystem, and remote steps, outside the runner and writer locks;
    /// taken without waiting and ordered strictly before `writer.lock`.
    pub fn ad_hoc_release_lock_file(&self) -> PathBuf {
        self.state_dir().join("ad-hoc-release.lock")
    }

    /// `~/.instrukt/state/runner.lock` — serializes runner invocations; it
    /// guards no data.
    pub fn runner_lock_file(&self) -> PathBuf {
        self.state_dir().join("runner.lock")
    }

    /// `~/.instrukt/state/runner-hosts.json` — the connectors the running
    /// `instrukt run` hosts, published by that run.
    pub fn runner_hosts_file(&self) -> PathBuf {
        self.state_dir().join("runner-hosts.json")
    }

    /// `~/.instrukt/state/runner-service.json` — an earlier release's record
    /// of what the runner service executed; the service deletes it when it
    /// starts, and nothing reads it.
    pub fn runner_service_file(&self) -> PathBuf {
        self.state_dir().join("runner-service.json")
    }

    /// Directory holding per-worker atomic failure state files for failing
    /// runner workers, keyed-start findings, and deferred consumer source
    /// transitions, isolated from the state database's writer lock
    /// (`project/instrukt/spec/domain/runner`, Runner background state).
    pub fn runner_workers_dir(&self) -> PathBuf {
        self.state_dir().join("runner-workers")
    }

    /// Atomic failure state file for the computer fleet evaluation responder
    /// and tick fleet step, isolated from the state database's writer lock
    /// (`project/instrukt/spec/domain/runner`, Fleet query and membership).
    pub fn computer_fleet_file(&self) -> PathBuf {
        self.state_dir().join("computer-fleet.json")
    }

    /// Atomic state file holding the run loop's last skipped wake until the
    /// next unblocked wake removes it, isolated from the state database's
    /// writer lock (`project/instrukt/spec/domain/runner`, Runner background
    /// state).
    pub fn runner_skipped_wake_file(&self) -> PathBuf {
        self.state_dir().join("runner-skipped-wake.json")
    }

    /// Atomic state file holding what the running runner last did with the
    /// configuration it admitted (`replaced` or `kept`), isolated from the
    /// state database's writer lock (`project/instrukt/spec/domain/runner`,
    /// Runner background state).
    pub fn runner_admission_file(&self) -> PathBuf {
        self.state_dir().join("runner-admission.json")
    }

    /// `~/.instrukt/state/history.lock` — the history store's
    /// write-isolation unit: every history write runs under it, and once the
    /// one-time move of earlier history out of the state database is
    /// complete, none takes the state database's writer lock.
    pub fn history_lock_file(&self) -> PathBuf {
        self.state_dir().join("history.lock")
    }

    /// `~/.instrukt/state/history.db` — the history store: retained
    /// conversations, their index and extraction positions, kept apart from
    /// the state database (`project/instrukt/spec/feature/runner/history`).
    pub fn history_db_file(&self) -> PathBuf {
        self.state_dir().join("history.db")
    }

    /// Foreground extraction requests, isolated from history maintenance writes.
    pub fn history_requests_db_file(&self) -> PathBuf {
        self.state_dir().join("history-requests.db")
    }

    pub fn history_requests_lock_file(&self) -> PathBuf {
        self.state_dir().join("history-requests.lock")
    }

    /// Fixed-command retention intents and their independent writer lock.
    pub fn thread_retention_db_file(&self) -> PathBuf {
        self.state_dir().join("thread-retention.db")
    }
    pub fn thread_retention_lock_file(&self) -> PathBuf {
        self.state_dir().join("thread-retention.lock")
    }

    /// `~/.instrukt/state/review.lock` — the write-isolation unit of the
    /// review evidence store, taken only by the commands that write it
    /// (`project/instrukt/spec/feature/work/github-apps`, Review evidence
    /// storage).
    pub fn review_lock_file(&self) -> PathBuf {
        self.state_dir().join("review.lock")
    }

    /// `~/.instrukt/state/review.db` — the review evidence store: head
    /// verdicts with their versions, exemptions and imported derived
    /// approvals.
    pub fn review_db_file(&self) -> PathBuf {
        self.state_dir().join("review.db")
    }

    /// `~/.instrukt/state/review-publication.lock` — the write-isolation unit
    /// of the review publication store, taken by the tick alone
    /// (`project/instrukt/spec/feature/work/github-apps`, Review evidence
    /// storage).
    pub fn review_publication_lock_file(&self) -> PathBuf {
        self.state_dir().join("review-publication.lock")
    }

    /// `~/.instrukt/state/review-publication.db` — what GitHub shows of each
    /// verdict, recognised verdicts and derived approvals.
    pub fn review_publication_db_file(&self) -> PathBuf {
        self.state_dir().join("review-publication.db")
    }

    /// `~/.instrukt/state/review-observation.lock` — the write-isolation unit
    /// of the pull-request observation store, taken by the tick alone
    /// (`project/instrukt/spec/feature/runner/pull-request-review`,
    /// Observation store).
    pub fn review_observation_lock_file(&self) -> PathBuf {
        self.state_dir().join("review-observation.lock")
    }

    /// `~/.instrukt/state/review-observation.db` — the pages of each opted-in
    /// project's pull-request listing with their conditional validators.
    pub fn review_observation_db_file(&self) -> PathBuf {
        self.state_dir().join("review-observation.db")
    }

    /// `~/.instrukt/state/requested-review.lock` — the write-isolation unit
    /// of the requested-review store, taken by `instrukt review start` alone
    /// (`project/instrukt/spec/feature/runner/requested-review`, Requested
    /// review records).
    pub fn requested_review_lock_file(&self) -> PathBuf {
        self.state_dir().join("requested-review.lock")
    }

    /// `~/.instrukt/state/requested-review.db` — every admitted requested
    /// review: the requested reviewer's assignment and the record a dispute
    /// of its head is routed by.
    pub fn requested_review_db_file(&self) -> PathBuf {
        self.state_dir().join("requested-review.db")
    }

    /// `~/.instrukt/state/effect-intents.db` — durable pre-effect intent and
    /// settlement receipts for bounded external effects other than starting a
    /// session (`project/instrukt/spec/feature/runner/external-effect-intent`).
    pub fn effect_intents_db_file(&self) -> PathBuf {
        self.state_dir().join("effect-intents.db")
    }

    /// `~/.instrukt/state/effect-intents.lock` — write-isolation lock for
    /// [`Home::effect_intents_db_file`], never shared with `writer.lock` or
    /// `runner.lock`.
    pub fn effect_intents_lock_file(&self) -> PathBuf {
        self.state_dir().join("effect-intents.lock")
    }

    /// `~/.instrukt/state/github-mentions.db` — write-isolated GitHub mention
    /// observation validators, seen receipts, and per-thread context cursors
    /// owned by `work` (`project/instrukt/spec/feature/work/state-database`).
    pub fn github_mentions_db_file(&self) -> PathBuf {
        self.state_dir().join("github-mentions.db")
    }

    /// `~/.instrukt/state/github-mentions.lock` — write-isolation lock for
    /// [`Home::github_mentions_db_file`], never shared with `writer.lock`.
    pub fn github_mentions_lock_file(&self) -> PathBuf {
        self.state_dir().join("github-mentions.lock")
    }

    /// `~/.instrukt/state/company-replies.db` — write-isolated explicit reply
    /// outbox written by `instrukt company reply` and ingested by the runner.
    pub fn company_replies_db_file(&self) -> PathBuf {
        self.state_dir().join("company-replies.db")
    }

    /// `~/.instrukt/state/company-replies.lock` — write-isolation lock for
    /// [`Home::company_replies_db_file`].
    pub fn company_replies_lock_file(&self) -> PathBuf {
        self.state_dir().join("company-replies.lock")
    }

    /// `~/.instrukt/state/company-turn-status/` — single-writer active-turn
    /// status files written atomically by `instrukt company status`.
    pub fn company_turn_status_dir(&self) -> PathBuf {
        self.state_dir().join("company-turn-status")
    }

    /// `~/.instrukt/state/eval-fingerprint/` — per published commit.
    pub fn eval_fingerprint_dir(&self) -> PathBuf {
        self.root.join("state").join("eval-fingerprint")
    }

    /// `~/.instrukt/state/blueprint/<project>/` — graphs per SHA.
    pub fn blueprint_dir(&self, project: &ProjectSlug) -> PathBuf {
        self.state_dir().join("blueprint").join(project.as_str())
    }

    /// `~/.instrukt/state/machine-id` — this computer's id, created once;
    /// the holder of its execution claims.
    pub fn machine_id_file(&self) -> PathBuf {
        self.state_dir().join("machine-id")
    }

    /// `~/.instrukt/state/backup-state.json` — local bookkeeping for the most
    /// recent home backup attempt and last validated generation.
    pub fn backup_state_file(&self) -> PathBuf {
        self.state_dir().join("backup-state.json")
    }

    /// `~/.instrukt/state/backup.lock` — serializes home backup runs on this
    /// computer and guards `state/backup-state.json`.
    pub fn backup_lock_file(&self) -> PathBuf {
        self.state_dir().join("backup.lock")
    }

    /// `~/.instrukt/state/backup-staleness-notified.json` — deduplication mark
    /// for wake-time backup staleness notifications, guarded by `runner.lock`.
    pub fn backup_staleness_notified_file(&self) -> PathBuf {
        self.state_dir().join("backup-staleness-notified.json")
    }

    /// `~/.instrukt/state/self-update.json` — local bookkeeping and standing
    /// for the computer's channel-gated self-update loop.
    pub fn self_update_state_file(&self) -> PathBuf {
        self.state_dir().join("self-update.json")
    }

    /// `~/.instrukt/state/self-update.lock` — serializes self-update runs on
    /// this computer and guards `state/self-update.json`.
    pub fn self_update_lock_file(&self) -> PathBuf {
        self.state_dir().join("self-update.lock")
    }

    /// `~/.instrukt/platform/` — machine-local execution root for platform-home
    /// standing procedures (`SubscriptionHome::Platform`).
    pub fn platform_dir(&self) -> PathBuf {
        self.root.join("platform")
    }

    /// Durable living work, including its retained removals.
    pub fn workspaces_dir(&self) -> PathBuf {
        self.root.join(WORKSPACES_DIR_NAME)
    }

    /// Serializes workspace mutations and excludes live-home restore.
    pub fn workspace_lock_file(&self) -> PathBuf {
        self.state_dir().join(WORKSPACE_LOCK_FILE_NAME)
    }

    /// `~/.instrukt/locks/` — home-wide lock files (the docs lock, the
    /// runner lock is kept in the runner's state directory).
    pub fn locks_dir(&self) -> PathBuf {
        self.root.join("locks")
    }

    /// `~/.instrukt/state/publication/outputs/` — where an earlier release
    /// kept a record per project; the first sync that publishes a project
    /// deletes its record there unparsed.
    pub fn publication_outputs_dir(&self) -> PathBuf {
        self.publication_state_dir().join("outputs")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_lies_inside_the_home() {
        let home = Home::at_user_home(PathBuf::from("/u"));
        let project = ProjectSlug::parse("demo").unwrap();
        let domain = DomainName::parse("sdlc").unwrap();
        for path in [
            home.global_config(),
            home.company_dir(&project),
            home.company_secrets_file(&project),
            home.domain_dir(&domain),
            home.index_file(),
            home.publication_state_dir(),
            home.publication_outputs_dir(),
            home.claims_dir(),
            home.hook_runs_dir("0123456789abcdef"),
            home.retired_hook_records_dir(),
            home.state_db_file(),
            home.writer_lock_file(),
            home.reflection_lock_file(),
            home.withdrawal_lock_file(),
            home.delivered_release_lock_file(),
            home.ad_hoc_release_lock_file(),
            home.runner_lock_file(),
            home.runner_workers_dir(),
            home.computer_fleet_file(),
            home.runner_skipped_wake_file(),
            home.runner_admission_file(),
            home.requested_review_db_file(),
            home.requested_review_lock_file(),
            home.effect_intents_db_file(),
            home.effect_intents_lock_file(),
            home.company_replies_db_file(),
            home.company_replies_lock_file(),
            home.company_turn_status_dir(),
            home.eval_fingerprint_dir(),
            home.blueprint_dir(&project),
            home.machine_id_file(),
            home.backup_state_file(),
            home.backup_lock_file(),
            home.backup_staleness_notified_file(),
            home.self_update_state_file(),
            home.self_update_lock_file(),
            home.platform_dir(),
            home.locks_dir(),
        ] {
            assert!(path.starts_with("/u/.instrukt"), "{}", path.display());
        }
    }

    #[test]
    fn development_builds_refuse_live_home_and_symlinks_into_it() {
        use crate::BuildIdentity::{Development, Release};
        let scratch = tempfile::tempdir().unwrap();
        let user_home = scratch.path().canonicalize().unwrap().join("user");
        let live = user_home.join(".instrukt");
        std::fs::create_dir_all(&live).unwrap();

        // Unset INSTRUKT_HOME targets $HOME/.instrukt -> refused in dev build.
        let err =
            Home::from_env_with(Development, Some(user_home.clone()), None, false).unwrap_err();
        assert!(
            matches!(err, HomeError::DevelopmentLiveHome { .. }),
            "{err}"
        );

        // Explicit $HOME/.instrukt and child path inside it -> refused in dev build.
        assert!(matches!(
            Home::from_env_with(
                Development,
                Some(user_home.clone()),
                Some(live.clone()),
                false
            ),
            Err(HomeError::DevelopmentLiveHome { .. })
        ));
        assert!(matches!(
            Home::from_env_with(
                Development,
                Some(user_home.clone()),
                Some(live.join("nested")),
                false
            ),
            Err(HomeError::DevelopmentLiveHome { .. })
        ));

        // Symlink pointing to $HOME/.instrukt -> refused in dev build.
        let alias = scratch.path().join("alias-to-live");
        std::os::unix::fs::symlink(&live, &alias).unwrap();
        assert!(matches!(
            Home::from_env_with(Development, Some(user_home.clone()), Some(alias), false),
            Err(HomeError::DevelopmentLiveHome { .. })
        ));

        // Isolated INSTRUKT_HOME (including sibling `.instrukt-dev`) -> allowed.
        let isolated = user_home.join(".instrukt-dev");
        let ok = Home::from_env_with(
            Development,
            Some(user_home.clone()),
            Some(isolated.clone()),
            false,
        )
        .unwrap();
        assert_eq!(ok.root(), isolated.as_path());
        assert!(!ok.is_development());

        // INSTRUKT_DEVELOPMENT=1 with isolated INSTRUKT_HOME keeps dev user_home semantics.
        let dev = Home::from_env_with(
            Development,
            Some(user_home.clone()),
            Some(isolated.clone()),
            true,
        )
        .unwrap();
        assert!(dev.is_development());
        assert_eq!(dev.user_home(), isolated.join("user").as_path());

        // Release builds allow live home when INSTRUKT_DEVELOPMENT is unset,
        // and refuse it when INSTRUKT_DEVELOPMENT=1.
        let release = Home::from_env_with(Release, Some(user_home.clone()), None, false).unwrap();
        assert_eq!(release.root(), live.as_path());
        assert!(matches!(
            Home::from_env_with(Release, Some(user_home), None, true),
            Err(HomeError::DevelopmentNeedsIsolation)
        ));
    }
}
