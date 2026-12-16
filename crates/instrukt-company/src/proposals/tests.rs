use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use instrukt_core::ids::ProjectSlug;
use instrukt_runner::mcp::Speaker;

use crate::conversations::SpeakerError;

use super::{
    Admission, ChangedPath, Holding, Recorded, SpeakerDecision, admission, decide_speaker,
    is_company_source_record, knowledge_paths_admission, parse_raw_diff_z, retired,
    trusted_human_paths_admission,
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

fn valid_source_record_path() -> String {
    format!("sources/{VALID_SOURCE_HEX}.yaml")
}

#[test]
fn publication_keeps_sources_outside_company_knowledge() {
    let valid = valid_source_record_path();
    assert!(!instrukt_core::publication::is_company_knowledge(
        Path::new(&valid)
    ));
}

#[test]
fn company_source_record_admits_regular_file() {
    let valid = valid_source_record_path();
    assert!(is_company_source_record(
        Path::new(&valid),
        "000000",
        "100644"
    ));
}

#[test]
fn company_source_record_admits_executable_regular_file() {
    let valid = valid_source_record_path();
    assert!(is_company_source_record(
        Path::new(&valid),
        "000000",
        "100755"
    ));
}

#[test]
fn company_source_record_admits_regular_file_deletion() {
    let valid = valid_source_record_path();
    assert!(is_company_source_record(
        Path::new(&valid),
        "100644",
        "000000"
    ));
}

#[test]
fn company_source_record_refuses_non_regular_mode() {
    let valid = valid_source_record_path();
    assert!(!is_company_source_record(
        Path::new(&valid),
        "000000",
        "120000"
    ));
}

#[test]
fn company_source_record_refuses_non_regular_deletion() {
    let valid = valid_source_record_path();
    assert!(!is_company_source_record(
        Path::new(&valid),
        "120000",
        "000000"
    ));
}

#[test]
fn company_source_record_refuses_nested_path() {
    let nested = format!("sources/sub/{VALID_SOURCE_HEX}.yaml");
    assert!(!is_company_source_record(
        Path::new(&nested),
        "000000",
        "100644"
    ));
}

#[test]
fn company_source_record_refuses_uppercase_hex() {
    let upper = format!("sources/{}.yaml", VALID_SOURCE_HEX.to_ascii_uppercase());
    assert!(!is_company_source_record(
        Path::new(&upper),
        "000000",
        "100644"
    ));
}

#[test]
fn company_source_record_refuses_wrong_hex_length() {
    assert!(!is_company_source_record(
        Path::new("sources/0123456789abcdef.yaml"),
        "000000",
        "100644"
    ));
}

#[test]
fn company_source_record_refuses_non_yaml_extension() {
    let yml = format!("sources/{VALID_SOURCE_HEX}.yml");
    assert!(!is_company_source_record(
        Path::new(&yml),
        "000000",
        "100644"
    ));
}

#[test]
fn company_source_record_refuses_non_sources_directory() {
    let other = format!("other/{VALID_SOURCE_HEX}.yaml");
    assert!(!is_company_source_record(
        Path::new(&other),
        "000000",
        "100644"
    ));
}

#[test]
fn knowledge_paths_admission_rejects_mixed_head_with_raw_source_file() {
    let valid = valid_source_record_path();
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

#[test]
fn trusted_human_pull_request_admits_regular_company_and_instrukt_yaml_beside_knowledge() {
    let valid_source = valid_source_record_path();
    let changes = vec![
        ChangedPath {
            path: PathBuf::from("docs/project/concept/a.md"),
            old_mode: "000000".into(),
            new_mode: "100644".into(),
        },
        ChangedPath {
            path: PathBuf::from(&valid_source),
            old_mode: "000000".into(),
            new_mode: "100644".into(),
        },
        ChangedPath {
            path: PathBuf::from("company.yaml"),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        },
        ChangedPath {
            path: PathBuf::from("instrukt.yaml"),
            old_mode: "100644".into(),
            new_mode: "100644".into(),
        },
    ];
    assert_eq!(
        trusted_human_paths_admission(&commits(&["h1"]), &changes),
        Admission::Admitted
    );
}

fn single_changed_path(path: &str, old_mode: &str, new_mode: &str) -> Vec<ChangedPath> {
    vec![ChangedPath {
        path: PathBuf::from(path),
        old_mode: old_mode.into(),
        new_mode: new_mode.into(),
    }]
}

#[test]
fn trusted_human_pull_request_refuses_symlink_company_yaml() {
    assert_eq!(
        trusted_human_paths_admission(
            &commits(&["h1"]),
            &single_changed_path("company.yaml", "000000", "120000"),
        ),
        Admission::OutsideKnowledge(PathBuf::from("company.yaml"))
    );
}

#[test]
fn trusted_human_pull_request_refuses_symlink_instrukt_yaml() {
    assert_eq!(
        trusted_human_paths_admission(
            &commits(&["h1"]),
            &single_changed_path("instrukt.yaml", "100644", "120000"),
        ),
        Admission::OutsideKnowledge(PathBuf::from("instrukt.yaml"))
    );
}

#[test]
fn trusted_human_pull_request_refuses_submodule_company_yaml() {
    assert_eq!(
        trusted_human_paths_admission(
            &commits(&["h1"]),
            &single_changed_path("company.yaml", "000000", "160000"),
        ),
        Admission::OutsideKnowledge(PathBuf::from("company.yaml"))
    );
}

#[test]
fn trusted_human_pull_request_refuses_nested_company_yaml() {
    assert_eq!(
        trusted_human_paths_admission(
            &commits(&["h1"]),
            &single_changed_path("sub/company.yaml", "000000", "100644"),
        ),
        Admission::OutsideKnowledge(PathBuf::from("sub/company.yaml"))
    );
}

#[test]
fn trusted_human_pull_request_refuses_unrelated_workflow_file() {
    assert_eq!(
        trusted_human_paths_admission(
            &commits(&["h1"]),
            &single_changed_path(".github/workflows/ci.yml", "000000", "100644"),
        ),
        Admission::OutsideKnowledge(PathBuf::from(".github/workflows/ci.yml"))
    );
}

#[test]
fn recorded_bot_proposal_rejects_company_yaml() {
    let store = recorded(&[("a1", Recorded::Proposal)]);
    assert_eq!(
        admission(
            &commits(&["a1"]),
            &store,
            &paths(&["docs/project/concept/a.md", "company.yaml"]),
        ),
        Admission::OutsideKnowledge(PathBuf::from("company.yaml"))
    );
}

#[test]
fn recorded_bot_proposal_rejects_instrukt_yaml() {
    let store = recorded(&[("a1", Recorded::Proposal)]);
    assert_eq!(
        admission(
            &commits(&["a1"]),
            &store,
            &paths(&["docs/project/concept/a.md", "instrukt.yaml"]),
        ),
        Admission::OutsideKnowledge(PathBuf::from("instrukt.yaml"))
    );
}
