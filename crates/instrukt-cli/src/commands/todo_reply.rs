//! `instrukt todo reply <slug> --comment <comment-key> --body <text>`:
//! orchestrator-only GitHub reply door posting as the configured author App
//! (`Operation::Author`) to a live-verified comment or review thread on `<slug>`.

use std::process::ExitCode;

use instrukt_core::ids::TodoSlug;
use instrukt_runner::interfaces::ProjectRef;
use instrukt_todos::work::Work;

use crate::context::Ctx;

#[derive(Debug, clap::Args)]
pub(crate) struct ReplyArgs {
    /// The todo's slug.
    pub slug: TodoSlug,
    /// The comment key being replied to (`issue-comment:<id>`,
    /// `pr-review:<id>`, or `pr-review-comment:<id>`).
    #[arg(long, value_name = "COMMENT_KEY")]
    pub comment: String,
    /// The reply body posted on GitHub.
    #[arg(long, value_name = "TEXT")]
    pub body: String,
}

pub(crate) fn run(
    work: &Work,
    project: &ProjectRef,
    args: ReplyArgs,
    ctx: &mut Ctx,
) -> anyhow::Result<ExitCode> {
    let outcome = work.reply_to_github_comment(project, &args.slug, &args.comment, &args.body)?;
    ctx.out.line(&format!(
        "replied on GitHub: {} (id {})",
        outcome.comment_url, outcome.comment_id
    ))?;
    Ok(ExitCode::SUCCESS)
}
