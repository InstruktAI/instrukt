use std::io::{self, Write as _};
use std::process::ExitCode;

fn main() -> ExitCode {
    match directives() {
        Ok(code) => code,
        // A directive cargo never received would build without the identity
        // it was asked for; the build fails instead.
        Err(error) => {
            eprintln!("error: cannot write cargo build directives: {error}");
            ExitCode::FAILURE
        }
    }
}

fn directives() -> io::Result<ExitCode> {
    let mut out = io::stdout().lock();
    writeln!(out, "cargo::rustc-check-cfg=cfg(instrukt_release_build)")?;
    writeln!(out, "cargo::rerun-if-env-changed=INSTRUKT_RELEASE_BUILD")?;

    if std::env::var_os("INSTRUKT_RELEASE_BUILD").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let profile = std::env::var("PROFILE").unwrap_or_default();
        if profile != "release" {
            eprintln!(
                "error: INSTRUKT_RELEASE_BUILD=1 requires the release profile (got PROFILE={profile:?})"
            );
            return Ok(ExitCode::FAILURE);
        }
        writeln!(out, "cargo::rustc-cfg=instrukt_release_build")?;
    }
    Ok(ExitCode::SUCCESS)
}
