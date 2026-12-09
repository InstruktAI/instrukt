//! Crate integration tests for real-git proposal admission of company
//! `sources/<64 lowercase hex>.yaml` records through `CompanyPorts::admitted_proposal`.

use std::error::Error;
use std::path::{Path, PathBuf};

use instrukt_company::conversations::Ports;
use instrukt_core::fsx;
use instrukt_core::git;
use instrukt_core::home::Home;
use instrukt_core::ids::CommitSha;
use instrukt_outside::CallMeter;
use instrukt_runner::interfaces::{CompanyPorts, ProposalSource};

const VALID_SOURCE_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

type TestResult<T = ()> = Result<T, Box<dyn Error>>;

struct RepoFixture {
    _dir: tempfile::TempDir,
    home: Home,
    repo: PathBuf,
    base: CommitSha,
    ports: Ports,
}

impl RepoFixture {
    fn new() -> TestResult<Self> {
        let dir = fsx::temp_dir(&tempfile::Builder::new())?;
        let home = Home::at_user_home(dir.path().to_path_buf());
        let repo = dir.path().join("company");
        fsx::create_dir_all(&repo)?;
        git::run(&repo, ["init", "-b", "main"])?;
        git::run(&repo, ["config", "user.name", "Test"])?;
        git::run(&repo, ["config", "user.email", "test@example.com"])?;
        fsx::create_dir_all(repo.join("docs/project/concept"))?;
        fsx::write(
            repo.join("instrukt.yaml"),
            format!(
                "schema_version: {}\nproject: company-acme\ncompany_name: Acme\n",
                instrukt_core::config::PROJECT_SCHEMA_VERSION
            ),
        )?;
        fsx::write(repo.join("docs/project/concept/base.md"), "base\n")?;
        git::run(&repo, ["add", "."])?;
        git::run(&repo, ["commit", "-m", "init"])?;
        let base = rev_parse_head(&repo)?;
        git::run(
            &repo,
            ["update-ref", "refs/remotes/origin/main", base.as_str()],
        )?;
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
        git::run(&self.repo, ["checkout", "-b", branch, base.as_str()])?;
        fsx::create_dir_all(self.repo.join("sources"))?;
        fsx::write(self.repo.join(&source_rel), "identity: sha256:test\n")?;
        fsx::write(self.repo.join("docs/project/concept/new.md"), "new\n")?;
        git::run(&self.repo, ["add", "."])?;
        git::run(&self.repo, ["commit", "-m", "add source and knowledge"])?;
        rev_parse_head(&self.repo)
    }

    fn is_admitted(&self, head: &CommitSha) -> TestResult<bool> {
        Ok(self.ports.admitted_proposal(
            &self.home,
            &self.repo,
            head,
            ProposalSource::TrustedHumanPullRequest,
        )?)
    }
}

fn source_record_path() -> String {
    format!("sources/{VALID_SOURCE_HEX}.yaml")
}

fn rev_parse_head(repo: &Path) -> TestResult<CommitSha> {
    let raw = git::run(repo, ["rev-parse", "HEAD"])?;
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
    git::run(
        &fixture.repo,
        ["update-ref", "refs/remotes/origin/main", add_head.as_str()],
    )?;

    git::run(
        &fixture.repo,
        ["checkout", "-b", "mod-source", add_head.as_str()],
    )?;
    fsx::write(
        fixture.repo.join(source_record_path()),
        "identity: sha256:test\nupdated: true\n",
    )?;
    git::run(&fixture.repo, ["add", "."])?;
    git::run(&fixture.repo, ["commit", "-m", "modify source"])?;
    let mod_head = rev_parse_head(&fixture.repo)?;

    assert!(fixture.is_admitted(&mod_head)?);
    Ok(())
}

#[test]
fn regular_source_record_clean_delete_is_admitted() -> TestResult {
    let fixture = RepoFixture::new()?;
    let add_head = fixture.commit_regular_source_on_branch("add-source", &fixture.base)?;
    git::run(
        &fixture.repo,
        ["update-ref", "refs/remotes/origin/main", add_head.as_str()],
    )?;

    git::run(
        &fixture.repo,
        ["checkout", "-b", "del-source", add_head.as_str()],
    )?;
    fsx::remove_file(fixture.repo.join(source_record_path()))?;
    git::run(&fixture.repo, ["add", "-A"])?;
    git::run(&fixture.repo, ["commit", "-m", "delete source"])?;
    let del_head = rev_parse_head(&fixture.repo)?;

    assert!(fixture.is_admitted(&del_head)?);
    Ok(())
}

#[test]
fn symlink_at_source_record_path_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    git::run(
        &fixture.repo,
        ["checkout", "-b", "symlink-source", fixture.base.as_str()],
    )?;
    fsx::create_dir_all(fixture.repo.join("sources"))?;
    fsx::symlink("../instrukt.yaml", fixture.repo.join(source_record_path()))?;
    git::run(&fixture.repo, ["add", "."])?;
    git::run(&fixture.repo, ["commit", "-m", "symlink source"])?;
    let sym_head = rev_parse_head(&fixture.repo)?;

    assert!(!fixture.is_admitted(&sym_head)?);
    Ok(())
}

#[test]
fn gitlink_submodule_at_source_record_path_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    git::run(
        &fixture.repo,
        ["checkout", "-b", "gitlink-source", fixture.base.as_str()],
    )?;
    git::run(
        &fixture.repo,
        [
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},{}", fixture.base.as_str(), source_record_path()),
        ],
    )?;
    git::run(&fixture.repo, ["commit", "-m", "gitlink source"])?;
    let gitlink_head = rev_parse_head(&fixture.repo)?;

    assert!(!fixture.is_admitted(&gitlink_head)?);
    Ok(())
}

#[test]
fn mixed_head_with_raw_material_beside_source_record_is_refused() -> TestResult {
    let fixture = RepoFixture::new()?;
    git::run(
        &fixture.repo,
        ["checkout", "-b", "mixed-source", fixture.base.as_str()],
    )?;
    fsx::create_dir_all(fixture.repo.join("sources"))?;
    fsx::write(
        fixture.repo.join(source_record_path()),
        "identity: sha256:test\n",
    )?;
    fsx::write(fixture.repo.join("raw-dump.pdf"), b"%PDF-1.4\n")?;
    git::run(&fixture.repo, ["add", "."])?;
    git::run(&fixture.repo, ["commit", "-m", "mixed head"])?;
    let mixed_head = rev_parse_head(&fixture.repo)?;

    assert!(!fixture.is_admitted(&mixed_head)?);
    Ok(())
}
