//! Crate integration tests for real-git proposal admission of company
//! `sources/<64 lowercase hex>.yaml` records through `CompanyPorts::admitted_proposal`.

use std::error::Error;

use instrukt_company::conversations::Ports;
use instrukt_core::fsx;
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_outside::CallMeter;
use instrukt_runner::interfaces::{CompanyPorts, ProposalSource};
use instrukt_test_support::TestRepo;

const VALID_SOURCE_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct RepoFixture {
    _dir: tempfile::TempDir,
    home: Home,
    repo: TestRepo,
    base: CommitSha,
    ports: Ports,
}

impl RepoFixture {
    fn new() -> TestResult<Self> {
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let repo = TestRepo::new()?;
        fsx::create_dir_all(repo.path().join("docs/project/concept"))?;
        fsx::write(
            repo.path().join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: company-acme\ncompany_name: Acme\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )?;
        fsx::write(repo.path().join("docs/project/concept/base.md"), "base\n")?;
        let base = CommitSha::parse(repo.commit("init")?.trim())?;
        repo.git(["update-ref", "refs/remotes/origin/main", base.as_str()])?;
        Ok(Self {
            _dir: dir,
            home,
            repo,
            base,
            ports: Ports::new(Vec::new(), CallMeter::default()),
        })
    }

    fn commit_regular_source_on_branch(
        &self,
        branch: &str,
        base: &CommitSha,
    ) -> TestResult<CommitSha> {
        let source_rel = source_record_path();
        self.repo.git(["checkout", "-b", branch, base.as_str()])?;
        fsx::create_dir_all(self.repo.path().join("sources"))?;
        fsx::write(
            self.repo.path().join(&source_rel),
            "identity: sha256:test\n",
        )?;
        fsx::write(
            self.repo.path().join("docs/project/concept/new.md"),
            "new\n",
        )?;
        Ok(CommitSha::parse(
            self.repo.commit("add source and knowledge")?.trim(),
        )?)
    }

    fn is_admitted(&self, head: &CommitSha) -> TestResult<bool> {
        Ok(self.ports.admitted_proposal(
            &self.home,
            self.repo.path(),
            head,
            ProposalSource::TrustedHumanPullRequest,
        )?)
    }
}

fn source_record_path() -> String {
    format!("sources/{VALID_SOURCE_HEX}.yaml")
}

fn rev_parse_head(repo: &TestRepo) -> TestResult<CommitSha> {
    let raw = repo.git(["rev-parse", "HEAD"])?;
    Ok(CommitSha::parse(raw.trim())?)
}

#[test]
fn regular_source_record_add_beside_knowledge_is_admitted() -> TestResult {
    let fixture = RepoFixture::new()?;
    let add_head = fixture.commit_regular_source_on_branch("add-source", &fixture.base)?;
    assert!(fixture.is_admitted(&add_head)?);
    Ok(())
}

#[test]
fn regular_source_record_modify_is_admitted() -> TestResult {
    let fixture = RepoFixture::new()?;
    let add_head = fixture.commit_regular_source_on_branch("add-source", &fixture.base)?;
    fixture
        .repo
        .git(["update-ref", "refs/remotes/origin/main", add_head.as_str()])?;

    fixture
        .repo
        .git(["checkout", "-b", "mod-source", add_head.as_str()])?;
    fsx::write(
        fixture.repo.path().join(source_record_path()),
        "identity: sha256:test\nupdated: true\n",
    )?;
    let mod_head = CommitSha::parse(fixture.repo.commit("modify source")?.trim())?;

    assert!(fixture.is_admitted(&mod_head)?);
    Ok(())
}

#[test]
fn regular_source_record_clean_delete_is_admitted() -> TestResult {
    let fixture = RepoFixture::new()?;
    let add_head = fixture.commit_regular_source_on_branch("add-source", &fixture.base)?;
    fixture
        .repo
        .git(["update-ref", "refs/remotes/origin/main", add_head.as_str()])?;

    fixture
        .repo
        .git(["checkout", "-b", "del-source", add_head.as_str()])?;
    fsx::remove_file(fixture.repo.path().join(source_record_path()))?;
    let del_head = CommitSha::parse(fixture.repo.commit("delete source")?.trim())?;

    assert!(fixture.is_admitted(&del_head)?);
    Ok(())
}

#[test]
fn symlink_at_source_record_path_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    fixture
        .repo
        .git(["checkout", "-b", "symlink-source", fixture.base.as_str()])?;
    fsx::create_dir_all(fixture.repo.path().join("sources"))?;
    fsx::symlink(
        "../instrukt.yaml",
        fixture.repo.path().join(source_record_path()),
    )?;
    let sym_head = CommitSha::parse(fixture.repo.commit("symlink source")?.trim())?;

    assert!(!fixture.is_admitted(&sym_head)?);
    Ok(())
}

#[test]
fn gitlink_submodule_at_source_record_path_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    fixture
        .repo
        .git(["checkout", "-b", "gitlink-source", fixture.base.as_str()])?;
    fixture.repo.git([
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{},{}", fixture.base.as_str(), source_record_path()),
    ])?;
    fixture.repo.git(["commit", "-m", "gitlink source"])?;
    let gitlink_head = rev_parse_head(&fixture.repo)?;

    assert!(!fixture.is_admitted(&gitlink_head)?);
    Ok(())
}

#[test]
fn mixed_head_with_raw_material_beside_source_record_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    fixture
        .repo
        .git(["checkout", "-b", "mixed-source", fixture.base.as_str()])?;
    fsx::create_dir_all(fixture.repo.path().join("sources"))?;
    fsx::write(
        fixture.repo.path().join(source_record_path()),
        "identity: sha256:test\n",
    )?;
    fsx::write(fixture.repo.path().join("raw-dump.pdf"), b"%PDF-1.4\n")?;
    let mixed_head = CommitSha::parse(fixture.repo.commit("mixed head")?.trim())?;

    assert!(!fixture.is_admitted(&mixed_head)?);
    Ok(())
}
