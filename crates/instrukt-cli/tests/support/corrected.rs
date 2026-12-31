//! A company whose daily procedure is answered by one running
//! responsibility, and the corrections published under it.
use anyhow::Context as _;

use crate::common::{Repo, TestEnv, lossy_stdout};
use crate::fixtures::documented::{self, snippet};
use crate::fixtures::runtime::{FakeRuntime, global_layer};

pub const PROCEDURE: &str = "workshop/procedure/daily-check";
const PROCEDURE_FILE: &str = "docs/domain/workshop/procedure/daily-check.md";
const QUOTING_FILE: &str = "docs/domain/workshop/policy/quoting.md";
pub const PRICING: &str = "project/company-acme/concept/pricing";
pub const PRICING_FILE: &str = "docs/project/concept/pricing.md";

/// The revisions one delivery states, as it states them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stated {
    pub procedure: String,
    pub company: String,
}

pub struct Corrected {
    pub env: TestEnv,
    pub rt: FakeRuntime,
    /// Where the domain the daily procedure belongs to is authored.
    pub craft: Repo,
    pub acme: Repo,
}

impl Corrected {
    /// `acme_layer` is what the company's project layer declares beyond its
    /// identity.
    pub fn new(env: TestEnv, acme_layer: &str) -> Self {
        let rt = FakeRuntime::new(&env, "rt", false);
        global_layer(&env, "history: false", &[&rt]);
        let craft = documented::project(
            &env,
            "workshop-docs",
            &[
                (
                    "instrukt.yaml",
                    format!(
                        "schema_version: {}\nproject: workshop-docs\nmodules: {{todos: false}}\n",
                        instrukt_core::config::PROJECT_SCHEMA_VERSION
                    ),
                ),
                (
                    "docs/domain/workshop/index.yaml",
                    "description: Workshop routines.\nskill: false\n".into(),
                ),
                (PROCEDURE_FILE, daily_check("Quote every open request.\n")),
                (QUOTING_FILE, quoting("Quote within three days.\n")),
            ],
        );
        documented::sync(&env, &craft);
        let acme = company(&env, "acme", acme_layer);
        Self {
            env,
            rt,
            craft,
            acme,
        }
    }

    /// Hands over the work due on `day` of January, once the turn before it
    /// ended, and returns the message the running responsibility got.
    pub fn work_of(&mut self, day: u8) -> anyhow::Result<String> {
        if let Some(session) = self.session() {
            self.rt.finish(&session, "completed", "Quoted.");
        }
        self.env
            .set_env("INSTRUKT_NOW", &format!("2030-01-{day:02}T08:00:15Z"));
        self.env.run(self.env.home(), ["tick"]).success();
        self.env.remove_env("INSTRUKT_NOW");
        let session = self.session().context("no session answers the procedure")?;
        let log = self.rt.input_log(&session);
        let (_, message) = log
            .rsplit_once("instrukt delivery log")
            .context("the session got no delivery")?;
        Ok(message.to_owned())
    }

    /// The one session answering the daily procedure.
    pub fn session(&self) -> Option<String> {
        let answering: Vec<_> = self
            .rt
            .fake()
            .threads()
            .into_iter()
            .filter(|thread| {
                crate::common::standing_procedure(&self.rt.fake().key(thread), PROCEDURE)
            })
            .collect();
        assert!(answering.len() <= 1, "one responsibility, one session");
        answering.into_iter().next()
    }

    /// What `docs get` with `args` prints to the running responsibility.
    pub fn read(&self, args: &[&str]) -> anyhow::Result<String> {
        let session = self.session().context("no session answers the procedure")?;
        Ok(lossy_stdout(
            &self
                .env
                .instrukt(self.acme.path())
                .env("T3CODE_THREAD_ID", self.rt.native_id(&session))
                .args(["docs", "get"])
                .args(args)
                .assert()
                .success(),
        ))
    }

    /// Publishes a corrected quoting policy, which the daily procedure
    /// requires.
    pub fn correct_requirement(&self, rule: &str) {
        self.craft.write(QUOTING_FILE, &quoting(rule));
        self.craft.commit("docs: correct the quoting term");
        documented::sync(&self.env, &self.craft);
    }

    /// Where the home holds the published daily procedure.
    pub fn published_procedure(&self) -> std::path::PathBuf {
        self.env
            .instrukt_home()
            .join(format!("docs/{PROCEDURE}.md"))
    }
}

/// The revisions the delivery `message` states.
pub fn stated(message: &str) -> anyhow::Result<Stated> {
    let after = |opening: &str| {
        message
            .lines()
            .find(|line| line.starts_with(opening))
            .and_then(|line| line.split_once("revision "))
            .map(|(_, revision)| revision.to_owned())
            .with_context(|| format!("no `{opening}` revision in: {message}"))
    };
    Ok(Stated {
        procedure: after(&format!("Procedure `{PROCEDURE}`"))?,
        company: after("Documents of this company")?,
    })
}

/// The revision the closure read `text` states it returned.
pub fn returned(text: &str) -> anyhow::Result<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix("# Knowledge revision: "))
        .context("the read states no revision")
}

/// The text under the first `heading` section of a read.
pub fn section(text: &str, heading: &str) -> String {
    text.lines()
        .skip_while(|line| line.strip_prefix("## ") != Some(heading))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn daily_check(goal: &str) -> String {
    snippet(
        "procedure",
        "Daily check",
        "Quote the open requests.",
        "",
        &["- workshop/policy/quoting"],
        goal,
    )
}

fn quoting(rule: &str) -> String {
    snippet(
        "policy",
        "Quoting",
        "When a request is quoted.",
        "",
        &[],
        rule,
    )
}

pub fn pricing(text: &str) -> String {
    snippet("concept", "Pricing", "What frames cost.", "", &[], text)
}

/// The home of company `key`, a repository publishing its prices; Acme's
/// also schedules the daily procedure.
pub fn company(env: &TestEnv, key: &str, layer: &str) -> Repo {
    env.run(env.home(), ["config", "init", "--company", key])
        .success();
    if key == "acme" {
        let revision = lossy_stdout(
            &env.run(
                env.home(),
                ["config", "get", "--company", key, "--revision"],
            )
            .success(),
        );
        env.run(
            env.home(),
            [
                "config",
                "patch",
                "--company",
                key,
                "--revision",
                revision.trim(),
                "--yaml",
                &format!(
                    "timezone: Europe/Amsterdam\nprocedures:\n  daily:\n    procedure: {PROCEDURE}\n    schedule: '0 9 * * *'\n    catch_up: once\n"
                ),
            ],
        )
        .success();
    }
    let home = env.instrukt_home().join("companies").join(key);
    let repo = env.git_repo(&home.to_string_lossy());
    repo.write(
        ".gitignore",
        "/secrets.env\n/projects/\n/.instrukt/\n",
    )
    .write(
        "instrukt.yaml",
        &format!(
            "schema_version: {}\nproject: company-{key}\ncompany_repository: true\ncompany_name: Example\nmodules: {{todos: false}}\n{layer}",
            instrukt_core::config::PROJECT_SCHEMA_VERSION
        ),
    )
    .write(
        "docs/project/index.yaml",
        &format!("compression: off\nexpanded: [project/company-{key}/concept/pricing]\n"),
    )
    .write(PRICING_FILE, &pricing("Frames cost 400.\n"));
    repo.commit("feat: start the company's repository");
    documented::sync(env, &repo);
    if !repo.git(["status", "--porcelain"]).is_empty() {
        repo.commit("fixture: include generated publication files");
    }
    repo
}
