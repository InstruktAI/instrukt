//! Construction of one-shot and long-lived concrete adapters sharing
//! instance-scoped readiness snapshot state.
use std::sync::Arc;

use instrukt_core::config::Env;
use instrukt_runtime::{RuntimeAdapter, RuntimeFactory};

use crate::_t3_readiness::{SharedSnapshot, new_shared_snapshot};
use crate::{T3, T3_DECLARATION};

/// Factory constructing one-shot or long-lived T3 adapters that share one
/// instance-scoped last-observed readiness snapshot.
pub struct T3Factory {
    last_snapshot: SharedSnapshot,
}

impl Default for T3Factory {
    fn default() -> Self {
        Self::new()
    }
}

impl T3Factory {
    pub fn new() -> Self {
        Self {
            last_snapshot: new_shared_snapshot(),
        }
    }
}

impl RuntimeFactory for T3Factory {
    fn runtime_name(&self) -> &'static str {
        T3_DECLARATION.name
    }

    fn create(&self, env: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::new(T3::with_env_and_snapshot(
            env.clone(),
            Arc::clone(&self.last_snapshot),
        ))
    }

    fn create_long_lived(&self, env: &Env) -> Arc<dyn RuntimeAdapter> {
        Arc::new(T3::long_lived_with_snapshot(
            env.clone(),
            Arc::clone(&self.last_snapshot),
        ))
    }
}
