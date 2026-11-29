//! Real, disposable Redis on a test-owned Unix socket or loopback TCP port.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use tempfile::TempDir;

pub struct RedisServer {
    pub url: String,
    child: Child,
    dir: TempDir,
    home: PathBuf,
    port: Option<u16>,
}

impl RedisServer {
    pub fn new(env: &super::TestEnv) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("instrukt-redis-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket: PathBuf = dir.path().join("redis.sock");
        let mut child = spawn(env.home(), dir.path(), &socket);
        let url = format!("unix://{}", socket.display());
        ready(&mut child, &url);
        Self {
            url,
            child,
            dir,
            home: env.home().to_path_buf(),
            port: None,
        }
    }

    /// A real operator bus bound only to an ephemeral loopback TCP port.
    pub fn loopback(env: &super::TestEnv) -> Self {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let dir = tempfile::Builder::new()
            .prefix("instrukt-redis-")
            .tempdir()
            .unwrap();
        let mut child = spawn_loopback(dir.path(), port);
        let url = format!("redis://127.0.0.1:{port}/");
        ready(&mut child, &url);
        Self {
            url,
            child,
            dir,
            home: env.home().to_path_buf(),
            port: Some(port),
        }
    }

    pub fn restart(&mut self) {
        assert!(
            self.child.try_wait().unwrap().is_some(),
            "stop this disposable instance before restarting it"
        );
        self.child = match self.port {
            Some(port) => spawn_loopback(self.dir.path(), port),
            None => spawn(
                &self.home,
                self.dir.path(),
                Path::new(self.url.strip_prefix("unix://").unwrap()),
            ),
        };
        ready(&mut self.child, &self.url);
    }

    pub fn connection(&self) -> redis::Connection {
        redis::Client::open(self.url.as_str())
            .unwrap()
            .get_connection()
            .unwrap()
    }

    pub fn stop(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

fn spawn_loopback(dir: &Path, port: u16) -> Child {
    Command::new(super::tool_executable("redis-server"))
        .args([
            "--bind",
            "127.0.0.1",
            "--port",
            &port.to_string(),
            "--protected-mode",
            "yes",
            "--save",
            "",
            "--appendonly",
            "no",
            "--dir",
        ])
        .arg(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

impl Drop for RedisServer {
    fn drop(&mut self) {
        if self.child.try_wait().unwrap().is_none() {
            self.child.kill().unwrap();
        }
        self.child.wait().unwrap();
    }
}

fn spawn(_home: &Path, dir: &Path, socket: &Path) -> Child {
    Command::new(super::tool_executable("redis-server"))
        .env_clear()
        .env("HOME", std::env::var_os("HOME").unwrap())
        .args([
            "--port",
            "0",
            "--save",
            "",
            "--appendonly",
            "no",
            "--unixsocketperm",
            "700",
            "--unixsocket",
        ])
        .arg(socket)
        .arg("--dir")
        .arg(dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn ready(child: &mut Child, url: &str) {
    let client = redis::Client::open(url).unwrap();
    super::wait_until("disposable Redis startup", Duration::from_secs(10), || {
        if let Ok(mut conn) = client.get_connection()
            && redis::cmd("PING").query::<String>(&mut conn).is_ok()
        {
            return true;
        }
        assert!(
            child.try_wait().unwrap().is_none(),
            "disposable Redis stopped during startup"
        );
        false
    });
}
