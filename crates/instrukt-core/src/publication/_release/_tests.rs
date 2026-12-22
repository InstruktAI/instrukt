use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const SAMPLE_FILES: &[(&str, &[u8])] = &[
    (
        "docs/domain/general/index.yaml",
        b"description: General rules.\ncompression: off\nexpanded:\n  - general/policy/sample\n",
    ),
    (
        "docs/domain/general/policy/sample.md",
        b"---\ndescription: Sample.\n---\n\n# Sample\n\nFollow sample.\n",
    ),
];

#[test]
fn fingerprint_recorded_only_when_release_source_has_commit() {
    let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
    let wiring = CoreWiring::default();

    // Without a source commit (development build), no fingerprint is written.
    let dev_dir = crate::fsx::temp_dir(tempfile::Builder::new().prefix("release-dev-")).unwrap();
    let dev_home = Home::at_user_home(dev_dir.path().to_path_buf());
    let dev_source =
        ReleaseDocsSource::from_entries(SAMPLE_FILES.iter().copied(), "0.1.0", None).unwrap();
    converge_release_docs(&dev_home, &dev_source, &wiring, now).unwrap();
    assert!(
        super::super::EvalFingerprint::current(&dev_home)
            .unwrap()
            .is_none()
    );

    // With a source commit (release build), fingerprint records under `instrukt-release`.
    let rel_dir = crate::fsx::temp_dir(tempfile::Builder::new().prefix("release-rel-")).unwrap();
    let rel_home = Home::at_user_home(rel_dir.path().to_path_buf());
    let sha = "a".repeat(40);
    let rel_source = ReleaseDocsSource::from_entries(
        SAMPLE_FILES.iter().copied(),
        "0.1.0+edge.aaaaaaaaaaaa",
        Some(&sha),
    )
    .unwrap();
    converge_release_docs(&rel_home, &rel_source, &wiring, now).unwrap();
    let current = super::super::EvalFingerprint::current(&rel_home)
        .unwrap()
        .unwrap();
    assert_eq!(current.project.as_str(), "instrukt-release");
    assert_eq!(current.commit.as_str(), sha);
}

const SYSTEM_SAMPLE_FILES: &[(&str, &[u8])] = &[
    (
        "docs/system/index.yaml",
        b"compression: off\nexpanded:\n  - system/policy/rule\n",
    ),
    (
        "docs/system/policy/rule.md",
        b"---\ndescription: System rule.\n---\n\n# Rule\n\nFollow rule.\n",
    ),
];

struct StubRuntimes {
    answer: std::sync::Mutex<Answer>,
}

impl StubRuntimes {
    fn new(answer: Answer) -> Self {
        Self {
            answer: std::sync::Mutex::new(answer),
        }
    }

    fn set(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }
}

impl crate::interfaces::ConfiguredAgentRuntimes for StubRuntimes {
    fn configured(&self, _home: &Home, _env: &crate::config::Env) -> Answer {
        self.answer.lock().unwrap().clone()
    }
}

fn claude_instance(home: PathBuf) -> crate::interfaces::ConfiguredInstance {
    crate::interfaces::ConfiguredInstance {
        instance: crate::ids::ProviderInstanceId::parse("claude").unwrap(),
        runtime: "claude".to_owned(),
        native_runtime: Some("claude".to_owned()),
        registry_agent: None,
        home: Some(home),
        link_folders: Vec::new(),
        unknown_home: None,
        home_source: crate::interfaces::InstructionHomeSource::NativeVariable,
        assurance: Vec::new(),
    }
}

#[test]
fn unchanged_fast_path_skips_file_load_and_detects_runtime_and_drift_changes() {
    let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
    let dir = crate::fsx::temp_dir(tempfile::Builder::new().prefix("release-fast-")).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let claude_home = dir.path().join(".claude");
    let claude_md = claude_home.join("CLAUDE.md");
    let source =
        ReleaseDocsSource::from_entries(SYSTEM_SAMPLE_FILES.iter().copied(), "0.1.0", None)
            .unwrap();
    let manifest = ReleaseDocsManifest::from_source(&source);

    // First install with unreachable runtime leaves `global_state = None`.
    let runtimes = Arc::new(StubRuntimes::new(Answer::Unreachable {
        runtime: "t3".to_owned(),
        cause: "offline".to_owned(),
    }));
    let wiring = CoreWiring {
        configured_runtimes: Some(runtimes.clone()),
        ..CoreWiring::default()
    };
    let loads = AtomicUsize::new(0);
    let first = converge_release_docs_lazy(
        &home,
        &manifest,
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(source.clone())
        },
        &wiring,
        now,
    )
    .unwrap();
    assert!(matches!(
        first.outcome,
        ReleaseDocsOutcome::Published { .. }
    ));
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert!(
        ReleaseRecord::load(&home)
            .unwrap()
            .unwrap()
            .global_state
            .is_none()
    );

    // When runtime becomes reachable with `claude`, global file is written and cached.
    runtimes.set(Answer::Reported(vec![claude_instance(claude_home.clone())]));
    let second = converge_release_docs_lazy(
        &home,
        &manifest,
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(source.clone())
        },
        &wiring,
        now,
    )
    .unwrap();
    assert!(matches!(
        second.outcome,
        ReleaseDocsOutcome::Published { .. }
    ));
    assert_eq!(loads.load(Ordering::SeqCst), 2);
    assert!(claude_md.is_file());
    assert!(
        ReleaseRecord::load(&home)
            .unwrap()
            .unwrap()
            .global_state
            .is_some()
    );

    // Repeat install with unchanged runtime & intact file hits fast-path with ZERO file loads.
    let third = converge_release_docs_lazy(
        &home,
        &manifest,
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(source.clone())
        },
        &wiring,
        now,
    )
    .unwrap();
    assert!(matches!(
        third.outcome,
        ReleaseDocsOutcome::Unchanged { .. }
    ));
    assert_eq!(loads.load(Ordering::SeqCst), 2);

    // Editing the global file on disk is detected and repaired on next install.
    let original = std::fs::read_to_string(&claude_md).unwrap();
    crate::fsx::write(&claude_md, "tampered\n").unwrap();
    let fourth = converge_release_docs_lazy(
        &home,
        &manifest,
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(source.clone())
        },
        &wiring,
        now,
    )
    .unwrap();
    assert!(matches!(
        fourth.outcome,
        ReleaseDocsOutcome::Published { .. }
    ));
    assert_eq!(loads.load(Ordering::SeqCst), 3);
    assert_eq!(std::fs::read_to_string(&claude_md).unwrap(), original);
}

const HOST_AND_GENERAL_FILES: &[(&str, &[u8])] = &[
    (
        "docs/system/index.yaml",
        b"compression: off\nexpanded:\n  - system/policy/rule\n",
    ),
    (
        "docs/system/policy/rule.md",
        b"---\ndescription: System rule.\n---\n\n# Rule\n\nFollow rule.\n",
    ),
    (
        "docs/domain/general/index.yaml",
        b"description: General rules.\ncompression: off\nexpanded:\n  - general/policy/sample\n",
    ),
    (
        "docs/domain/general/policy/sample.md",
        b"---\ndescription: Sample.\n---\n\n# Sample\n\nFollow sample.\n",
    ),
    (
        "docs/domain/ops/index.yaml",
        b"description: Host operations.\ncompression: off\nskill: false\npublish: host\n",
    ),
    (
        "docs/domain/ops/procedure/hosting.md",
        b"---\ndescription: Host a guest.\n---\n\n# Hosting\n\nHost.\n",
    ),
];

#[test]
fn guest_mode_excludes_retracts_and_restores_host_positions() {
    let now = jiff::Timestamp::from_second(1_770_000_000).unwrap();
    let dir = crate::fsx::temp_dir(tempfile::Builder::new().prefix("release-guest-")).unwrap();
    let home = Home::at_user_home(dir.path().to_path_buf());
    let claude_home = dir.path().join(".claude");
    let claude_md = claude_home.join("CLAUDE.md");
    let runtimes = Arc::new(StubRuntimes::new(Answer::Reported(vec![claude_instance(
        claude_home,
    )])));
    let wiring = CoreWiring {
        configured_runtimes: Some(runtimes),
        ..CoreWiring::default()
    };
    let source =
        ReleaseDocsSource::from_entries(HOST_AND_GENERAL_FILES.iter().copied(), "0.1.0", None)
            .unwrap();
    let manifest = ReleaseDocsManifest::from_source(&source);
    let ops = DomainName::parse("ops").unwrap();
    assert!(manifest.host_positions.contains(&ops));

    // Standard host (no global config): publishes `ops` and advertises `# Ops`.
    let host_run = converge_release_docs(&home, &source, &wiring, now).unwrap();
    assert!(matches!(
        host_run.outcome,
        ReleaseDocsOutcome::Published { .. }
    ));
    assert!(home.domain_dir(&ops).is_dir());
    let host_claude = std::fs::read_to_string(&claude_md).unwrap();
    insta::assert_snapshot!("release-guest-claude-host", host_claude);
    assert!(inspect_release_docs(&home, &manifest).unwrap().is_current());

    // Switch to guest mode: inspection flags `ops` as retired, converge retracts it.
    std::fs::create_dir_all(home.root()).unwrap();
    std::fs::write(
        home.global_config(),
        format!(
            "schema_version: {}\ninstallation: {{guest: true}}\n",
            crate::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let pre_retract = inspect_release_docs(&home, &manifest).unwrap();
    assert!(!pre_retract.is_current());
    assert!(
        pre_retract
            .positions
            .contains(&(ops.clone(), ReleasePositionStatus::Retired))
    );

    let guest_run = converge_release_docs(&home, &source, &wiring, now).unwrap();
    assert!(matches!(
        guest_run.outcome,
        ReleaseDocsOutcome::Published { ref retired, .. } if retired == std::slice::from_ref(&ops)
    ));
    assert!(!home.domain_dir(&ops).exists());
    let guest_claude = std::fs::read_to_string(&claude_md).unwrap();
    insta::assert_snapshot!("release-guest-claude-guest", guest_claude);
    assert!(inspect_release_docs(&home, &manifest).unwrap().is_current());

    // Repeat guest install hits unchanged fast path.
    let loads = AtomicUsize::new(0);
    let guest_repeat = converge_release_docs_lazy(
        &home,
        &manifest,
        || {
            loads.fetch_add(1, Ordering::SeqCst);
            Ok(source.clone())
        },
        &wiring,
        now,
    )
    .unwrap();
    assert!(matches!(
        guest_repeat.outcome,
        ReleaseDocsOutcome::Unchanged { .. }
    ));
    assert_eq!(loads.load(Ordering::SeqCst), 0);

    // Switch back to host mode: inspection flags `ops` missing, converge restores it.
    std::fs::write(
        home.global_config(),
        format!(
            "schema_version: {}\ninstallation: {{guest: false}}\n",
            crate::config::GLOBAL_SCHEMA_VERSION
        ),
    )
    .unwrap();
    let pre_restore = inspect_release_docs(&home, &manifest).unwrap();
    assert!(!pre_restore.is_current());
    assert!(
        pre_restore
            .positions
            .contains(&(ops.clone(), ReleasePositionStatus::Missing))
    );
    let restored = converge_release_docs(&home, &source, &wiring, now).unwrap();
    assert!(matches!(
        restored.outcome,
        ReleaseDocsOutcome::Published { .. }
    ));
    assert!(home.domain_dir(&ops).is_dir());
    assert_eq!(std::fs::read_to_string(&claude_md).unwrap(), host_claude);
    assert!(inspect_release_docs(&home, &manifest).unwrap().is_current());
}
