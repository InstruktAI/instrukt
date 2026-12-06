use super::TestEnv;

/// The operator's clock of a test (`INSTRUKT_NOW=@<file>`), which the
/// runner reads at any moment: each new time replaces the file whole.
pub struct OperatorClock {
    file: std::path::PathBuf,
    now: jiff::Timestamp,
}

impl OperatorClock {
    pub fn on(env: &mut TestEnv, at: &str) -> Self {
        let clock = Self {
            file: env.path("clock"),
            now: at.parse().unwrap(),
        };
        clock.write();
        env.set_env("INSTRUKT_NOW", &format!("@{}", clock.file.display()));
        clock
    }

    pub fn advance(&mut self, minutes: i64) {
        self.advance_seconds(minutes * 60);
    }

    pub fn advance_seconds(&mut self, seconds: i64) {
        self.now += jiff::SignedDuration::from_secs(seconds);
        self.write();
    }

    fn write(&self) {
        let next = self.file.with_extension("next");
        std::fs::write(&next, self.now.to_string()).unwrap();
        std::fs::rename(&next, &self.file).unwrap();
    }
}
