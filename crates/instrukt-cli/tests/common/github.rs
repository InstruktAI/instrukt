//! CLI fixture wiring for the shared loopback GitHub server.

use super::TestEnv;
use instrukt_test_support::github as server;
pub use server::{
    CannedResponse, CheckRun, Conclusion, FakeGitHub, IssueSeed, PullSeed, ReleaseAssetSeed,
    ReleaseSeed, StatusState, WebhookDeliverySeed, WebhookRedeliveryPayload, WebhookSeed,
};

pub fn start() -> FakeGitHub {
    FakeGitHub::start(|error| {
        assert!(std::thread::panicking(), "{error}");
        // Preserve the original panic while reporting the worker failure too.
        eprintln!("{error}");
    })
    .unwrap()
}

impl TestEnv {
    pub fn configure_github(&self, fake: &FakeGitHub) {
        fake.configure_at(self.home(), &self.instrukt_home())
            .unwrap();
    }

    pub fn with_fake_github(&self) -> FakeGitHub {
        let fake = start();
        self.configure_github(&fake);
        fake
    }
}

pub fn configure_apps(env: &TestEnv, api: &str, clock: &std::path::Path) {
    server::configure_apps_at(env.home(), &env.instrukt_home(), api, clock).unwrap();
}

pub fn sync_auth_clock(home: &std::path::Path, now: Option<&str>) {
    server::sync_auth_clock(home, now).unwrap();
}
