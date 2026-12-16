//! Runner command admission reads the real checkout and machine configuration.
#[path = "support/runtime_declaration.rs"]
mod runtime_declaration;

use instrukt_core::config::{GLOBAL_SCHEMA_VERSION, install_runtime_declarations};
use instrukt_core::fsx;
use instrukt_core::home::{Home, Opening};
use instrukt_runner::installation::CommandDemand;
use instrukt_runner::runner::RunnerError;

fn machine(settings: &str) -> anyhow::Result<(tempfile::TempDir, Home)> {
    install_runtime_declarations(&runtime_declaration::RUNTIMES);
    let root = fsx::temp_dir(&tempfile::Builder::new())?;
    let home = Home::at_user_home(root.path().to_path_buf()).opened(Opening::Diagnostic);
    fsx::create_dir_all(home.state_dir())?;
    fsx::write(
        home.global_config(),
        format!("schema_version: {GLOBAL_SCHEMA_VERSION}\n{settings}\n"),
    )?;
    Ok((root, home))
}

#[test]
fn history_alone_does_not_admit_sessions() -> anyhow::Result<()> {
    let (_root, home) = machine("modules: {history: true}")?;
    assert!(matches!(
        CommandDemand::Sessions.require(&home, home.root(), |_| false),
        Err(RunnerError::NoDemand(_))
    ));
    Ok(())
}

#[test]
fn receive_only_ingress_alone_does_not_admit_run() -> anyhow::Result<()> {
    let computer = "0123456789abcdef";
    let (_root, home) = machine(&format!(
        "modules: {{history: false}}\ningress: {{computer: '{computer}', reactions: 'fedcba9876543210', port: 8787}}"
    ))?;
    fsx::write(home.machine_id_file(), format!("{computer}\n"))?;
    assert!(matches!(
        CommandDemand::Run.require(&home, home.root(), |_| false),
        Err(RunnerError::NoDemand(_))
    ));
    Ok(())
}
