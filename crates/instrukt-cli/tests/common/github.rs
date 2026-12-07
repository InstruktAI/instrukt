//! CLI fixture wiring for the shared loopback GitHub server.

#[path = "../../../instrukt-todos/tests/support/github/mod.rs"]
mod server;

use super::TestEnv;
pub use server::{
    CannedResponse, CheckRun, Conclusion, FakeGitHub, IssueSeed, PullSeed, ReleaseAssetSeed,
    ReleaseSeed, StatusState, sync_auth_clock,
};
#[allow(
    unused_imports,
    reason = "keep the CLI harness's public response types"
)]
pub use server::{IssueView, RecordedRequest, RequestPause};

impl FakeGitHub {
    pub fn configure(&self, env: &TestEnv) {
        self.configure_at(env.home(), &env.instrukt_home());
    }
}

impl TestEnv {
    pub fn with_fake_github(&self) -> FakeGitHub {
        let fake = FakeGitHub::start();
        fake.configure(self);
        fake
    }
}

pub fn configure_apps(env: &TestEnv, api: &str, clock: &std::path::Path) {
    server::configure_apps_at(env.home(), &env.instrukt_home(), api, clock);
}
