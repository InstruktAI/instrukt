use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::{CommitSha, ProjectSlug};
use instrukt_runner::interfaces::ProposalSource;
use instrukt_runner::mcp::Speaker;

use crate::conversations::SpeakerError;

use super::{
    Admission, ChangedPath, Holding, Recorded, SpeakerDecision, admission, admitted,
    decide_speaker, is_company_source_record, knowledge_paths_admission, parse_raw_diff_z, retired,
};

fn acme() -> ProjectSlug {
    ProjectSlug::parse("acme").unwrap()
}

fn speaker(company: &str, is_admin: bool, is_direct: bool) -> Speaker {
    Speaker {
        company: ProjectSlug::parse(company).unwrap(),
        identity: Some("U1".to_owned()),
        name: "Ada".to_owned(),
        email: None,
        is_admin,
        is_direct,
        connector: Some("slack".to_owned()),
        conversation: Some("C1".to_owned()),
        message: Some("1.0".to_owned()),
    }
}

#[test]
fn an_administrator_of_the_company_proposes_in_a_direct_message_and_a_channel_alike() {
    for is_direct in [true, false] {
        let asked = speaker("acme", true, is_direct);
        assert_eq!(
            decide_speaker(Ok(Some(asked.clone())), &acme()),
            SpeakerDecision::Proposal(asked)
        );
    }
}

#[test]
fn no_speaker_another_companys_administrator_and_a_member_propose_nothing() {
    assert_eq!(
        decide_speaker(Ok(None), &acme()),
        SpeakerDecision::NotAProposal
    );
    assert_eq!(
        decide_speaker(Ok(Some(speaker("globex", true, true))), &acme()),
        SpeakerDecision::NotAProposal
    );
    assert_eq!(
        decide_speaker(Ok(Some(speaker("acme", false, true))), &acme()),
        SpeakerDecision::NotAProposal
    );
}

#[test]
fn retryable_lookup_errors_retry_while_deterministic_errors_fail_immediately() {
    for error in [
        SpeakerError::Unbound {
            company: "acme".to_owned(),
        },
        SpeakerError::RuntimeObservation("timed out".to_owned()),
        SpeakerError::Store("sqlite busy".to_owned()),
    ] {
        assert!(matches!(
            decide_speaker(Err(error), &acme()),
            SpeakerDecision::Retry(_)
        ));
    }
    for error in [
        SpeakerError::RetiredGeneration {
            company: "acme".to_owned(),
        },
        SpeakerError::NotRunning {
            presence: instrukt_runtime::Presence::Present,
            state: instrukt_runtime::SessionState::InputReady,
        },
        SpeakerError::NoActiveTurn,
        SpeakerError::OpeningInputUnavailable,
        SpeakerError::MismatchedTurn,
    ] {
        assert!(matches!(
            decide_speaker(Err(error), &acme()),
            SpeakerDecision::Failed(_)
        ));
    }
}

fn recorded(entries: &[(&str, Recorded)]) -> BTreeMap<String, Recorded> {
    entries
        .iter()
        .map(|(commit, recorded)| ((*commit).to_owned(), recorded.clone()))
        .collect()
}

fn commits(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn paths(list: &[&str]) -> Vec<ChangedPath> {
    list.iter()
        .map(|path| ChangedPath {
            path: PathBuf::from(path),
            old_mode: "000000".to_owned(),
            new_mode: "100644".to_owned(),
        })
        .collect()
}

#[test]
fn a_head_of_recorded_proposals_changing_knowledge_alone_is_admitted() {
    let store = recorded(&[("a1", Recorded::Proposal), ("a2", Recorded::Proposal)]);
    assert_eq!(
        admission(
            &commits(&["a2", "a1"]),
            &store,
            &paths(&["docs/project/concept/a.md", "AGENTS.md"])
        ),
        Admission::Admitted
    );
}

#[test]
fn one_unrecorded_or_unestablished_commit_leaves_the_head_waiting() {
    let store = recorded(&[
        ("a1", Recorded::Proposal),
        (
            "u1",
            Recorded::Unestablished("the runtime did not answer".to_owned()),
        ),
    ]);
    assert_eq!(
        admission(
            &commits(&["b1", "a1"]),
            &store,
            &paths(&["docs/project/concept/a.md"])
        ),
        Admission::NotAProposal("b1".to_owned())
    );
    assert_eq!(
        admission(
            &commits(&["u1"]),
            &store,
            &paths(&["docs/project/concept/a.md"])
        ),
        Admission::NotAProposal("u1".to_owned())
    );
}

#[test]
fn one_path_outside_the_knowledge_leaves_the_head_waiting() {
    let store = recorded(&[("a1", Recorded::Proposal)]);
    assert_eq!(
        admission(
            &commits(&["a1"]),
            &store,
            &paths(&["docs/project/concept/a.md", "instrukt.yaml"])
        ),
        Admission::OutsideKnowledge(PathBuf::from("instrukt.yaml"))
    );
}

#[test]
fn a_head_adding_nothing_is_not_admitted() {
    assert_eq!(
        admission(&[], &recorded(&[]), &[]),
        Admission::NothingToAdmit
    );
}

#[test]
fn knowledge_paths_admission_admits_company_knowledge_and_rendered_entrypoint() {
    assert_eq!(
        knowledge_paths_admission(
            &commits(&["h1"]),
            &paths(&[
                "docs/project/concept/a.md",
                "docs/project/index.yaml",
                "docs/project/schema.yaml",
                "AGENTS.md",
            ]),
        ),
        Admission::Admitted
    );
}

#[test]
fn knowledge_paths_admission_rejects_empty_commits() {
    assert_eq!(
        knowledge_paths_admission(&[], &paths(&["docs/project/concept/a.md"])),
        Admission::NothingToAdmit
    );
}

#[test]
fn knowledge_paths_admission_rejects_a_path_outside_company_knowledge() {
    assert_eq!(
        knowledge_paths_admission(
            &commits(&["h1"]),
            &paths(&["docs/project/concept/a.md", ".github/workflows/ci.yml"]),
        ),
        Admission::OutsideKnowledge(PathBuf::from(".github/workflows/ci.yml"))
    );
}

#[test]
fn an_entry_retires_once_canonical_contains_it_or_nothing_holds_it() {
    let facts = vec![
        (
            "merged".to_owned(),
            Holding {
                contained: true,
                held: true,
            },
        ),
        (
            "worktree".to_owned(),
            Holding {
                contained: false,
                held: true,
            },
        ),
        (
            "abandoned".to_owned(),
            Holding {
                contained: false,
                held: false,
            },
        ),
    ];
    assert_eq!(
        retired(&facts),
        vec!["merged".to_owned(), "abandoned".to_owned()]
    );
}

const VALID_SOURCE_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn company_source_record_predicate_enforces_exact_path_and_regular_git_modes() {
    let valid = format!("sources/{VALID_SOURCE_HEX}.yaml");
    let valid_path = Path::new(&valid);

    // Publication continues to keep `sources/` outside company knowledge.
    assert!(!instrukt_core::publication::is_company_knowledge(
        valid_path
    ));

    // Regular add, modify, executable regular file, and clean regular deletion are admitted.
    assert!(is_company_source_record(valid_path, "000000", "100644"));
    assert!(is_company_source_record(valid_path, "100644", "100644"));
    assert!(is_company_source_record(valid_path, "000000", "100755"));
    assert!(is_company_source_record(valid_path, "100644", "000000"));
    assert!(is_company_source_record(valid_path, "100755", "000000"));

    // Symlinks (`120000`) and submodules/gitlinks (`160000`) are refused on add, modify, and delete.
    assert!(!is_company_source_record(valid_path, "000000", "120000"));
    assert!(!is_company_source_record(valid_path, "100644", "120000"));
    assert!(!is_company_source_record(valid_path, "120000", "000000"));
    assert!(!is_company_source_record(valid_path, "000000", "160000"));
    assert!(!is_company_source_record(valid_path, "160000", "000000"));

    // Malformed names and nested paths are refused even as regular files.
    for bad in [
        format!("sources/sub/{VALID_SOURCE_HEX}.yaml"),
        format!("sources/{}.yaml", VALID_SOURCE_HEX.to_ascii_uppercase()),
        format!("sources/sha256:{VALID_SOURCE_HEX}.yaml"),
        "sources/0123456789abcdef.yaml".to_owned(),
        "sources/README.md".to_owned(),
        format!("sources/{VALID_SOURCE_HEX}.yml"),
        format!("other/{VALID_SOURCE_HEX}.yaml"),
    ] {
        assert!(
            !is_company_source_record(Path::new(&bad), "000000", "100644"),
            "must refuse `{bad}`"
        );
    }

    // Mixed head (valid source record + unadmitted file) is rejected whole.
    assert_eq!(
        knowledge_paths_admission(
            &commits(&["h1"]),
            &paths(&[&valid, "sources/raw-handbook.pdf"]),
        ),
        Admission::OutsideKnowledge(PathBuf::from("sources/raw-handbook.pdf"))
    );
}

#[test]
fn parse_raw_diff_z_parses_modes_and_paths_without_quoting_ambiguity() {
    let raw = format!(
        ":000000 100644 0000000 1111111 A\0sources/{VALID_SOURCE_HEX}.yaml\0\
         :100644 000000 2222222 0000000 D\0docs/project/concept/a.md\0"
    );
    let parsed = parse_raw_diff_z(&raw).unwrap();
    assert_eq!(
        parsed,
        vec![
            ChangedPath {
                path: PathBuf::from(format!("sources/{VALID_SOURCE_HEX}.yaml")),
                old_mode: "000000".into(),
                new_mode: "100644".into(),
            },
            ChangedPath {
                path: PathBuf::from("docs/project/concept/a.md"),
                old_mode: "100644".into(),
                new_mode: "000000".into(),
            },
        ]
    );
    assert!(parse_raw_diff_z("").unwrap().is_empty());
}

fn setup_company_repo(root: &Path) -> CommitSha {
    git::run(root, ["init", "-b", "main"]).unwrap();
    git::run(root, ["config", "user.name", "Test"]).unwrap();
    git::run(root, ["config", "user.email", "test@example.com"]).unwrap();
    fsx::create_dir_all(root.join("docs/project/concept")).unwrap();
    fsx::write(
        root.join("instrukt.yaml"),
        format!(
            "schema_version: {}\nproject: company-acme\ncompany_name: Acme\n",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .unwrap();
    fsx::write(root.join("docs/project/concept/base.md"), "base\n").unwrap();
    git::run(root, ["add", "."]).unwrap();
    git::run(root, ["commit", "-m", "init"]).unwrap();
    let base = CommitSha::parse(git::run(root, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    git::run(
        root,
        ["update-ref", "refs/remotes/origin/main", base.as_str()],
    )
    .unwrap();
    base
}

#[test]
fn real_git_admitted_accepts_regular_source_records_and_refuses_symlinks_submodules_and_mixed_heads()
 {
    let dir = fsx::temp_dir(&tempfile::Builder::new()).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let repo = dir.path().join("company");
    fsx::create_dir_all(&repo).unwrap();
    let base = setup_company_repo(&repo);
    let source_rel = format!("sources/{VALID_SOURCE_HEX}.yaml");

    // 1. Add regular source record beside knowledge snippet -> admitted.
    git::run(&repo, ["checkout", "-b", "add-source", base.as_str()]).unwrap();
    fsx::create_dir_all(repo.join("sources")).unwrap();
    fsx::write(repo.join(&source_rel), "identity: sha256:test\n").unwrap();
    fsx::write(repo.join("docs/project/concept/new.md"), "new\n").unwrap();
    git::run(&repo, ["add", "."]).unwrap();
    git::run(&repo, ["commit", "-m", "add source and knowledge"]).unwrap();
    let add_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        admitted(
            &home,
            &repo,
            &add_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "regular sources/<64-hex>.yaml add beside knowledge must be admitted"
    );

    // Advance origin/main to `add_head` to test modify and clean delete.
    git::run(
        &repo,
        ["update-ref", "refs/remotes/origin/main", add_head.as_str()],
    )
    .unwrap();

    // 2. Modify regular source record -> admitted.
    git::run(&repo, ["checkout", "-b", "mod-source", add_head.as_str()]).unwrap();
    fsx::write(
        repo.join(&source_rel),
        "identity: sha256:test\nupdated: true\n",
    )
    .unwrap();
    git::run(&repo, ["add", "."]).unwrap();
    git::run(&repo, ["commit", "-m", "modify source"]).unwrap();
    let mod_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        admitted(
            &home,
            &repo,
            &mod_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "regular sources/<64-hex>.yaml modify must be admitted"
    );

    // 3. Clean delete of regular source record -> admitted.
    git::run(&repo, ["checkout", "-b", "del-source", add_head.as_str()]).unwrap();
    fsx::remove_file(repo.join(&source_rel)).unwrap();
    git::run(&repo, ["add", "-A"]).unwrap();
    git::run(&repo, ["commit", "-m", "delete source"]).unwrap();
    let del_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        admitted(
            &home,
            &repo,
            &del_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "clean deletion of regular sources/<64-hex>.yaml must be admitted"
    );

    // 4. Symlink (`120000`) at sources/<64-hex>.yaml -> refused.
    git::run(&repo, ["checkout", "-b", "symlink-source", base.as_str()]).unwrap();
    fsx::create_dir_all(repo.join("sources")).unwrap();
    fsx::symlink("../instrukt.yaml", repo.join(&source_rel)).unwrap();
    git::run(&repo, ["add", "."]).unwrap();
    git::run(&repo, ["commit", "-m", "symlink source"]).unwrap();
    let sym_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        !admitted(
            &home,
            &repo,
            &sym_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "symlink at sources/<64-hex>.yaml must be refused"
    );

    // 5. Gitlink / submodule (`160000`) at sources/<64-hex>.yaml -> refused.
    git::run(&repo, ["checkout", "-b", "gitlink-source", base.as_str()]).unwrap();
    git::run(
        &repo,
        [
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},{source_rel}", base.as_str()),
        ],
    )
    .unwrap();
    git::run(&repo, ["commit", "-m", "gitlink source"]).unwrap();
    let gitlink_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        !admitted(
            &home,
            &repo,
            &gitlink_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "gitlink/submodule at sources/<64-hex>.yaml must be refused"
    );

    // 6. Mixed head (valid source record + unadmitted raw file) -> refused whole.
    git::run(&repo, ["checkout", "-b", "mixed-source", base.as_str()]).unwrap();
    fsx::create_dir_all(repo.join("sources")).unwrap();
    fsx::write(repo.join(&source_rel), "identity: sha256:test\n").unwrap();
    fsx::write(repo.join("raw-dump.pdf"), b"%PDF-1.4\n").unwrap();
    git::run(&repo, ["add", "."]).unwrap();
    git::run(&repo, ["commit", "-m", "mixed head"]).unwrap();
    let mixed_head =
        CommitSha::parse(git::run(&repo, ["rev-parse", "HEAD"]).unwrap().trim()).unwrap();
    assert!(
        !admitted(
            &home,
            &repo,
            &mixed_head,
            ProposalSource::TrustedHumanPullRequest
        )
        .unwrap(),
        "mixed head with raw material must be refused whole"
    );
}
