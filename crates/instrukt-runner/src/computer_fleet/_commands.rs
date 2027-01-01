//! Hosting this computer's answers to commands from the developer's other
//! computers (`project/instrukt/spec/domain/runner`, "Questions between a
//! developer's computers"). `instrukt run` listens wherever a cluster
//! endpoint is configured; what a command does is its owner's, obtained
//! through [`PeerCommands`]. A company environment takes no part.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use instrukt_core::config::{Current, Env, NATS_KEY};
use instrukt_core::home::Home;
use instrukt_core::machine::{self, MachineId};

use super::_evaluation::fleet_allowed;
use super::_hosting::Hosting;
use super::_query::{Fleet, Unopened, open};
use crate::interfaces::{PeerCommands, PeerMessage, RunnerWiring};
use crate::transport::peers::{PeerError, Peers, Question};

const WORKER: &str = "peer-commands";

/// How long one wait for a command lasts before the worker looks whether it
/// should stop.
const POLL_WAIT: Duration = Duration::from_secs(1);

/// The longest wait before a lost endpoint is tried again.
const LONGEST_DELAY: Duration = Duration::from_secs(60);

/// `instrukt run`'s answering of commands, started and restarted on its
/// wakes.
#[derive(Default)]
pub(crate) struct CommandHost {
    worker: Option<Worker>,
    /// The endpoint settings the worker was started on.
    settings: Option<serde_yaml_ng::Value>,
}

impl CommandHost {
    pub(crate) fn refresh(
        &mut self,
        home: &Home,
        env: &Env,
        current: &Current,
        wiring: &RunnerWiring,
    ) {
        let commands = match &wiring.peer_commands {
            Some(commands) if fleet_allowed(home, wiring) => commands,
            _ => {
                self.worker = None;
                return;
            }
        };
        let admitted = current.get();
        let settings = admitted.global().get(Some(NATS_KEY), env).ok();
        if self.settings != settings || self.worker.as_ref().is_some_and(Worker::ended) {
            self.worker = None;
        }
        if self.worker.is_some() {
            return;
        }
        let fleet = match open(admitted.global()) {
            Ok(fleet) => fleet,
            Err(Unopened::NotConfigured) => return,
            Err(Unopened::Unusable(error)) => {
                tracing::warn!(event = "peer_commands_unstarted", %error);
                return;
            }
        };
        let started = machine::machine_id(home)
            .map_err(|error| error.to_string())
            .and_then(|computer| {
                let stop = Arc::new(AtomicBool::new(false));
                let hosting = Hosting::new(home, env, current, wiring, Arc::clone(&stop));
                Worker::start(fleet, computer, Arc::clone(commands), hosting, stop)
                    .map_err(|error| error.to_string())
            });
        match started {
            Ok(worker) => {
                self.worker = Some(worker);
                self.settings = settings;
            }
            Err(error) => tracing::error!(event = "peer_commands_unstarted", %error),
        }
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    fn start(
        fleet: Fleet,
        computer: MachineId,
        commands: Arc<dyn PeerCommands>,
        hosting: Hosting,
        stop: Arc<AtomicBool>,
    ) -> std::io::Result<Self> {
        let stopping = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name(WORKER.into())
            .spawn(move || {
                let answer = |question: Question| answer(&*commands, &hosting, question);
                let mut delay = POLL_WAIT;
                while !stopping.load(Ordering::Relaxed) {
                    let Err(error) = serve(&fleet, &computer, &answer, &stopping, &mut delay)
                    else {
                        return;
                    };
                    if matches!(error, PeerError::Unvouched) {
                        tracing::info!(event = "peer_commands_withheld", %error);
                    } else {
                        tracing::warn!(event = "peer_commands_interrupted", %error);
                    }
                    if !stopping.load(Ordering::Relaxed) {
                        std::thread::park_timeout(delay);
                    }
                    delay = (delay * 2).min(LONGEST_DELAY);
                }
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    fn ended(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

/// The answer to `question`: work's to a command on its record, this
/// computer's own to what concerns it as a build computer.
fn answer(commands: &dyn PeerCommands, hosting: &Hosting, question: Question) -> Option<Vec<u8>> {
    let read = serde_json::from_slice::<PeerMessage>(&question.body)
        .inspect_err(|error| tracing::warn!(event = "peer_message_unreadable", %error));
    match read.ok()? {
        PeerMessage::Work(command) => commands.answer(&Question {
            from: question.from,
            body: serde_json::to_vec(&command).ok()?,
        }),
        PeerMessage::Offer {
            project,
            role,
            repository,
            chosen,
        } => {
            let offer = hosting.offer(&project, &role, repository.as_deref(), chosen);
            serde_json::to_vec(&offer).ok()
        }
        PeerMessage::Reach => serde_json::to_vec(&()).ok(),
        PeerMessage::Lists { project } => {
            serde_json::to_vec(&hosting.lists(commands.lists(&project)?)).ok()
        }
        PeerMessage::Introduce => serde_json::to_vec(&hosting.introduce()).ok(),
        PeerMessage::Prove => serde_json::to_vec(&hosting.prove(&question.from)).ok(),
        PeerMessage::Host(hosted) => {
            serde_json::to_vec(&hosting.host(&question.from, &hosted)).ok()
        }
        PeerMessage::AdhocTurnEnded(notice) => {
            serde_json::to_vec(&hosting.adhoc_turn_ended(&question.from, &notice)).ok()
        }
    }
}

/// Answers commands until told to stop, or until the endpoint fails.
fn serve(
    fleet: &Fleet,
    computer: &MachineId,
    answer: &dyn Fn(Question) -> Option<Vec<u8>>,
    stopping: &AtomicBool,
    delay: &mut Duration,
) -> Result<(), PeerError> {
    let peers = Peers::new(fleet.client()?, computer.clone());
    // Whoever could speak as another computer could change its todos.
    if !peers.vouched()? {
        return Err(PeerError::Unvouched);
    }
    let mut listener = peers.listen()?;
    tracing::info!(event = "peer_commands_listening");
    while !stopping.load(Ordering::Relaxed) {
        listener.answer_next(POLL_WAIT, answer)?;
        *delay = POLL_WAIT;
    }
    Ok(())
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            handle.thread().unpark();
            if let Err(error) = handle.join() {
                tracing::error!(event = "peer_commands_panicked", ?error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::Arc;

    use instrukt_core::config::{Admitted, Current, Env, GLOBAL_SCHEMA_VERSION};
    use instrukt_core::home::Home;
    use instrukt_core::ids::ProjectSlug;

    use super::CommandHost;
    use crate::interfaces::{HistoryScope, ListPresence, PeerCommands, RunnerWiring};
    use crate::test_doubles::FakeCompanyPorts;
    use crate::transport::peers::Question;

    struct Silent;
    impl PeerCommands for Silent {
        fn answer(&self, _question: &Question) -> Option<Vec<u8>> {
            None
        }
        fn lists(&self, _project: &ProjectSlug) -> Option<ListPresence> {
            None
        }
    }

    #[test]
    fn a_company_environment_listens_for_no_commands() {
        let dir = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(dir.path().to_path_buf());
        instrukt_core::fsx::create_dir_all(home.root()).unwrap();
        instrukt_core::fsx::write(
            home.root().join("instrukt.yaml"),
            format!(
                "schema_version: {GLOBAL_SCHEMA_VERSION}\nnats:\n  local: {{url: 'nats://127.0.0.1:1'}}\n  seed: ${{INSTRUKT_NATS_SEED}}\n"
            ),
        )
        .unwrap();
        let seed = nkeys::KeyPair::new_user().seed().unwrap();
        instrukt_core::fsx::atomic_write_with_permissions(
            &home.root().join("secrets.env"),
            format!("INSTRUKT_NATS_SEED={seed}\n").as_bytes(),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let current = Current::new(Admitted::load(&home).unwrap().generation);
        let listens = |scope| {
            let wiring = RunnerWiring {
                peer_commands: Some(Arc::new(Silent)),
                company: Some(Arc::new(FakeCompanyPorts::new().with_history_scope(scope))),
                ..Default::default()
            };
            let mut host = CommandHost::default();
            host.refresh(&home, &Env::default(), &current, &wiring);
            host.worker.is_some()
        };

        assert!(listens(Ok(HistoryScope::Operator)));
        assert!(!listens(Ok(HistoryScope::Company(
            ProjectSlug::parse("acme").unwrap()
        ))));
        assert!(!listens(Err("unreadable".into())));
    }
}
