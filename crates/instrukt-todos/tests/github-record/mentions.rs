//! Which comments on GitHub the record hands over, with what context, and
//! what is answered instead.

use std::collections::BTreeMap;

use instrukt_runner::interfaces::{
    ConfirmedMentionHandover, GitHubContextEntry, HandoverDisposition, MentionStanding,
    PendingGitHubMention, Reflection as _, ReflectionScope, RefreshedMention, TodoKind::Change,
};
use instrukt_test_support::github::PullSeed;
use instrukt_test_support::repo;
use instrukt_test_support::screening::{ScreeningStub, Verdict};
use instrukt_todos::evidence::ApprovalGate;
use instrukt_todos::work::{GitHubCommentStampRequest, GitHubDecisionKind};

use crate::computer::{Computer, EVERY_TYPE, REPOSITORY, slug};

/// The todo `mentioned` on GitHub, alice who owns the repository, and an
/// outsider; outside text is judged by the stand-in.
struct Thread {
    computer: Computer,
    screening: ScreeningStub,
}

impl Thread {
    fn new(verdict: Verdict) -> Self {
        let computer = Computer::new(EVERY_TYPE);
        let screening = ScreeningStub::start(verdict).unwrap();
        screening
            .configure(computer.home().root(), &["primary", "fallback"])
            .unwrap();
        for (person, role) in [("alice", "admin"), ("outsider", "none")] {
            computer
                .github()
                .set_collaborator_permission(REPOSITORY, person, role)
                .unwrap();
        }
        computer.create("mentioned", Change, "Discuss me.");
        computer.sweep();
        Self {
            computer,
            screening,
        }
    }

    fn says(&self, person: &str, on: u64, text: &str) -> u64 {
        self.computer
            .github()
            .seed_comment(REPOSITORY, on, person, "NONE", text)
            .unwrap()
    }

    /// What the next sweep hands over while an orchestrator can answer.
    fn handed_over(&self) -> Vec<PendingGitHubMention> {
        hand_over(
            &self.computer,
            &[("mentioned", MentionStanding::OrchestratorAvailable)],
        )
    }

    /// The linked pull request of the todo.
    fn pull(&self) -> u64 {
        let github = self.computer.github();
        github
            .set_branch(REPOSITORY, "mentioned/work", &"a".repeat(40))
            .unwrap();
        let pull = github
            .seed_pull(
                REPOSITORY,
                PullSeed {
                    title: "mentioned".into(),
                    head: "mentioned/work".into(),
                    base: "main".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        self.computer.link_pull("mentioned", pull);
        pull
    }

    /// What instrukt's project App wrote on `number`.
    fn replies(&self, number: u64) -> Vec<String> {
        replies(&self.computer, number)
    }
}

fn hand_over(
    computer: &Computer,
    standing: &[(&str, MentionStanding)],
) -> Vec<PendingGitHubMention> {
    computer.pass_time();
    let work = computer.work();
    let mut pass = work.begin_pass(computer.project()).unwrap();
    let standing: BTreeMap<_, _> = standing
        .iter()
        .map(|(name, standing)| (slug(name), standing.clone()))
        .collect();
    let mentions = pass
        .pull_inbound(&standing, &ReflectionScope::Sweep)
        .unwrap()
        .mentions;
    // The runner confirms what it retained for the session.
    let confirmed: Vec<_> = mentions
        .iter()
        .map(|mention| ConfirmedMentionHandover {
            todo_id: mention.todo_id.clone(),
            comment_key: mention.comment_key.clone(),
            target_number: mention.target_number,
            thread_key: mention.thread_key.clone(),
            comment_created_at: mention.comment_created_at.clone(),
            effective_at: mention.effective_at.clone(),
            surface_kind: mention.surface_kind.clone(),
            disposition: HandoverDisposition::Enqueued,
        })
        .collect();
    pass.confirm_mention_handovers(&confirmed).unwrap();
    pass.sync_reflection().unwrap();
    mentions
}

fn replies(computer: &Computer, number: u64) -> Vec<String> {
    computer
        .github()
        .comments(REPOSITORY, number)
        .unwrap()
        .into_iter()
        .filter(|comment| comment["user"]["login"] == "instruktai[bot]")
        .map(|comment| comment["body"].as_str().unwrap().to_owned())
        .collect()
}

/// `mentions` as their session reads them: each text, then its context.
fn read(mentions: &[PendingGitHubMention]) -> String {
    mentions
        .iter()
        .map(|mention| {
            let mut text = format!(
                "{} by {}: {}\n",
                mention.surface_kind, mention.author_login, mention.stripped_body
            );
            for entry in mention.context.iter().flat_map(|context| &context.entries) {
                text += &match entry {
                    GitHubContextEntry::Comment {
                        speaker,
                        is_instrukt,
                        body,
                        ..
                    } => {
                        let own = if *is_instrukt { " (instrukt)" } else { "" };
                        format!("  {speaker}{own}: {body}\n")
                    }
                    GitHubContextEntry::Withheld { author_login, .. } => {
                        format!("  withheld from {author_login}\n")
                    }
                };
            }
            text
        })
        .collect()
}

#[test]
fn a_comment_edited_to_address_the_agent_is_read_beside_an_unchanged_issue() {
    let thread = Thread::new(Verdict::Benign);
    let issue = thread.computer.number("mentioned");
    let comment = thread.says("alice", issue, "A note.");
    assert_eq!(thread.handed_over(), vec![]);
    // The issue itself answers `304` from now on.
    assert_eq!(thread.handed_over(), vec![]);
    thread
        .computer
        .github()
        .edit_comment(REPOSITORY, comment, "@instruktai-author a question.")
        .unwrap();
    insta::assert_snapshot!(read(&thread.handed_over()), @"issue_comments by alice: @instruktai-author a question.");
}

#[test]
fn a_review_is_handed_over_with_what_was_written_before_it() {
    let thread = Thread::new(Verdict::Benign);
    let pull = thread.pull();
    let github = thread.computer.github();
    thread.says("alice", pull, "Before the review.");
    let earlier = github
        .seed_review(REPOSITORY, pull, "alice", "COMMENTED", "An earlier review.")
        .unwrap();
    github
        .seed_review(
            REPOSITORY,
            pull,
            "alice",
            "COMMENTED",
            "@instruktai-author a review.",
        )
        .unwrap();
    thread.says("alice", pull, "After the review.");
    github
        .seed_pull_comment(
            REPOSITORY,
            pull,
            "alice",
            "src/lib.rs",
            "@instruktai-author a line.",
            None,
        )
        .unwrap();
    insta::assert_snapshot!("review-and-inline-mentions", read(&thread.handed_over()));

    // GitHub keeps the submission time of an edited review.
    github
        .edit_review(
            REPOSITORY,
            pull,
            earlier,
            Some("alice"),
            "@instruktai-author an edited review.",
        )
        .unwrap();
    insta::assert_snapshot!("edited-review-mention", read(&thread.handed_over()));
}

#[test]
fn own_apps_and_collaborators_need_no_screening() {
    let thread = Thread::new(Verdict::Unavailable);
    let issue = thread.computer.number("mentioned");
    for app in ["instruktai", "instruktai-author", "instruktai-reviewer"] {
        thread.says(&format!("{app}[bot]"), issue, "Written by an own App.");
    }
    thread.says("alice", issue, "Written by a collaborator.");
    thread.says("alice", issue, "@instruktai-author all of it?");
    insta::assert_snapshot!("own-apps-in-context", read(&thread.handed_over()));
    assert_eq!(thread.screening.calls(), 0);
}

#[test]
fn mixed_exhaustion_screening_defect_holds_mention_closed_without_public_escalation() {
    let thread = Thread::new(Verdict::Misconfigured);
    let issue = thread.computer.number("mentioned");
    thread.says("outsider", issue, "Needs screening.");
    thread.says("alice", issue, "@instruktai-author see above.");
    assert_eq!(thread.handed_over(), vec![]);
    assert_eq!(thread.replies(issue), Vec::<String>::new());
    assert_eq!(thread.screening.calls(), 2, "both endpoints were asked");

    thread.screening.answer(Verdict::Benign);
    assert_eq!(thread.handed_over().len(), 1);
}

#[test]
fn held_grouped_and_finalized_work_is_answered_from_its_state() {
    let computer = Computer::new(EVERY_TYPE);
    computer
        .github()
        .set_collaborator_permission(REPOSITORY, "alice", "admin")
        .unwrap();
    for name in ["held", "group", "finalized"] {
        computer.create(name, Change, "Work.");
    }
    computer.hold("held");
    computer.sweep();
    for child in ["first-child", "second-child"] {
        computer.file(child, Change, "A child.", Some("group"), &[]);
        computer.round();
    }
    let mentioned = ["held", "group", "finalized"];
    for name in mentioned {
        computer
            .github()
            .seed_comment(
                REPOSITORY,
                computer.number(name),
                "alice",
                "OWNER",
                "@instruktai-author anyone?",
            )
            .unwrap();
    }
    let handed_over = hand_over(
        &computer,
        &[
            // A live orchestrator changes nothing about a hold.
            ("held", MentionStanding::OrchestratorAvailable),
            ("finalized", MentionStanding::Finalized),
        ],
    );
    assert_eq!(handed_over, vec![]);
    let said: Vec<String> = mentioned
        .iter()
        .map(|name| replies(&computer, computer.number(name)).join("\n---\n"))
        .collect();
    insta::assert_snapshot!("replies-by-state", said.join("\n"));
}

#[test]
fn a_mention_answered_from_the_state_stays_in_the_next_ones_context() {
    let thread = Thread::new(Verdict::Benign);
    let issue = thread.computer.number("mentioned");
    thread.says("alice", issue, "@instruktai-author too early.");
    let unstarted = [("mentioned", MentionStanding::NotStartedYet { kind: Change })];
    assert_eq!(hand_over(&thread.computer, &unstarted), vec![]);
    assert_eq!(thread.replies(issue).len(), 1);
    thread.says("alice", issue, "@instruktai-author and now?");
    insta::assert_snapshot!("context-after-a-reply", read(&thread.handed_over()));
}

/// Nothing but the remote its default branch tracks names the repository.
fn forget_the_setting(computer: &Computer) {
    let remote = format!("https://127.0.0.1/{REPOSITORY}.git");
    for args in [
        ["remote", "add", "origin", &remote],
        ["config", "--add", "branch.main.remote", "origin"],
    ] {
        repo::git(&computer.project().root, args).unwrap();
    }
    computer.configure("github: {repository: fixture/project}\n", "");
}

#[test]
fn a_project_without_the_repository_setting_answers_and_refreshes_its_mentions() {
    let thread = Thread::new(Verdict::Benign);
    let computer = &thread.computer;
    let issue = computer.number("mentioned");
    let comment = thread.says("alice", issue, "@instruktai-author please look.");
    let key = format!("issue-comment:{comment}");
    let id = computer.show("mentioned").record.id;
    forget_the_setting(computer);

    let work = computer.work();
    let refreshed = work
        .refresh_mention(computer.project(), id.as_str(), &key, computer.now())
        .unwrap();
    assert!(
        matches!(refreshed, RefreshedMention::Admitted { .. }),
        "{refreshed:?}"
    );
    // Both get as far as asking who calls, which is nobody here.
    let name = slug("mentioned");
    let reply = work
        .reply_to_github_comment(computer.project(), &name, &key, "I am on it.")
        .map(|_| ())
        .unwrap_err();
    insta::assert_snapshot!(reply, @"`instrukt todo reply` requires an active bound `todo-owner` session");
    let request = GitHubCommentStampRequest {
        kind: GitHubDecisionKind::Approve(ApprovalGate::Prd),
        comment_key: key,
        digest_prefix: None,
        comment_digest_prefix: None,
    };
    let stamp = work
        .stamp_from_github_comment(computer.project(), &name, &request)
        .map(|_| ())
        .unwrap_err();
    insta::assert_snapshot!(stamp, @"`--github-comment` requires an active `todo-owner` session handling a GitHub mention for this todo");
}
