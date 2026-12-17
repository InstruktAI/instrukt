//! Shared synthetic workspace, canonical-Git redirect fixture, real host-tool
//! PATH provisioning, and adopted checkout setup for self-update local checkout
//! acceptance and integration checks (`UC-SU5` through `UC-SU7`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result};
use instrukt_core::config::PROJECT_SCHEMA_VERSION;
use instrukt_runner::self_update::RELEASE_REPOSITORY;

use crate::common::{self, TestEnv};

/// Pinned `nats-server` version declared by `installation/_package.rs`.
pub const NATS_PIN: &str = "2.15.3";

/// Canonical HTTPS remote URL that runner self-update fetches from.
pub const CANONICAL_REMOTE_URL: &str = "https://github.com/InstruktAI/instrukt.git";

/// Synthetic canonical remote repository + adopted local checkout fixture.
pub struct CheckoutFixture {
    pub bare_remote: PathBuf,
    pub author_work: PathBuf,
    pub adopted_checkout: PathBuf,
    pub git_log: PathBuf,
}

impl CheckoutFixture {
    /// Sets up:
    /// 1. A bare synthetic remote repository with an initial locked,
    ///    dependency-free `instrukt` Rust package commit on `main`.
    /// 2. A fixture `git` wrapper on private `PATH` that rewrites ONLY the
    ///    exact canonical HTTPS URL (`https://github.com/InstruktAI/instrukt.git`)
    ///    to the bare remote and refuses any other outbound remote URL.
    /// 3. Real host toolchain executables (`cargo`, `rustc`, `rustdoc`, linker
    ///    `cc`) resolved outside the developer checkout, plus a fixture
    ///    `nats-server` at the pinned version.
    /// 4. An adopted local checkout cloned from the bare remote and registered
    ///    through `instrukt init`.
    pub fn setup(env: &mut TestEnv, adopt: bool) -> Result<Self> {
        let fixture_bin = env.path("fixture-bin");
        std::fs::create_dir_all(&fixture_bin)?;
        let bare_remote = env.path("canonical-remote.git");
        let author_work = env.path("remote-author");
        let adopted_checkout = env.path("adopted-checkout");
        let git_log = env.path("git-remote.log");

        // Create bare canonical remote.
        let real_git = common::tool_executable("git");
        run_git(
            &real_git,
            &env.path(""),
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                bare_remote.to_str().context("bare path utf-8")?,
            ],
        )?;

        // Author working clone used by the test to push canonical `main` commits.
        run_git(
            &real_git,
            &env.path(""),
            &[
                "clone",
                "--quiet",
                bare_remote.to_str().context("bare path utf-8")?,
                author_work.to_str().context("author path utf-8")?,
            ],
        )?;
        configure_git_identity(&real_git, &author_work)?;

        // Install real Rust toolchain executables resolved outside the developer tree.
        provision_host_tools(&fixture_bin)?;

        // Install fixture `git` wrapper redirecting only the exact canonical URL.
        install_git_wrapper(
            &fixture_bin,
            &real_git,
            bare_remote.to_str().context("bare path utf-8")?,
            &git_log,
            None,
        )?;

        // Prepend `fixture-bin` ahead of `TestEnv`'s default PATH.
        let current_path = env
            .injected("PATH")
            .context("TestEnv PATH missing")?
            .to_owned();
        env.set_env("PATH", &format!("{}:{current_path}", fixture_bin.display()));

        let fixture = Self {
            bare_remote,
            author_work,
            adopted_checkout,
            git_log,
        };

        // Seed commit A (baseline canonical main commit).
        fixture.commit_package("0.1.0", "canonical", None, "seed canonical baseline")?;

        if adopt {
            fixture.adopt_checkout(env)?;
        }
        Ok(fixture)
    }

    /// Commits a locked, dependency-free synthetic `instrukt` workspace onto
    /// `main` and pushes it to the bare canonical remote, returning the 40-hex
    /// commit SHA.
    pub fn commit_package(
        &self,
        version: &str,
        marker: &str,
        barrier_paths: Option<(&Path, &Path)>,
        message: &str,
    ) -> Result<String> {
        let root = &self.author_work;
        std::fs::create_dir_all(root.join("src"))?;
        std::fs::create_dir_all(root.join("scripts"))?;

        std::fs::write(
            root.join("Cargo.toml"),
            format!(
                "[package]\n\
                 name = \"instrukt\"\n\
                 version = \"{version}\"\n\
                 edition = \"2024\"\n\
                 \n\
                 [[bin]]\n\
                 name = \"instrukt\"\n\
                 path = \"src/main.rs\"\n"
            ),
        )?;
        std::fs::write(
            root.join("Cargo.lock"),
            format!(
                "# This file is automatically @generated by Cargo.\n\
                 # It is not intended for manual editing.\n\
                 version = 4\n\
                 \n\
                 [[package]]\n\
                 name = \"instrukt\"\n\
                 version = \"{version}\"\n"
            ),
        )?;
        std::fs::write(
            root.join("instrukt.yaml"),
            [
                format!("schema_version: {PROJECT_SCHEMA_VERSION}"),
                "project: instrukt".to_owned(),
                "modules:".to_owned(),
                "  todos: false".to_owned(),
                "github:".to_owned(),
                format!("  repository: {RELEASE_REPOSITORY}"),
                String::new(),
            ]
            .join("\n"),
        )?;
        std::fs::write(root.join("marker.txt"), format!("{marker}\n"))?;
        std::fs::write(
            root.join("build.rs"),
            r#"use std::env;
fn main() {
    println!("cargo::rerun-if-env-changed=INSTRUKT_LOCAL_SHA");
    println!("cargo::rerun-if-env-changed=INSTRUKT_RELEASE_BUILD");
    if env::var("INSTRUKT_RELEASE_BUILD").is_ok_and(|v| !v.is_empty()) {
        panic!("isolated destination must never request release authority");
    }
    let version = env!("CARGO_PKG_VERSION");
    let reported = match env::var("INSTRUKT_LOCAL_SHA") {
        Ok(sha) if !sha.is_empty() => format!("{version}+local.{sha}"),
        _ => version.to_owned(),
    };
    println!("cargo::rustc-env=INSTRUKT_BUILD_VERSION={reported}");
}
"#,
        )?;
        std::fs::write(
            root.join("src/main.rs"),
            r#"use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

const BUILD_VERSION: &str = env!("INSTRUKT_BUILD_VERSION");
const MARKER: &str = include_str!("../marker.txt");

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("instrukt {BUILD_VERSION}");
        return ExitCode::SUCCESS;
    }
    if args.first().map(String::as_str) == Some("install") {
        let check = args.iter().any(|a| a == "--check");
        if let Ok(home) = env::var("INSTRUKT_HOME") {
            let state = PathBuf::from(home).join("state");
            let _ = fs::create_dir_all(&state);
            let marker_file = state.join("local-install-calls.log");
            let entry = if check {
                format!("install-check:{BUILD_VERSION}:{}\n", MARKER.trim())
            } else {
                format!("install:{BUILD_VERSION}:{}\n", MARKER.trim())
            };
            let mut existing = fs::read_to_string(&marker_file).unwrap_or_default();
            existing.push_str(&entry);
            let _ = fs::write(&marker_file, existing);
        }
        println!("{{\"resources\":[],\"findings\":[],\"notices\":[]}}");
        return ExitCode::SUCCESS;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::MARKER;

    #[test]
    fn canonical_pinned_source_passes() {
        assert_eq!(MARKER.trim(), "canonical");
    }
}
"#,
        )?;

        let barrier_block = match barrier_paths {
            Some((entered, release)) => [
                format!(
                    "Path({:?}).write_text('entered\\n')",
                    entered.display().to_string()
                ),
                format!(
                    "while not Path({:?}).exists():",
                    release.display().to_string()
                ),
                "    time.sleep(0.05)".to_owned(),
            ]
            .join("\n"),
            None => String::new(),
        };
        let launcher_path = root.join("scripts/with-runtime-homes.py");
        std::fs::write(
            &launcher_path,
            [
                "#!/usr/bin/env python3".to_owned(),
                "import os, subprocess, sys, tempfile, time".to_owned(),
                "from pathlib import Path".to_owned(),
                barrier_block,
                "with tempfile.TemporaryDirectory(prefix='synthetic-check-') as d:".to_owned(),
                "    env = os.environ.copy()".to_owned(),
                "    env['INSTRUKT_HOME'] = str(Path(d) / 'instrukt')".to_owned(),
                "    res = subprocess.run(sys.argv[1:], env=env, check=False)".to_owned(),
                "    raise SystemExit(res.returncode)".to_owned(),
                String::new(),
            ]
            .join("\n"),
        )?;
        std::fs::set_permissions(&launcher_path, std::fs::Permissions::from_mode(0o755))?;

        std::fs::write(root.join("commit-note.txt"), format!("{message}\n"))?;
        let real_git = common::tool_executable("git");
        run_git(&real_git, root, &["add", "-A"])?;
        run_git(&real_git, root, &["commit", "--quiet", "-m", message])?;
        run_git(
            &real_git,
            root,
            &["push", "--quiet", "origin", "HEAD:refs/heads/main"],
        )?;
        let sha = run_git(&real_git, root, &["rev-parse", "HEAD"])?;
        Ok(sha.trim().to_owned())
    }

    /// Clones the bare remote into `adopted_checkout` and adopts it with
    /// `instrukt init`.
    pub fn adopt_checkout(&self, env: &TestEnv) -> Result<()> {
        let real_git = common::tool_executable("git");
        run_git(
            &real_git,
            &env.path(""),
            &[
                "clone",
                "--quiet",
                self.bare_remote.to_str().context("bare path utf-8")?,
                self.adopted_checkout
                    .to_str()
                    .context("adopted checkout path utf-8")?,
            ],
        )?;
        configure_git_identity(&real_git, &self.adopted_checkout)?;
        env.run(&self.adopted_checkout, ["init"]).success();
        env.run(&self.adopted_checkout, ["sync"]).success();
        Ok(())
    }

    /// Reads the logged remote `git` invocations (`<subcommand> <remote>`).
    pub fn remote_git_calls(&self) -> Result<Vec<String>> {
        match std::fs::read_to_string(&self.git_log) {
            Ok(text) => Ok(text.lines().map(str::to_owned).collect()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(err.into()),
        }
    }
}

/// Resolves real `cargo`, `rustc`, `rustdoc`, `cc`, and a pinned `nats-server`
/// executable into `bin_dir` without relying on rustup overrides inside the
/// developer checkout.
pub fn provision_host_tools(bin_dir: &Path) -> Result<()> {
    let sysroot_out = Command::new("rustc")
        .arg("--print")
        .arg("sysroot")
        .current_dir(std::env::temp_dir())
        .output()
        .context("failed to query rustc sysroot")?;
    anyhow::ensure!(
        sysroot_out.status.success(),
        "rustc --print sysroot failed: {}",
        String::from_utf8_lossy(&sysroot_out.stderr)
    );
    let sysroot = PathBuf::from(String::from_utf8(sysroot_out.stdout)?.trim());
    let toolchain_bin = sysroot.join("bin");
    for tool in ["cargo", "rustc", "rustdoc"] {
        let source = toolchain_bin.join(tool);
        anyhow::ensure!(
            source.is_file(),
            "toolchain executable missing at {}",
            source.display()
        );
        symlink_replace(&source, &bin_dir.join(tool))?;
    }
    for tool in ["cc", "ld", "ar", "python3"] {
        if let Some(found) = find_on_system_or_ambient(tool) {
            symlink_replace(&found, &bin_dir.join(tool))?;
        }
    }
    // Provide a runnable `nats-server` reporting the pinned version so preflight
    // succeeds on hosts without system-wide `nats-server` installed.
    let nats_stub = bin_dir.join("nats-server");
    std::fs::write(
        &nats_stub,
        format!(
            "#!/bin/sh\nif [ \"${{1:-}}\" = \"--version\" ]; then\n  echo 'nats-server: v{NATS_PIN}'\n  exit 0\nfi\nexit 0\n"
        ),
    )?;
    std::fs::set_permissions(&nats_stub, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// Installs a `git` wrapper script in `bin_dir` that redirects ONLY the exact
/// canonical HTTPS URL (`CANONICAL_REMOTE_URL`) to `redirect_target`, refuses
/// any other outbound remote URL, and delegates all operations to `real_git`.
pub fn install_git_wrapper(
    bin_dir: &Path,
    real_git: &Path,
    redirect_target: &str,
    log_path: &Path,
    extra_allowed_prefix: Option<&str>,
) -> Result<()> {
    let allow_extra = extra_allowed_prefix.unwrap_or("");
    let script = format!(
        r#"#!/bin/sh
set -eu
real_git='{real_git}'
canonical='{canonical}'
canonical_no_git='{canonical_no_git}'
redirect='{redirect}'
log_file='{log_file}'
extra_prefix='{extra_prefix}'

new_args=""
subcmd=""
rewrote=0
# Use a shell function to rewrite positional parameters cleanly without eval.
rewrite_and_exec() {{
    count=$#
    i=0
    while [ "$i" -lt "$count" ]; do
        arg=$1
        shift
        i=$((i + 1))
        case "$arg" in
            ls-remote|fetch|clone|push|pull)
                if [ -z "$subcmd" ]; then subcmd="$arg"; fi
                ;;
        esac
        if [ "$arg" = "$canonical" ] || [ "$arg" = "$canonical_no_git" ]; then
            arg="$redirect"
            rewrote=1
        else
            case "$arg" in
                http://*|https://*|ssh://*|git://*|git@*)
                    if [ -n "$extra_prefix" ]; then
                        case "$arg" in
                            "$extra_prefix"*) ;;
                            *)
                                echo "fixture git refused unexpected outbound remote: $arg" >&2
                                exit 99
                                ;;
                        esac
                    else
                        echo "fixture git refused unexpected outbound remote: $arg" >&2
                        exit 99
                    fi
                    ;;
            esac
        fi
        set -- "$@" "$arg"
    done
    if [ "$rewrote" -eq 1 ]; then
        printf '%s\n' "${{subcmd:-unknown}}" >> "$log_file"
    fi
    exec "$real_git" "$@"
}}
rewrite_and_exec "$@"
"#,
        real_git = real_git.display(),
        canonical = CANONICAL_REMOTE_URL,
        canonical_no_git = CANONICAL_REMOTE_URL.trim_end_matches(".git"),
        redirect = redirect_target,
        log_file = log_path.display(),
        extra_prefix = allow_extra,
    );
    let wrapper = bin_dir.join("git");
    std::fs::write(&wrapper, script)?;
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn find_on_system_or_ambient(program: &str) -> Option<PathBuf> {
    for dir in ["/usr/bin", "/bin", "/usr/local/bin", "/opt/homebrew/bin"] {
        let candidate = Path::new(dir).join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let ambient = std::env::var_os("PATH")?;
    std::env::split_paths(&ambient)
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

fn symlink_replace(source: &Path, link: &Path) -> Result<()> {
    let _ = std::fs::remove_file(link);
    std::os::unix::fs::symlink(source, link)?;
    Ok(())
}

fn configure_git_identity(real_git: &Path, dir: &Path) -> Result<()> {
    run_git(real_git, dir, &["config", "user.name", "Test Developer"])?;
    run_git(
        real_git,
        dir,
        &["config", "user.email", "developer@example.test"],
    )?;
    run_git(real_git, dir, &["config", "commit.gpgsign", "false"])?;
    Ok(())
}

pub fn run_git(real_git: &Path, dir: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new(real_git)
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .with_context(|| format!("failed to run git {args:?}"))?;
    anyhow::ensure!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}
