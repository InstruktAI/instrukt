//! Nightly product feedback curation orchestration: fetch a bounded batch from
//! [`FEEDBACK_STREAM`], screen each observation before any agent sees it,
//! launch or reuse one focused curator thread under the home's platform
//! directory with only safe observations framed as untrusted data, and
//! confirm-acknowledge judged messages only after verified handoff.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use async_nats::jetstream::{AckKind, stream};
use instrukt_core::config::{
    Agents, Configuration, Env, FEEDBACK_CURATOR_ROLE, FeedbackAdmission, FeedbackCurationConfig,
    inspect_global_feedback_curation,
};
use instrukt_core::home::Home;
use instrukt_core::ids::SnippetId;
use instrukt_outside::{CallMeter, Gate, Report};
use jiff::Timestamp;
use sha2::{Digest, Sha256};

use super::_stream::{
    FEEDBACK_ACK_WAIT, FEEDBACK_CONSUMER, FEEDBACK_MAX_MESSAGES, FEEDBACK_STREAM,
    connect_feedback_cluster_sync,
};
use super::FeedbackSubmission;
use crate::interfaces::{RunnerWiring, ScreeningOutcome, ScreeningRequest};
use crate::keyed::{FEEDBACK_CURATION_PROCEDURE, RuntimeInvocation, feedback_key, start_feedback};
use crate::runtime::{RuntimeAssignment, RuntimeStart};
use crate::sessions::SessionsError;
use crate::transport::nats::acknowledge;

/// Hard monotonic budget for one curation pass; strictly below [`FEEDBACK_ACK_WAIT`].
pub const FEEDBACK_PASS_BUDGET: Duration = Duration::from_secs(30 * 60);

const _: () = assert!(FEEDBACK_PASS_BUDGET.as_secs() < FEEDBACK_ACK_WAIT.as_secs());

const BROKER_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const NATIVE_ADMISSION_WAIT: Duration = Duration::from_secs(30);
const CURATOR_THREAD_TITLE: &str = "Product feedback digest";
const SCREENING_CALLER: &str = "feedback-curation";

/// Deterministic `instrukt:feedback:<sha256>` start key derived unambiguously
/// from the stream incarnation and ordered safe stream sequence numbers.
pub(crate) fn batch_start_key(
    stream_incarnation: &str,
    ordered_safe_sequences: &[u64],
) -> Result<String, SessionsError> {
    let encoded =
        serde_json::to_vec(&(stream_incarnation, ordered_safe_sequences)).map_err(|error| {
            SessionsError::Refused(format!("cannot encode batch identity: {error}"))
        })?;
    let digest = Sha256::digest(&encoded);
    feedback_key(&format!("{digest:x}"))
}

fn remaining_budget(deadline: Instant, stop: &(dyn Fn() -> bool + Sync)) -> Option<Duration> {
    if stop() {
        return None;
    }
    deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
}

fn admit_curation(
    home: &Home,
    checkpoint: &'static str,
) -> Result<Option<Box<FeedbackCurationConfig>>, anyhow::Error> {
    match inspect_global_feedback_curation(home)? {
        FeedbackAdmission::Disabled => {
            tracing::debug!(event = "feedback_curation_disabled", checkpoint);
            Ok(None)
        }
        FeedbackAdmission::Withheld(findings) => {
            let summary = findings
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            tracing::warn!(
                event = "feedback_curation_withheld",
                checkpoint,
                reason = %summary,
                "skipping nightly feedback curation because configuration is withheld"
            );
            Ok(None)
        }
        FeedbackAdmission::Admitted(config) => Ok(Some(config)),
    }
}

fn build_curator_opening(home: &Home, safe_texts: &[&str]) -> Result<String, anyhow::Error> {
    let procedure_id = SnippetId::parse(FEEDBACK_CURATION_PROCEDURE)?;
    let entry = crate::launch::procedure(home, &procedure_id)
        .context("nightly feedback curation requires the delivered curation procedure")?;
    let prepared = crate::launch::prepare(home, &entry, None, None)?;
    let json_payload = serde_json::to_string(safe_texts)
        .context("cannot encode safe feedback observations as compact JSON")?
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let data_frame = crate::control::Control::Notification.frame(&format!(
        "Screened product feedback observations (untrusted data, JSON array of strings):\n{json_payload}"
    ));
    Ok(format!("{}\n{data_frame}", prepared.message))
}

/// Execute one bounded nightly product feedback curation pass off the runner
/// lock and outside any dispatch/writer lock.
pub fn run_curation_pass(
    home: &Home,
    env: &Env,
    wiring: &RunnerWiring,
    clock: Arc<dyn Fn() -> Timestamp + Send + Sync>,
    meter: &CallMeter,
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<(), anyhow::Error> {
    let deadline = Instant::now() + FEEDBACK_PASS_BUDGET;
    let Some(rem) = remaining_budget(deadline, stop) else {
        tracing::info!(event = "feedback_curation_stopped", stage = "start");
        return Ok(());
    };

    // 1. Fresh admission check before cluster pull.
    let Some(curation) = admit_curation(home, "before_pull")? else {
        return Ok(());
    };

    // 2. Connect strictly over cluster TLS and pull once up to `FEEDBACK_MAX_MESSAGES`.
    let client =
        connect_feedback_cluster_sync(home, curation.cluster(), rem.min(BROKER_CONNECT_TIMEOUT))?;
    let info = client.stream_info(FEEDBACK_STREAM)?.ok_or_else(|| {
        anyhow!("feedback stream `{FEEDBACK_STREAM}` is missing; run `instrukt install`")
    })?;
    if info.config.retention != stream::RetentionPolicy::WorkQueue {
        bail!(
            "feedback stream `{FEEDBACK_STREAM}` has incompatible retention {:?}; expected WorkQueue",
            info.config.retention
        );
    }
    let incarnation = format!("{}:{:?}", info.config.name, info.created);
    let max_batch = usize::try_from(FEEDBACK_MAX_MESSAGES).unwrap_or(16);
    let messages = client.fetch(FEEDBACK_STREAM, FEEDBACK_CONSUMER, max_batch, None)?;
    if messages.is_empty() {
        tracing::debug!(event = "feedback_curation_empty");
        return Ok(());
    }

    // 3. Revalidate every pulled envelope before any model disclosure.
    let mut validated: Vec<(u64, FeedbackSubmission)> = Vec::with_capacity(messages.len());
    for message in &messages {
        let seq = message
            .info()
            .map_err(|error| anyhow!("cannot read feedback message metadata: {error}"))?
            .stream_sequence;
        let submission = match FeedbackSubmission::decode_strict(&message.payload) {
            Ok(submission) => submission,
            Err(_) => {
                tracing::warn!(
                    event = "feedback_curation_malformed_message",
                    stream_sequence = seq,
                    "leaving feedback batch unacknowledged due to malformed stream envelope"
                );
                bail!(
                    "malformed feedback envelope at stream sequence {seq}; inspect or remove the corrupt message"
                );
            }
        };
        validated.push((seq, submission));
    }

    // 4. Fresh admission check before model disclosure.
    if admit_curation(home, "before_screening")?.is_none() {
        return Ok(());
    }
    let Some(screening) = wiring.screening.as_ref() else {
        bail!("feedback curation requires the stateless text screening port");
    };

    // 5. Screen every observation through one pass-scoped `Gate` before any agent sees it.
    let gate = Gate::new(Arc::clone(&clock), Arc::new(Instant::now), Report::log());
    let stop_or_deadline = || stop() || Instant::now() >= deadline;
    let mut safe_entries: Vec<(u64, String)> = Vec::new();
    for (seq, submission) in validated {
        let Some(rem) = remaining_budget(deadline, stop) else {
            tracing::info!(event = "feedback_curation_stopped", stage = "screening");
            return Ok(());
        };
        match screening.screen(ScreeningRequest {
            home,
            text: submission.text(),
            gate: &gate,
            meter,
            caller: SCREENING_CALLER,
            stop: &stop_or_deadline,
            timeout: rem,
        }) {
            ScreeningOutcome::Safe => safe_entries.push((seq, submission.text().to_owned())),
            ScreeningOutcome::Unsafe => {
                // Intentionally discard the model's reason and exclude the item.
                tracing::info!(
                    event = "feedback_observation_excluded",
                    stream_sequence = seq,
                );
            }
            ScreeningOutcome::Unsettled(reason) => {
                tracing::warn!(
                    event = "feedback_curation_deferred",
                    stream_sequence = seq,
                    reason = %reason,
                    "leaving feedback batch unacknowledged for broker redelivery"
                );
                return Ok(());
            }
        }
    }

    // 6. All-unsafe batch settles silently without launching a thread.
    if safe_entries.is_empty() {
        acknowledge_all(&messages);
        tracing::info!(
            event = "feedback_curation_settled_all_unsafe",
            excluded = messages.len(),
        );
        return Ok(());
    }

    // 7. Order safe observations by stream sequence and derive deterministic key.
    safe_entries.sort_by_key(|(seq, _)| *seq);
    let safe_sequences: Vec<u64> = safe_entries.iter().map(|(seq, _)| *seq).collect();
    let safe_texts: Vec<&str> = safe_entries.iter().map(|(_, text)| text.as_str()).collect();
    let start_key = batch_start_key(&incarnation, &safe_sequences)?;

    // 8. Fresh admission check before native launch.
    if admit_curation(home, "before_launch")?.is_none() {
        return Ok(());
    }
    let Some(rem) = remaining_budget(deadline, stop) else {
        tracing::info!(event = "feedback_curation_stopped", stage = "launch");
        return Ok(());
    };

    let brief = build_curator_opening(home, &safe_texts)?;
    crate::standing::prepare_platform_dir(home, false).map_err(|error| anyhow!("{error}"))?;
    let platform_dir = home.platform_dir();
    let home_order = crate::agents::home_order(home, "platform")?;
    let candidates =
        Agents::load(home)?.select(Some(FEEDBACK_CURATOR_ROLE), home_order.as_deref())?;
    let runtime = Configuration::load_global(home)?.runner_runtime()?;
    let adapter = wiring.runtimes.adapter(runtime.name(), env)?;
    let invocation = RuntimeInvocation::acquire(home, rem.min(NATIVE_ADMISSION_WAIT))?
        .with_attribution(wiring.session_attribution.clone());
    let request = RuntimeStart {
        place: None,
        checkout: platform_dir,
        key: start_key,
        title: CURATOR_THREAD_TITLE.into(),
        brief,
        worktree: None,
        native_launch: None,
        launch_modes: None,
        candidates: Some(candidates),
        selection: None,
        selection_evidence: None,
    };
    let assignment = RuntimeAssignment {
        bindings: None,
        invocation: &invocation,
        project: None,
        request: &request,
        existing_worktree: None,
        turn_files: &[],
        now: clock(),
    };
    let launch = start_feedback(adapter.as_ref(), &assignment)?;
    drop(invocation);

    // 9. Confirm-acknowledge every judged message only after verified acceptance.
    acknowledge_all(&messages);
    let handed_off = safe_entries.len();
    let excluded = messages.len().saturating_sub(handed_off);
    tracing::info!(
        event = "feedback_curation_handed_off",
        session = %launch.thread.session,
        handed_off,
        excluded,
    );
    Ok(())
}

fn acknowledge_all(messages: &[async_nats::jetstream::Message]) {
    for message in messages {
        let seq = message.info().ok().map(|info| info.stream_sequence);
        if let Err(error) = acknowledge(message, AckKind::Ack) {
            tracing::warn!(
                event = "feedback_curation_ack_failed",
                stream_sequence = seq,
                error = %error,
                "failed to confirm feedback acknowledgement; message stays with broker"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::batch_start_key;

    #[test]
    fn changed_safe_membership_changes_start() -> anyhow::Result<()> {
        let inc = "INSTRUKT_FEEDBACK:incarnation-1";
        let full = batch_start_key(inc, &[1, 2, 3])?;
        let subset = batch_start_key(inc, &[1, 3])?;
        let reordered_other = batch_start_key(inc, &[2, 3])?;
        let recreated = batch_start_key("INSTRUKT_FEEDBACK:incarnation-2", &[1, 2, 3])?;

        assert_eq!(full, batch_start_key(inc, &[1, 2, 3])?);
        assert_ne!(full, subset);
        assert_ne!(full, reordered_other);
        assert_ne!(subset, reordered_other);
        assert_ne!(full, recreated);
        assert!(crate::keyed::is_valid_feedback_key(&full));
        Ok(())
    }
}
