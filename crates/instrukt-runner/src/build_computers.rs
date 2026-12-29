//! The developer's other computers as places to run a todo
//! (`project/instrukt/spec/feature/runner/build-computers`), as the home
//! computer's pickup sees them. Each answers for itself; one that does not
//! answer takes no work.

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;
use std::time::Duration;

use instrukt_core::config::Configuration;
use instrukt_core::home::Home;
use instrukt_core::ids::{ProjectSlug, RoleName};
use instrukt_core::machine::{self, MachineId};
use serde::de::DeserializeOwned;

use crate::computer_fleet::{self, Unopened};
use crate::interfaces::{HostReply, HostedTodo, Offer, OpenOffer, PeerMessage, TodoPlacement};
use crate::runtime::{RuntimeError, SessionPlace};
use crate::transport::peers::Peers;

/// How long a present computer may take to say whether it takes work.
const OFFER_WAIT: Duration = Duration::from_secs(5);
/// How long it may take to fetch the code and keep that a todo runs there.
const HOST_WAIT: Duration = Duration::from_secs(30);

/// A computer and what it offers.
pub(crate) struct Candidate {
    pub(crate) computer: MachineId,
    pub(crate) offer: OpenOffer,
}

type Asked = BTreeMap<(ProjectSlug, RoleName), Option<(MachineId, OpenOffer)>>;

/// The other computers, asked once per dispatch pass for each kind of work.
pub(crate) struct BuildComputers<'a> {
    home: &'a Home,
    /// Whether this home takes part at all: a company's never does.
    takes_part: bool,
    fleet: OnceCell<Option<(Peers, Vec<MachineId>)>>,
    asked: RefCell<Asked>,
}

impl<'a> BuildComputers<'a> {
    pub(crate) fn new(home: &'a Home, takes_part: bool) -> Self {
        Self {
            home,
            takes_part,
            fleet: OnceCell::new(),
            asked: RefCell::default(),
        }
    }

    /// The exchange with the others, and who they are.
    fn fleet(&self) -> Option<&(Peers, Vec<MachineId>)> {
        self.fleet
            .get_or_init(|| {
                self.takes_part
                    .then(|| self.join())
                    .and_then(|joined| {
                        joined
                            .inspect_err(
                                |error| tracing::warn!(event = "build_computers_unread", %error),
                            )
                            .ok()
                    })
                    .flatten()
            })
            .as_ref()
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
            .map(|member| member.computer)
            .filter(|computer| *computer != me)
            .collect();
        let client = fleet.client().map_err(|error| error.to_string())?;
        Ok(Some((Peers::new(client, me), others)))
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

    /// Whether `computer` takes a todo of `project`; `None` when it does not
    /// answer.
    pub(crate) fn offer(
        &self,
        computer: &MachineId,
        project: &ProjectSlug,
        role: &RoleName,
    ) -> Option<Offer> {
        let message = PeerMessage::Offer {
            project: project.clone(),
            role: role.clone(),
        };
        self.ask(computer, &message, OFFER_WAIT)
    }

    /// A computer that takes a todo of `project` now and on which `reached`
    /// says a session can start.
    pub(crate) fn choose(
        &self,
        project: &ProjectSlug,
        role: &RoleName,
        reached: &dyn Fn(&SessionPlace) -> Result<(), RuntimeError>,
    ) -> Option<Candidate> {
        let kind = (project.clone(), role.clone());
        if let Some(known) = self.asked.borrow().get(&kind) {
            return known.clone().map(candidate);
        }
        let others = self.fleet().map_or(&[][..], |(_, others)| others);
        let chosen = others.iter().find_map(|computer| {
            match self.offer(computer, project, role)? {
                Offer::Open(offer) => match reached(&offer.place) {
                    Ok(()) => Some((computer.clone(), *offer)),
                    Err(error) => {
                        tracing::warn!(event = "build_computer_unlinked", %computer, %project, %error);
                        None
                    }
                },
                Offer::Closed { reason } => {
                    tracing::debug!(event = "build_computer_declined", %computer, %project, reason);
                    None
                }
            }
        });
        self.asked.borrow_mut().insert(kind, chosen.clone());
        chosen.map(candidate)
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

fn candidate((computer, offer): (MachineId, OpenOffer)) -> Candidate {
    Candidate { computer, offer }
}
