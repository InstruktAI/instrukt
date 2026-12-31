//! A computer whose project reflects its work record to a fake GitHub.

use instrukt_core::{
    config::{
        GLOBAL_SCHEMA_VERSION, NativeCapabilities, PROJECT_SCHEMA_VERSION, RuntimeDeclaration,
        install_runtime_declarations,
    },
    fsx,
    home::Home,
    ids::ProjectSlug,
};
use instrukt_runner::interfaces::ProjectRef;
use instrukt_test_support::{github, repo};

/// The project `fixture` with its board, on a home of its own.
pub struct Fixture {
    pub _dir: tempfile::TempDir,
    pub home: Home,
    pub project: ProjectRef,
    pub github: github::FakeGitHub,
}

impl Fixture {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        // Work validates the selected runtime declaration but this fixture
        // never dispatches a session.
        static RUNTIME: RuntimeDeclaration = RuntimeDeclaration {
            name: "t3",
            purges_threads: false,
            worktree_create: true,
            worktree_attach: true,
            cold_text_source: true,
            link: false,
            notify: false,
            unattended_agent_selection: false,
            native_capabilities: NativeCapabilities {
                shared_delegation: true,
                worktree_attach: true,
                agent_selection: true,
            },
            turn_files: None,
            shipped_yaml: "",
            legacy_history_normalizer: None,
        };
        static DECLARATIONS: [&RuntimeDeclaration; 1] = [&RUNTIME];
        install_runtime_declarations(&DECLARATIONS);
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().join("home"));
        fsx::create_dir_all(home.root())?;
        fsx::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nrunner: {{runtime: t3}}\nllm:\n  screening:\n    - url: http://127.0.0.1:1/v1\n      model: test-screener\n"
            ),
        )?;
        let github = github::FakeGitHub::start(|error| {
            assert!(std::thread::panicking(), "{error}");
            eprintln!("{error}");
        })?;
        github.configure_at(home.user_home(), home.root())?;
        github
            .add_repo("fixture/project")?
            .add_project("fixture", 1)?;
        let root = dir.path().join("project");
        fsx::create_dir_all(&root)?;
        repo::git(&root, ["init", "-q", "-b", "main"])?;
        // Production `Work` resolves the human actor from the repo's local Git identity when no agent session is active.
        repo::git(&root, ["config", "user.name", "Developer"])?;
        repo::git(&root, ["config", "user.email", "dev@example.test"])?;
        fsx::write(
            root.join("instrukt.yaml"),
            format!(
                "schema_version: {PROJECT_SCHEMA_VERSION}\nproject: fixture\nboard: fixture/1\nmodules: {{todos: true}}\ngithub: {{repository: fixture/project}}\n"
            ),
        )?;
        repo::git(&root, ["add", "instrukt.yaml"])?;
        repo::git(&root, ["commit", "-qm", "initial project"])?;
        let project = ProjectRef {
            slug: ProjectSlug::parse("fixture")?,
            root,
        };
        Ok(Self {
            _dir: dir,
            home,
            project,
            github,
        })
    }
}
