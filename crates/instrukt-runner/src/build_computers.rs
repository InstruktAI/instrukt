//! The developer's other computers as places to run a todo
//! (`project/instrukt/spec/feature/runner/build-computers`), as the home
//! computer's pickup sees them. Each answers for itself; one that does not
//! answer takes no work.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use instrukt_core::config::{Configuration, HomeOwner, home_owner};
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName, TodoSlug};
use instrukt_core::machine::{self, MachineId};
use instrukt_core::publication::PublishedRecord;
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};

use crate::computer_fleet::{self, LastSeen, Unopened};
use crate::interfaces::{
    AdhocTurnNotice, AdhocTurnReply, ChosenComputer, HostReply, HostedTodo, Introduction,
    ListStanding, Offer, OpenOffer, PeerMessage, Placements, ProjectRef, TodoPlacement,
    WorkInterfaceError,
};
use crate::runtime::{RuntimeAdapter, SessionPlace};
use crate::sessions::SessionsError;
use crate::transport::peers::{PeerError, Peers};

/// How long a present computer may take to say whether it takes work.
const OFFER_WAIT: Duration = Duration::from_secs(5);
/// How long it may take to fetch the code and keep that a todo runs there.
const HOST_WAIT: Duration = Duration::from_secs(30);

/// A computer not seen for this long is away, and is not waited for. A
/// present one writes its entry far more often.
const PRESENT: jiff::SignedDuration = jiff::SignedDuration::from_mins(5);

/// How long it may take to list the sign-ins at its runtime.
const PROOF_WAIT: Duration = Duration::from_secs(15);

/// How long a computer may take to introduce itself.
const INTRODUCTION_WAIT: Duration = Duration::from_secs(10);

/// How long a project home computer may take to classify and record a
/// forwarded ad hoc turn ending.
const ADHOC_TURN_WAIT: Duration = Duration::from_secs(10);

/// Forwards an observed ad hoc turn ending to the project's home computer over
/// the vouched peer channel. Returns `Ok(None)` when the home computer did not
/// answer within the timeout so the caller retains the observation for retry.
pub(crate) fn report_adhoc_turn(
    home: &Home,
    now: Timestamp,
    keeper: &MachineId,
    notice: &AdhocTurnNotice,
) -> Result<Option<AdhocTurnReply>, String> {
    takes_part(home)?;
    let computers = BuildComputers::new(home, true, now);
    let Some((peers, others)) = computers.join()? else {
        return Ok(None);
    };
    let computers = BuildComputers {
        fleet: OnceCell::from(Some((peers, others))),
        ..computers
    };
    Ok(computers.ask(
        keeper,
        &PeerMessage::AdhocTurnEnded(notice.clone()),
        ADHOC_TURN_WAIT,
    ))
}

/// The developer's other computers seen lately, each with what it says of
/// itself; `None` for one that does not answer.
/// Fails with the reason when none can be asked.
pub fn introductions(
    home: &Home,
    now: Timestamp,
) -> Result<Vec<(MachineId, Option<Introduction>)>, String> {
    ask_each(home, now, &PeerMessage::Introduce)
}

/// What each of the developer's other computers seen lately has of
/// `project`'s todos; `None` for one that does not answer.
/// Fails with the reason when none can be asked.
pub fn lists(
    home: &Home,
    now: Timestamp,
    project: &ProjectSlug,
) -> Result<Vec<(MachineId, Option<ListStanding>)>, String> {
    let message = PeerMessage::Lists {
        project: project.clone(),
    };
    ask_each(home, now, &message)
}

fn ask_each<T: DeserializeOwned>(
    home: &Home,
    now: Timestamp,
    message: &PeerMessage,
) -> Result<Vec<(MachineId, Option<T>)>, String> {
    takes_part(home)?;
    let computers = BuildComputers::new(home, true, now);
    let Some((peers, others)) = computers.join()? else {
        return Ok(Vec::new());
    };
    let computers = BuildComputers {
        fleet: OnceCell::from(Some((peers, others.clone()))),
        ..computers
    };
    Ok(others
        .iter()
        .map(|computer| {
            let said = computers.ask(computer, message, INTRODUCTION_WAIT);
            (computer.clone(), said)
        })
        .collect())
}

/// Fails with the reason where this home takes no part in what the
/// developer's computers share: a company's does not, nor one that cannot
/// tell whose it is.
fn takes_part(home: &Home) -> Result<(), String> {
    let guest = Configuration::load_global(home)
        .and_then(|config| config.installation_guest())
        .map_err(|error| error.to_string())?;
    match home_owner(home)? {
        HomeOwner::Operator if !guest => Ok(()),
        _ => Err("this is a company's environment".into()),
    }
}

/// Whether this is a build computer. It runs the todos it keeps itself and
/// hands none out.
fn keeps_its_own(home: &Home) -> bool {
    let build_computer =
        Configuration::load_global(home).and_then(|config| config.runner_build_computer());
    build_computer.unwrap_or_else(|error| {
        tracing::warn!(event = "build_computer_unread", %error);
        true
    })
}

/// What a computer answers to show that `sign_in` was made at its own
/// runtime. It names both computers, so an answer to one says nothing to
/// another that passes it on.
pub(crate) fn proof(sign_in: &str, asker: &MachineId, answering: &MachineId) -> String {
    let named = format!("instrukt sign-in\n{sign_in}\n{asker}\n{answering}");
    hex::encode(Sha256::digest(named.as_bytes()))
}

/// Why a todo cannot run on the computer a person named.
#[derive(Debug, thiserror::Error)]
pub enum NotAssigned {
    #[error("the todo already started; its computer is chosen before that")]
    Started,
    #[error("no computer named `{0}` was seen lately; `instrukt fleet computers` lists them")]
    Unknown(String),
    #[error("`{0}` is away: it does not answer")]
    Away(String),
    #[error("`{0}` cannot take the todo: {1}")]
    Declined(String, String),
    #[error("the runtime here cannot start a session on `{0}`: {1}")]
    Unlinked(String, String),
    #[error("no other computer can be used here: {0}")]
    Alone(String),
    #[error(transparent)]
    Work(#[from] WorkInterfaceError),
}

/// A person's choice of a computer for a todo, and what they choose from.
pub struct Assigning<'a> {
    pub home: &'a Home,
    pub adapter: &'a dyn RuntimeAdapter,
    pub placements: &'a dyn Placements,
    pub project: &'a ProjectRef,
    pub todo: &'a TodoSlug,
    /// The role its orchestrator has.
    pub role: &'a RoleName,
    pub now: Timestamp,
}

impl Assigning<'_> {
    /// Has the todo run on this computer, above its limit and room.
    pub fn here(&self) -> Result<(), NotAssigned> {
        self.unstarted()?;
        Ok(self.placements.choose_here(self.project, self.todo)?)
    }

    /// Has the todo run on the computer `named`, by its name in the runtime
    /// or its identity. Returns its name.
    pub fn on(&self, named: &str) -> Result<String, NotAssigned> {
        self.unstarted()?;
        takes_part(self.home).map_err(NotAssigned::Alone)?;
        if keeps_its_own(self.home) {
            let own = "the todos a build computer keeps itself run on it";
            return Err(NotAssigned::Alone(own.into()));
        }
        let computers = BuildComputers::new(self.home, true, self.now);
        let others = computers.fleet().map_or(&[][..], |(_, others)| others);
        let computer = others
            .iter()
            .find(|computer| {
                computer.as_str() == named
                    || computers
                        .ask::<Introduction>(computer, &PeerMessage::Introduce, INTRODUCTION_WAIT)
                        .and_then(|said| said.name)
                        .is_some_and(|name| name.eq_ignore_ascii_case(named))
            })
            .ok_or_else(|| NotAssigned::Unknown(named.to_owned()))?;
        let offer = match computers.offer(computer, &self.project.slug, self.role, true) {
            None => return Err(NotAssigned::Away(named.to_owned())),
            Some(Offer::Closed { reason }) => {
                return Err(NotAssigned::Declined(named.to_owned(), reason));
            }
            Some(Offer::Open(offer)) => *offer,
        };
        computers
            .reach(self.adapter, computer, &offer.place)
            .map_err(|error| NotAssigned::Unlinked(named.to_owned(), error))?;
        let name = offer.name.clone().unwrap_or_else(|| named.to_owned());
        self.placements.place(
            self.project,
            self.todo,
            &ChosenComputer {
                computer: computer.clone(),
                name: offer.name,
                by_person: true,
            },
        )?;
        Ok(name)
    }

    fn unstarted(&self) -> Result<(), NotAssigned> {
        if self.placements.standing(self.project, self.todo)?.unstarted {
            Ok(())
        } else {
            Err(NotAssigned::Started)
        }
    }
}

/// A computer and what it offers.
#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) computer: MachineId,
    pub(crate) offer: OpenOffer,
}

type Asked = BTreeMap<(ProjectSlug, RoleName), Vec<Candidate>>;

/// The other computers, asked once per dispatch pass for each kind of work.
pub(crate) struct BuildComputers<'a> {
    home: &'a Home,
    /// Whether this home takes part at all: a company's never does.
    takes_part: bool,
    fleet: OnceCell<Option<(Peers, Vec<MachineId>)>>,
    asked: RefCell<Asked>,
    now: Timestamp,
    /// This computer's idle capacity while it has room.
    here: OnceCell<Option<f64>>,
}

impl<'a> BuildComputers<'a> {
    pub(crate) fn new(home: &'a Home, allowed: bool, now: Timestamp) -> Self {
        Self {
            home,
            takes_part: allowed && takes_part(home).is_ok(),
            fleet: OnceCell::new(),
            asked: RefCell::default(),
            now,
            here: OnceCell::new(),
        }
    }

    /// This computer's idle processor capacity, in cores;
    /// `None` while the runtime reports it short of something, or cannot
    /// say.
    pub(crate) fn room_here(
        &self,
        adapter: impl FnOnce() -> Result<Arc<dyn RuntimeAdapter>, SessionsError>,
    ) -> Option<f64> {
        *self.here.get_or_init(|| {
            let read = adapter()
                .map_err(|error| error.to_string())
                .and_then(|adapter| adapter.room(self.home).map_err(|error| error.to_string()));
            match read {
                Ok(room) if room.strains.is_empty() => Some(room.idle_cores),
                Ok(room) => {
                    let strains: Vec<String> =
                        room.strains.iter().map(ToString::to_string).collect();
                    tracing::info!(event = "computer_without_room", under_pressure = %strains.join(", "));
                    None
                }
                Err(error) => {
                    tracing::warn!(event = "computer_room_unread", %error);
                    None
                }
            }
        })
    }

    /// The exchange with the others, and who they are.
    fn fleet(&self) -> Option<&(Peers, Vec<MachineId>)> {
        self.fleet
            .get_or_init(|| {
                if !self.takes_part {
                    return None;
                }
                self.join().unwrap_or_else(|error| {
                    // Not a warning: a developer without build computers
                    // has nothing to act on. `instrukt fleet computers`
                    // tells one who has.
                    tracing::info!(event = "build_computers_unused", %error);
                    None
                })
            })
            .as_ref()
    }

    /// Whether this computer reaches what the developer's computers share.
    pub(crate) fn connected(&self) -> bool {
        self.fleet().is_some()
    }

    fn join(&self) -> Result<Option<(Peers, Vec<MachineId>)>, String> {
        let config = Configuration::load_global(self.home).map_err(|error| error.to_string())?;
        let fleet = match computer_fleet::open(&config) {
            Ok(fleet) => fleet,
            Err(Unopened::NotConfigured) => return Ok(None),
            Err(Unopened::Unusable(error)) => return Err(error.to_string()),
        };
        let me = machine::machine_id(self.home).map_err(|error| error.to_string())?;
        let others = fleet
            .members()
            .map_err(|unread| format!("the membership record: {unread:?}"))?
            .members
            .into_iter()
            .filter(|member| match member.last_seen {
                LastSeen::At(seen) => self.now.duration_since(seen) < PRESENT,
                LastSeen::Unknown => false,
            })
            .map(|member| member.computer)
            .filter(|computer| *computer != me)
            .collect();
        let client = fleet.client().map_err(|error| error.to_string())?;
        let peers = Peers::new(client, me);
        match peers.vouched() {
            Ok(true) => Ok(Some((peers, others))),
            Ok(false) => Err(PeerError::Unvouched.to_string()),
            Err(error) => Err(error.to_string()),
        }
    }

    fn ask<T: DeserializeOwned>(
        &self,
        computer: &MachineId,
        message: &PeerMessage,
        patience: Duration,
    ) -> Option<T> {
        let (peers, _) = self.fleet()?;
        let answer = serde_json::to_vec(message)
            .map_err(|error| error.to_string())
            .and_then(|body| {
                peers
                    .ask(computer, body, patience)
                    .map_err(|error| error.to_string())
            })
            .and_then(|answer| serde_json::from_slice(&answer).map_err(|error| error.to_string()));
        answer
            .inspect_err(
                |error| tracing::debug!(event = "build_computer_silent", %computer, %error),
            )
            .ok()
    }

    /// Whether `computer` takes a todo of `project`, which a person `chosen`
    /// it for or not; `None` when it does not answer.
    pub(crate) fn offer(
        &self,
        computer: &MachineId,
        project: &ProjectSlug,
        role: &RoleName,
        chosen: bool,
    ) -> Option<Offer> {
        let repository = PublishedRecord::load(self.home, project)
            .ok()
            .flatten()
            .and_then(|record| {
                let config = Configuration::load(self.home, Some(&record.checkout)).ok()?;
                let api_url = config.github_api_url().ok()?;
                instrukt_core::github::repository(&config, api_url, &record.checkout).ok()
            });
        let message = PeerMessage::Offer {
            project: project.clone(),
            role: role.clone(),
            repository,
            chosen,
        };
        self.ask(computer, &message, OFFER_WAIT)
    }

    /// Signs in at `place`, which `computer` offered, and makes sure that it
    /// is that computer's own: it could name any other this one is linked to.
    pub(crate) fn reach(
        &self,
        adapter: &dyn RuntimeAdapter,
        computer: &MachineId,
        place: &SessionPlace,
    ) -> Result<(), String> {
        let sign_in = adapter
            .reach(self.home, place)
            .map_err(|error| error.to_string())?;
        let me = machine::machine_id(self.home).map_err(|error| error.to_string())?;
        let proven: Vec<String> = self
            .ask(computer, &PeerMessage::Prove, PROOF_WAIT)
            .unwrap_or_default();
        if proven.contains(&proof(&sign_in, &me, computer)) {
            return Ok(());
        }
        Err("it did not show that the runtime it names is its own".into())
    }

    /// The computers that take a todo of `project` now, the one with the
    /// most room first.
    pub(crate) fn candidates(&self, project: &ProjectSlug, role: &RoleName) -> Vec<Candidate> {
        if keeps_its_own(self.home) {
            return Vec::new();
        }
        let kind = (project.clone(), role.clone());
        if let Some(known) = self.asked.borrow().get(&kind) {
            return known.clone();
        }
        let others = self.fleet().map_or(&[][..], |(_, others)| others);
        let mut open: Vec<Candidate> = others
            .iter()
            .filter_map(|computer| match self.offer(computer, project, role, false)? {
                Offer::Open(offer) => Some(Candidate {
                    computer: computer.clone(),
                    offer: *offer,
                }),
                Offer::Closed { reason } => {
                    tracing::info!(event = "build_computer_declined", %computer, %project, reason);
                    None
                }
            })
            .collect();
        open.sort_by(|a, b| b.offer.idle_cores.total_cmp(&a.offer.idle_cores));
        self.asked.borrow_mut().insert(kind, open.clone());
        open
    }

    /// Has the computer `placed` names keep that the todo runs there.
    pub(crate) fn host(
        &self,
        project: &ProjectSlug,
        slug: &instrukt_core::ids::TodoSlug,
        placed: &TodoPlacement,
    ) -> HostReply {
        let message = PeerMessage::Host(HostedTodo {
            project: project.clone(),
            todo: placed.todo.clone(),
            slug: slug.clone(),
            generation: placed.generation,
        });
        self.ask(&placed.computer, &message, HOST_WAIT)
            .unwrap_or(HostReply::Pending)
    }
}
