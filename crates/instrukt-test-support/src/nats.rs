//! Disposable NATS servers on a loopback port.
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use instrukt_core::fsx;
use nkeys::KeyPair;
use tempfile::TempDir;

type Failure = Box<dyn std::error::Error>;

/// A key and the subjects the server lets it use.
pub struct Grant<'a> {
    pub key: &'a KeyPair,
    pub publish: Vec<String>,
    pub subscribe: Vec<String>,
}

pub struct NatsServer {
    pub url: String,
    child: Child,
    _dir: TempDir,
}

impl NatsServer {
    /// A server admitting the keys of `grants`, each to its subjects alone.
    pub fn granting(grants: &[Grant<'_>]) -> Result<Self, Failure> {
        let users: String = grants
            .iter()
            .map(|grant| {
                format!(
                    "{{ nkey: {:?}, permissions: {{ publish: {:?}, subscribe: {:?} }} }}\n",
                    grant.key.public_key(),
                    grant.publish,
                    grant.subscribe
                )
            })
            .collect();
        Self::started(|_| format!("authorization {{ users: [\n{users}] }}\n"))
    }

    /// A server with JetStream on that admits any key.
    pub fn with_jetstream() -> Result<Self, Failure> {
        Self::started(|dir| format!("jetstream {{ store_dir: {:?} }}\n", dir.join("js")))
    }

    /// A server on a free port with `settings`, given its own directory.
    fn started(settings: impl FnOnce(&Path) -> String) -> Result<Self, Failure> {
        let dir = fsx::temp_dir(tempfile::Builder::new().prefix("instrukt-nats-"))?;
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let config = dir.path().join("nats.conf");
        fsx::write(
            &config,
            format!(
                "host: \"127.0.0.1\"\nport: {port}\n{}",
                settings(dir.path())
            ),
        )?;
        let mut child = Command::new(program()?)
            .arg("-c")
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        crate::wait::wait_until("the NATS server", Duration::from_secs(20), || {
            TcpStream::connect(("127.0.0.1", port)).is_ok()
                || child.try_wait().is_ok_and(|ended| ended.is_some())
        })?;
        if let Some(status) = child.try_wait()? {
            return Err(format!("nats-server ended at its start: {status}").into());
        }
        Ok(Self {
            url: format!("nats://127.0.0.1:{port}"),
            child,
            _dir: dir,
        })
    }
}

impl Drop for NatsServer {
    fn drop(&mut self) {
        if self.child.kill().is_ok() {
            self.child.wait().ok();
        }
    }
}

fn program() -> Result<PathBuf, Failure> {
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("nats-server"))
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| "required test tool nats-server is not on PATH".into())
}
