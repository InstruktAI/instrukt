//! What the computer's service managers report registered, for one run.
use crate::install::Scheduler;
use crate::process::Invocation;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Duration;

type Names = Rc<BTreeSet<String>>;

/// The names each service manager reports registered, asked once and kept
/// until this run changes a registration. A request and the definitions made
/// from it share one: every resource is looked up by name under every
/// manager, and between two changes the answer is the same.
#[derive(Clone, Default)]
pub struct Registrations(Rc<RefCell<Vec<(Scheduler, Names)>>>);
impl Registrations {
    pub(super) fn listed(&self, scheduler: Scheduler) -> anyhow::Result<Names> {
        self.listed_by(scheduler, || ask(scheduler))
    }
    fn listed_by(
        &self,
        scheduler: Scheduler,
        ask: impl FnOnce() -> anyhow::Result<BTreeSet<String>>,
    ) -> anyhow::Result<Names> {
        if let Some((_, names)) = self.0.borrow().iter().find(|(of, _)| *of == scheduler) {
            return Ok(Rc::clone(names));
        }
        let names = Rc::new(ask()?);
        self.0.borrow_mut().push((scheduler, Rc::clone(&names)));
        Ok(names)
    }
    /// A registration changed, or a change was attempted: the next question
    /// goes to the manager.
    pub(super) fn changed(&self) {
        self.0.borrow_mut().clear();
    }
}

/// What `scheduler` reports registered now under any name: launchd's job
/// labels, systemd's units. Cron is read for its marked line instead.
fn ask(scheduler: Scheduler) -> anyhow::Result<BTreeSet<String>> {
    let (program, args, column): (&str, &[&str], usize) = match scheduler {
        Scheduler::Launchd => ("launchctl", &["list"], 2),
        Scheduler::SystemdUser => (
            "systemctl",
            &[
                "--user",
                "list-units",
                "--all",
                "--plain",
                "--no-legend",
                "--full",
            ],
            0,
        ),
        Scheduler::Crontab => return Ok(Default::default()),
    };
    let result = Invocation::program(program, args).run(Duration::from_secs(10))?;
    anyhow::ensure!(
        result.success,
        "cannot list {} registrations; restore access to it",
        scheduler.name()
    );
    Ok(result
        .stdout
        .lines()
        .filter_map(|line| line.split_whitespace().nth(column))
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{Registrations, Scheduler};

    #[test]
    fn registrations_are_asked_again_only_after_a_change() {
        let registrations = Registrations::default();
        let shared = registrations.clone();
        let ask = |registrations: &Registrations, name: &str| {
            registrations
                .listed_by(Scheduler::Launchd, || Ok([name.to_owned()].into()))
                .unwrap()
                .contains("after")
        };
        assert!(!ask(&registrations, "before"));
        assert!(!ask(&shared, "after"));
        shared.changed();
        assert!(ask(&registrations, "after"));
    }

    #[test]
    fn a_manager_that_could_not_be_asked_is_asked_again() {
        let registrations = Registrations::default();
        let refused = registrations.listed_by(Scheduler::Launchd, || anyhow::bail!("no access"));
        assert!(refused.is_err());
        let names = registrations.listed_by(Scheduler::Launchd, || Ok(["unit".to_owned()].into()));
        assert!(names.unwrap().contains("unit"));
    }
}
