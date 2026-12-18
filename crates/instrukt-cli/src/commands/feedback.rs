//! One-way plain-text product feedback submission (`instrukt feedback --text <text>`)
//! (`project/instrukt/spec/feature/runner/product-feedback`).

use std::process::ExitCode;

use anyhow::Context as _;
use clap::Args;
use instrukt_core::config::{FeedbackAdmission, inspect_global_feedback_sender};
use instrukt_runner::feedback::{FeedbackSubmission, MAX_FEEDBACK_TEXT_BYTES, submit_async};
use tokio::signal::unix::{SignalKind, signal};

use crate::context::Ctx;

/// Send one generalized, plain-text product feedback observation to the
/// machine's globally configured collector (`feedback.destination`).
///
/// Submissions are one-way HTTPS POSTs carrying only `{"text": ...}` (bounded
/// by `MAX_FEEDBACK_TEXT_BYTES`) with no company, installation, computer, or
/// session identifiers. Defaults to `off` (zero outbound traffic); configure
/// globally via `instrukt config patch --global`.
#[derive(Debug, Args)]
pub struct FeedbackArgs {
    /// Generalized plain-text observation to submit (non-blank).
    #[arg(long, value_name = "TEXT")]
    pub text: String,
}

enum Execution {
    Completed(Result<(), instrukt_runner::feedback::FeedbackSendError>),
    Signaled(i32),
}

pub fn run(args: FeedbackArgs, ctx: &mut Ctx) -> anyhow::Result<ExitCode> {
    let submission = FeedbackSubmission::new(&args.text).map_err(|error| {
        anyhow::anyhow!("{error} (limit: {MAX_FEEDBACK_TEXT_BYTES} UTF-8 bytes)")
    })?;

    let config = match inspect_global_feedback_sender(&ctx.home)? {
        FeedbackAdmission::Disabled => {
            anyhow::bail!(
                "product feedback submission is off by default; opt in globally with `instrukt config patch --global --revision <rev> --yaml 'feedback: {{destination: upstream}}'` (or set a custom HTTPS URL), or contribute directly at https://github.com/InstruktAI/instrukt/issues"
            );
        }
        FeedbackAdmission::Withheld(findings) => {
            let summary = findings
                .iter()
                .map(|f| format!("{}: {}", f.key, f.message))
                .collect::<Vec<_>>()
                .join("; ");
            anyhow::bail!(
                "product feedback configuration is withheld ({summary}); run `instrukt config validate --global`"
            );
        }
        FeedbackAdmission::Admitted(config) => config,
    };

    let execution = instrukt_outside::runtime::block_on(async {
        let mut sigint = signal(SignalKind::interrupt())
            .context("cannot install SIGINT handler for `instrukt feedback`")?;
        let mut sigterm = signal(SignalKind::terminate())
            .context("cannot install SIGTERM handler for `instrukt feedback`")?;

        let send = submit_async(&config, &submission, &ctx.meter);
        tokio::pin!(send);

        tokio::select! {
            result = &mut send => Ok::<_, anyhow::Error>(Execution::Completed(result)),
            _ = sigint.recv() => Ok(Execution::Signaled(signal_hook::consts::SIGINT)),
            _ = sigterm.recv() => Ok(Execution::Signaled(signal_hook::consts::SIGTERM)),
        }
    })
    .map_err(|error| anyhow::anyhow!("async runtime unavailable: {error}"))??;

    match execution {
        Execution::Signaled(sig) => {
            eprintln!(
                "instrukt: feedback submission interrupted before response; outcome is unknown — do not assume it was rejected before resending"
            );
            if let Err(error) = signal_hook::low_level::emulate_default_handler(sig) {
                tracing::warn!(
                    event = "feedback_signal_default_handler_failed",
                    signal = sig,
                    %error,
                );
            }
            let fallback = u8::try_from(128 + sig).unwrap_or(1);
            Ok(ExitCode::from(fallback))
        }
        Execution::Completed(Ok(())) => {
            ctx.out.line("feedback submitted")?;
            Ok(ExitCode::SUCCESS)
        }
        Execution::Completed(Err(error)) => Err(anyhow::Error::new(error)),
    }
}
