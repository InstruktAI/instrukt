//! Construction of one-shot and long-lived concrete adapters sharing
//! instance-scoped readiness snapshot state.
use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_outside::Gate;
use instrukt_runtime::{RuntimeAdapter, RuntimeFactory, SessionPlaces};

use crate::_t3::Elsewhere;
use crate::_t3_readiness::{Issuing, ReadTokenLease, SharedSnapshot, new_shared_snapshot};
use crate::{T3, T3_DECLARATION};

/// Factory constructing one-shot or long-lived T3 adapters that share one
/// instance-scoped last-observed readiness snapshot.
pub struct T3Factory {
    last_snapshot: SharedSnapshot,
    issuing: Issuing,
    /// The read token every adapter of a runner process shares.
    lease: Option<Arc<ReadTokenLease>>,
    elsewhere: Elsewhere,
}

impl Default for T3Factory {
    fn default() -> Self {
        Self::new()
    }
}

impl T3Factory {
    /// For a command: each of its adapters issues and revokes its own tokens.
    pub fn new() -> Self {
        Self {
            last_snapshot: new_shared_snapshot(),
            issuing: Issuing::default(),
            lease: None,
            elsewhere: Elsewhere::default(),
        }
    }

    /// For a runner: its adapters read with one kept token, which the
    /// readiness of any of them revokes when it stops, and `gate` holds back
    /// every issue for a while after one timed out.
    pub fn for_runner(gate: Gate) -> Self {
        let issuing = Issuing::through(gate);
        Self {
            last_snapshot: new_shared_snapshot(),
            lease: Some(Arc::new(ReadTokenLease::for_readiness(issuing.clone()))),
            issuing,
            elsewhere: Elsewhere::default(),
        }
    }

    /// Its adapters reach a session on the linked computer `places` says it
    /// is on, over sign-ins they share.
    pub fn with_places(mut self, places: Arc<dyn SessionPlaces>) -> Self {
        self.elsewhere = Elsewhere::recorded_by(places);
        self
    }

    fn leased(&self, env: &Env, lease: Arc<ReadTokenLease>) -> Arc<dyn RuntimeAdapter> {
        let adapter = T3::leased(
            env.clone(),
            self.issuing.clone(),
            lease,
            Arc::clone(&self.last_snapshot),
        );
        Arc::new(adapter.reaching(self.elsewhere.clone()))
    }
}

impl RuntimeFactory for T3Factory {
    fn runtime_name(&self) -> &'static str {
        T3_DECLARATION.name
    }

    fn create(&self, env: &Env) -> Arc<dyn RuntimeAdapter> {
        match &self.lease {
            Some(lease) => self.leased(env, Arc::clone(lease)),
            None => {
                let adapter =
                    T3::with_env_and_snapshot(env.clone(), Arc::clone(&self.last_snapshot));
                Arc::new(adapter.reaching(self.elsewhere.clone()))
            }
        }
    }

    fn create_long_lived(&self, env: &Env) -> Arc<dyn RuntimeAdapter> {
        self.leased(env, Arc::new(ReadTokenLease::new(self.issuing.clone())))
    }
}
