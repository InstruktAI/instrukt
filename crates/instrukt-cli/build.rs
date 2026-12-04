//! Compile the version `instrukt --version` reports.
//!
//! A stable build reports the workspace version. An edge build, given the
//! 40-character commit it is built from in `INSTRUKT_EDGE_SHA`, reports
//! `<version>+edge.<first 12 characters>`: the edge build identity
//! (`project/instrukt/spec/domain/distribution`). A malformed value fails the
//! build rather than producing an edge binary that reports a plain version.

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

const EDGE_SHA: &str = "INSTRUKT_EDGE_SHA";

fn main() -> ExitCode {
    let version = env!("CARGO_PKG_VERSION");
    let reported = match env::var_os(EDGE_SHA) {
        None => version.to_owned(),
        Some(value) if value.is_empty() => version.to_owned(),
        Some(value) => match value.to_str().filter(|sha| is_commit_sha(sha)) {
            Some(sha) => format!("{version}+edge.{}", &sha[..12]),
            None => {
                eprintln!(
                    "{EDGE_SHA} must be empty or exactly 40 lowercase hexadecimal characters"
                );
                return ExitCode::FAILURE;
            }
        },
    };
    match emit(&reported) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cannot write the build-script instructions: {error}");
            ExitCode::FAILURE
        }
    }
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn emit(reported: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "cargo::rerun-if-env-changed={EDGE_SHA}")?;
    writeln!(out, "cargo::rustc-env=INSTRUKT_CLI_VERSION={reported}")
}
