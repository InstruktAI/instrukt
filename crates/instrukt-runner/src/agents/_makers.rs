//! Work is checked by another provider than the one that made it, when one
//! is available (`agent-selection`, "Order for a role that checks work"):
//! the sessions that made the work, read as the vendors of the models they
//! run on, move those vendors' candidates to the end of the order.
use std::collections::BTreeSet;
use std::path::Path;

use instrukt_core::config::{AgentSelection, Agents, Configuration, Env, ModelVendor};
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, SessionRef};

use crate::runtime::{RuntimeAdapter, RuntimeRegistry};
use crate::sessions::SessionsError;

/// The selection an agent starts `role` on through its runtime's own
/// delegation, for work made by `makers`.
pub fn select_native(
    home: &Home,
    config: &Configuration,
    env: &Env,
    runtimes: &RuntimeRegistry,
    role: &str,
    makers: &[SessionRef],
    now: jiff::Timestamp,
) -> Result<AgentSelection, SessionsError> {
    let agents = config.agents()?;
    let adapter = runtimes.adapter(config.runner_runtime()?.name(), env)?;
    let candidates = makers_last(
        &agents,
        role,
        agents.select(Some(role), None)?,
        adapter.as_ref(),
        makers,
    );
    let selected = super::select(
        home,
        &candidates,
        adapter.last_snapshot().as_ref().map(|s| &s.snapshot),
        now,
    )?;
    Ok(adapter.native_selection(&selected))
}

/// `candidates` in the order `role` takes them for work made by `makers`.
/// Only a role that checks work has its order changed, and no candidate is
/// ever left out.
pub(crate) fn makers_last(
    agents: &Agents,
    role: &str,
    candidates: Vec<AgentSelection>,
    adapter: &dyn RuntimeAdapter,
    makers: &[SessionRef],
) -> Vec<AgentSelection> {
    if !agents.checks_work(role) {
        return candidates;
    }
    let vendors: BTreeSet<ModelVendor> = makers
        .iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|maker| vendor(agents, adapter, maker))
        .collect();
    vendors_last(candidates, &vendors)
}

fn vendors_last(
    candidates: Vec<AgentSelection>,
    vendors: &BTreeSet<ModelVendor>,
) -> Vec<AgentSelection> {
    let (makers, mut order): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| vendors.contains(&candidate.vendor()));
    order.extend(makers);
    order
}

/// The vendor of the model `maker` runs on. A maker nobody can read says
/// nothing about the order, so that is noted and never an error.
fn vendor(
    agents: &Agents,
    adapter: &dyn RuntimeAdapter,
    maker: &SessionRef,
) -> Option<ModelVendor> {
    let found = if maker.runtime.as_str() == adapter.runtime_name() {
        adapter
            .read_state(maker)
            .map(|thread| {
                agents.reported_vendor(thread.provider.as_deref(), thread.model.as_deref())
            })
            .map_err(|error| error.to_string())
    } else {
        Err("the session belongs to another runtime".to_owned())
    };
    match found {
        Ok(Some(vendor)) => Some(vendor),
        Ok(None) => {
            tracing::warn!(event="work_maker_unknown", session=%maker, reason="the runtime names no known model or provider");
            None
        }
        Err(reason) => {
            tracing::warn!(event="work_maker_unknown", session=%maker, reason=%reason);
            None
        }
    }
}

/// The sessions the commits after `base` up to `head` name as their
/// authors; none when the repository cannot answer.
pub(crate) fn commit_makers(root: &Path, base: &CommitSha, head: &CommitSha) -> Vec<SessionRef> {
    match instrukt_core::git::commit_sessions(root, &[&format!("{base}..{head}")]) {
        Ok(commits) => commits
            .into_iter()
            .flat_map(|(_, sessions)| sessions)
            .filter_map(|session| SessionRef::parse(&session).ok())
            .collect(),
        Err(error) => {
            tracing::warn!(event="work_makers_unread", %base, %head, %error);
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The profiles of the shipped `build-reviewer` once `makers`, each
    /// named by its model, have moved to the end.
    fn order(makers: &[&str]) -> Vec<String> {
        let agents = Agents::parse(
            "schema_version: 5\nroles:\n  build-reviewer:\n    candidates:\n      - {profile: kiro, model: claude-opus-5.5}\n      - {profile: antigravity, model: gemini-4-neon}\n      - {profile: claude, model: claude-opus-5-6}\n      - {profile: codex, model: gpt-6.3-astra}\n",
        )
        .unwrap();
        let vendors = makers
            .iter()
            .filter_map(|model| agents.reported_vendor(None, Some(model)))
            .collect();
        vendors_last(
            agents.select(Some("build-reviewer"), None).unwrap(),
            &vendors,
        )
        .into_iter()
        .map(|candidate| candidate.profile.to_string())
        .collect()
    }

    #[test]
    fn every_makers_vendor_goes_last_and_both_groups_keep_their_order() {
        insta::assert_debug_snapshot!((
            order(&["claude-opus-5-5"]),
            order(&["claude-opus-5-5", "gemini-4-neon"]),
        ));
    }

    #[test]
    fn the_configured_order_stands_when_no_maker_or_every_vendor_is_a_maker() {
        let configured = order(&[]);
        assert_eq!(
            order(&["claude-opus-5-6", "gemini-4-neon", "gpt-6.3-astra"]),
            configured
        );
    }
}
