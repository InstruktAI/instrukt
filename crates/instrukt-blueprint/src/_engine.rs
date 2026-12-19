//! The engine adapter (`docs/project/spec/feature/blueprint/graph-engine.md`):
//! runs the selected engine against a checkout of one revision and
//! translates its output into the graph contract, and forwards the
//! questions only an engine can answer.
//!
//! Two engines exist:
//!
//! - **The shipped adapter** (`blueprint.engine` unset or `graphify`):
//!   Graphify's code-only `graphify update <checkout> --force`, whose
//!   `graphify-out/graph.json` is node-link JSON in the contract's shape.
//!   It offers `query` and `explain`, forwarded as
//!   `graphify query|explain <args…> --graph <graph>`.
//! - **A configured command**: run through `sh -c` with the checkout's path
//!   as its one argument; it writes contract JSON to stdout. It offers no
//!   question beyond the contract.
//!
//! An engine that cannot be found is reported with what to install;
//! `instrukt install` converges the release pin.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use instrukt_core::config::SHIPPED_BLUEPRINT_ENGINES;
use instrukt_core::home::Home;
use instrukt_core::process::{Limit, Look};

use crate::{Graphify, GraphifyError};

use crate::_contract::{ContractError, Graph};

/// The `blueprint.engine` value naming the shipped adapter; configuration
/// owns the list of shipped adapter names a project layer may give.
pub const SHIPPED_ENGINE: &str = SHIPPED_BLUEPRINT_ENGINES[0];

/// The shipped adapter's program.
const GRAPHIFY: &str = "graphify";
/// What to install when the shipped adapter's program is missing.
const GRAPHIFY_INSTALL: &str =
    "run `instrukt install` to install the release-pinned Graphify into the instrukt home";
/// Where Graphify writes its graph, relative to the mapped tree.
const GRAPHIFY_OUT: &str = "graphify-out";
const GRAPHIFY_GRAPH: &str = "graph.json";

/// How often a bounded wait looks whether the engine ended.
const POLL: Duration = Duration::from_millis(50);
/// The longest engine message an error keeps.
const MESSAGE_LIMIT: usize = 2000;

/// A question only an engine can answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    Query,
    Explain,
}

impl Question {
    pub fn name(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Explain => "explain",
        }
    }
}

/// The engine `blueprint.engine` selects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Engine {
    /// The shipped adapter (Graphify).
    Shipped { binary: PathBuf },
    /// A project's own engine: a shell command line.
    Command(String),
}

/// The engine could not produce or answer.
#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Installation(#[from] GraphifyError),
    #[error("the graph engine `{program}` is not installed; {install}")]
    NotInstalled {
        program: &'static str,
        install: &'static str,
    },
    #[error("cannot run the graph engine `{program}`: {source}")]
    Spawn { program: String, source: io::Error },
    #[error("the graph engine {status}{}", message.as_deref().map(|m| format!(": {m}")).unwrap_or_default())]
    Failed {
        status: String,
        message: Option<String>,
    },
    #[error("the graph engine did not finish within {}s and was ended", .0.as_secs())]
    TimedOut(Duration),
    #[error("the graph engine produced no graph at {0}")]
    NoOutput(PathBuf),
    #[error("the graph engine's output at {0} is a symbolic link; it is not read")]
    LinkedOutput(PathBuf),
    #[error("the graph engine's output was refused: {0}")]
    Refused(#[from] ContractError),
    #[error("{what} {path}: {source}")]
    Io {
        what: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl Engine {
    /// The engine an effective `blueprint.engine` value selects; unset is
    /// the shipped adapter. A command reaches here only from the global
    /// layer: configuration drops a project layer's command.
    pub fn from_setting(home: &Home, setting: Option<&str>) -> Result<Self, EngineError> {
        Ok(match setting.map(str::trim) {
            None | Some("") | Some(SHIPPED_ENGINE) => Self::Shipped {
                binary: Graphify::new(home)?.binary(),
            },
            Some(command) => Self::Command(command.to_owned()),
        })
    }

    /// Whether the engine offers `question`.
    pub fn offers(&self, question: Question) -> bool {
        match (self, question) {
            (Self::Shipped { .. }, Question::Query | Question::Explain) => true,
            (Self::Command(_), _) => false,
        }
    }

    /// Maps the tree checked out at `tree` and returns its graph, validated
    /// against the contract. `scratch` is a private directory for the
    /// engine's captured output; `timeout` bounds the run, after which the
    /// engine's whole process group is ended.
    ///
    /// The engine runs in a process group of its own, with no input. When its
    /// main process ends, any process left in the group is ended too.
    pub fn generate(
        &self,
        tree: &Path,
        scratch: &Path,
        timeout: Duration,
    ) -> Result<Graph, EngineError> {
        let runner = Runner { scratch, timeout };
        match self {
            Self::Shipped { binary } => {
                // A committed `graphify-out` (or a link of that name) is not
                // the engine's output and must not redirect its writes.
                let out = tree.join(GRAPHIFY_OUT);
                remove_entry(&out)?;
                let mut command = graphify_command(binary)?;
                command
                    .arg("update")
                    .arg(tree)
                    .arg("--force")
                    .current_dir(tree);
                runner.run(GRAPHIFY, command)?;
                let graph = out.join(GRAPHIFY_GRAPH);
                for path in [&out, &graph] {
                    match std::fs::symlink_metadata(path) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            return Err(EngineError::LinkedOutput(path.clone()));
                        }
                        Ok(_) => {}
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {
                            return Err(EngineError::NoOutput(path.clone()));
                        }
                        Err(source) => {
                            return Err(EngineError::Io {
                                what: "cannot inspect",
                                path: path.clone(),
                                source,
                            });
                        }
                    }
                }
                let bytes = std::fs::read(&graph).map_err(|source| EngineError::Io {
                    what: "cannot read",
                    path: graph.clone(),
                    source,
                })?;
                Ok(Graph::from_json(&bytes)?)
            }
            Self::Command(line) => {
                let stdout = runner.run(line, shell(line, tree))?;
                let bytes = std::fs::read(&stdout).map_err(|source| EngineError::Io {
                    what: "cannot read",
                    path: stdout.clone(),
                    source,
                })?;
                Ok(Graph::from_json(&bytes)?)
            }
        }
    }

    /// Forwards `question` with `args` unchanged to the engine, over the
    /// graph stored at `graph`; returns what the engine printed. `None`
    /// when the engine does not offer the question.
    pub fn ask(
        &self,
        question: Question,
        args: &[String],
        graph: &Path,
        scratch: &Path,
        timeout: Duration,
    ) -> Result<Option<String>, EngineError> {
        let Self::Shipped { binary } = self else {
            return Ok(None);
        };
        let mut command = graphify_command(binary)?;
        command
            .arg(question.name())
            .args(args)
            .arg("--graph")
            .arg(graph)
            .current_dir(scratch);
        let stdout = Runner { scratch, timeout }.run(GRAPHIFY, command)?;
        let bytes = std::fs::read(&stdout).map_err(|source| EngineError::Io {
            what: "cannot read",
            path: stdout.clone(),
            source,
        })?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }
}

/// Check the owned executable directly: shells differ in whether an absent
/// absolute program exits 126 or 127, and neither is an installation inventory.
fn graphify_command(binary: &Path) -> Result<Command, EngineError> {
    match std::fs::metadata(binary) {
        Ok(metadata) if metadata.is_file() => Ok(Command::new(binary)),
        Ok(_) => Err(EngineError::NotInstalled {
            program: GRAPHIFY,
            install: GRAPHIFY_INSTALL,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Err(EngineError::NotInstalled {
            program: GRAPHIFY,
            install: GRAPHIFY_INSTALL,
        }),
        Err(source) => Err(EngineError::Io {
            what: "cannot inspect",
            path: binary.to_path_buf(),
            source,
        }),
    }
}

/// `sh -c '<line> "$1"' instrukt-engine <tree>`, in the tree.
fn shell(line: &str, tree: &Path) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(format!("{line} \"$1\""))
        .arg("instrukt-engine")
        .arg(tree)
        .current_dir(tree);
    command
}

/// How one engine process runs: output captured in `scratch`, bounded by
/// `timeout`, with no input, in a process group of its own.
struct Runner<'a> {
    scratch: &'a Path,
    timeout: Duration,
}

impl Runner<'_> {
    /// Runs `command` and waits for it within the bound; returns the
    /// captured stdout's path.
    fn run(&self, program: &str, mut command: Command) -> Result<PathBuf, EngineError> {
        let stdout_path = self.scratch.join("engine.stdout");
        let stderr_path = self.scratch.join("engine.stderr");
        let create = |path: &Path| {
            instrukt_core::fsx::create(path).map_err(|source| EngineError::Io {
                what: "cannot create",
                path: path.to_path_buf(),
                source,
            })
        };
        command
            .stdin(Stdio::null())
            .stdout(create(&stdout_path)?)
            .stderr(create(&stderr_path)?)
            .process_group(0);
        let (mut child, owned_group) =
            instrukt_core::process::spawn(&mut command).map_err(|source| EngineError::Spawn {
                program: program.to_owned(),
                source,
            })?;
        let status = wait(&owned_group, &mut child, self.timeout);
        if let Err(err) = owned_group.try_wait(&mut child) {
            tracing::warn!(event = "blueprint_engine_reap_failed", error = %err);
        }
        owned_group.stop().map_err(|source| EngineError::Io {
            what: "cannot stop engine group in",
            path: self.scratch.into(),
            source,
        })?;
        let status = status?;
        if !status.success() {
            let stderr = std::fs::read(&stderr_path)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            return Err(EngineError::Failed {
                status: describe(status),
                message: last_line(&stderr),
            });
        }
        Ok(stdout_path)
    }
}

/// Waits for the engine within `timeout`, measured as every limit on a
/// started program is ([`Limit`]); past it the engine's group is ended.
fn wait(
    group: &instrukt_core::process::OwnedProcessGroup,
    child: &mut Child,
    timeout: Duration,
) -> Result<ExitStatus, EngineError> {
    let limit = Limit::start(timeout);
    loop {
        let ended = group.try_wait(child).map_err(|source| EngineError::Io {
            what: "cannot wait for the engine started in",
            path: PathBuf::new(),
            source,
        })?;
        let stopped = match limit.judge(ended) {
            Look::Ended(status) => return Ok(status),
            Look::Running => {
                std::thread::sleep(POLL);
                continue;
            }
            Look::Passed => EngineError::TimedOut(timeout),
        };
        if let Err(err) = group.stop() {
            tracing::warn!(event = "blueprint_engine_stop_failed", error = %err);
        }
        if let Err(err) = group.wait(child) {
            tracing::warn!(event = "blueprint_engine_reap_failed", error = %err);
        }
        return Err(stopped);
    }
}

fn describe(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exited with status {code}"),
        None => "was ended by a signal".to_owned(),
    }
}

/// The last non-empty line of `text`, within [`MESSAGE_LIMIT`].
fn last_line(text: &str) -> Option<String> {
    let line = text
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())?
        .trim();
    Some(line.chars().take(MESSAGE_LIMIT).collect())
}

/// Removes whatever is at `path` — a link itself, never what it points to.
fn remove_entry(path: &Path) -> Result<(), EngineError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(source) => {
            return Err(EngineError::Io {
                what: "cannot inspect",
                path: path.to_path_buf(),
                source,
            });
        }
    };
    let removed = if meta.is_dir() {
        instrukt_core::fsx::remove_dir_all(path)
    } else {
        instrukt_core::fsx::remove_file(path)
    };
    removed.map_err(|source| EngineError::Io {
        what: "cannot remove",
        path: path.to_path_buf(),
        source,
    })
}
