//! The runtime adapters this binary is built with: each runtime's declaration,
//! installed into configuration before anything reads it, and the shared
//! `RuntimeRegistry` factory that resolves configured runtimes to concrete
//! adapters. Only `instrukt-cli` links concrete runtime adapter crates.
use std::sync::Arc;

use instrukt_core::config::{Env, RuntimeDeclaration};
use instrukt_runner::keyed::RecordedPlaces;
use instrukt_runtime::{RuntimeAdapter, RuntimeError, RuntimeFactory, RuntimeRegistry};
use instrukt_runtime_t3::{T3_DECLARATION, T3Factory};

use crate::clock::Clock;

/// Every compiled runtime declaration of this build.
pub static DECLARATIONS: [&RuntimeDeclaration; 1] = [&T3_DECLARATION];

fn t3(factory: T3Factory) -> Arc<dyn RuntimeFactory> {
    Arc::new(factory.with_places(Arc::new(RecordedPlaces)))
}

/// Build the `RuntimeRegistry` holding every compiled runtime factory.
pub fn registry() -> RuntimeRegistry {
    RuntimeRegistry::new().with(t3(T3Factory::new()))
}

/// The registry of a runner process, whose adapters share what they keep of a
/// runtime between calls.
pub fn runner_registry(clock: &Clock) -> RuntimeRegistry {
    let gate = instrukt_outside::Gate::new(
        clock.shared(),
        Arc::new(std::time::Instant::now),
        instrukt_outside::Report::log(),
    );
    RuntimeRegistry::new().with(t3(T3Factory::for_runner(gate)))
}

/// Construct a one-shot adapter for `runtime_name` under `env`.
pub fn adapter(runtime_name: &str, env: &Env) -> Result<Arc<dyn RuntimeAdapter>, RuntimeError> {
    registry().adapter(runtime_name, env)
}
