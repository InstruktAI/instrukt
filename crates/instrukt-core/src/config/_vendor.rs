//! Who makes the model a choice or a session runs on, whichever app or
//! account reaches it (`agent-selection`, "Order for a role that checks work").
use std::fmt;

use super::{AgentSelection, Agents, HarnessKind};

/// The bundle a role names in `can` when its work is judging the work of
/// others.
const REVIEW_BUNDLE: &str = "review";

/// Words in a model name that establish its vendor. A name with none of them
/// still has one: its own `vendor/` prefix, or else the app it runs in.
const FAMILIES: [(&str, &[&str]); 6] = [
    (
        "anthropic",
        &["anthropic", "claude", "opus", "sonnet", "haiku", "fable"],
    ),
    ("openai", &["openai", "gpt", "codex"]),
    ("google", &["google", "gemini", "gemma"]),
    ("xai", &["xai", "grok"]),
    ("meta", &["meta", "llama", "muse"]),
    ("deepseek", &["deepseek"]),
];

/// The company that makes a model.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ModelVendor(String);

impl fmt::Display for ModelVendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl ModelVendor {
    /// The vendor a model name establishes by itself.
    fn named(model: &str) -> Option<Self> {
        let model = model.to_lowercase();
        let family = model
            .split(|c: char| !c.is_alphanumeric())
            .find_map(|word| {
                FAMILIES
                    .iter()
                    .find(|(_, words)| words.contains(&word))
                    .map(|(vendor, _)| *vendor)
            });
        family
            .or_else(|| model.split_once('/').map(|(prefix, _)| prefix))
            .filter(|vendor| !vendor.is_empty())
            .map(|vendor| Self(vendor.to_owned()))
    }

    /// The vendor of a model whose name says nothing, from the app it runs
    /// in: the company whose own models that app serves, or the app itself.
    fn of_app(kind: HarnessKind) -> Self {
        Self(
            match kind {
                HarnessKind::Claude => "anthropic",
                HarnessKind::Codex => "openai",
                HarnessKind::Antigravity => "google",
                HarnessKind::Grok => "xai",
                HarnessKind::Muse => "meta",
                HarnessKind::Cursor => "cursor",
                HarnessKind::Fx => "fx",
                HarnessKind::OpenCode => "opencode",
                HarnessKind::Kiro => "kiro",
                HarnessKind::Pi => "pi",
                HarnessKind::AcpRegistry => "acpRegistry",
            }
            .to_owned(),
        )
    }
}

impl AgentSelection {
    /// Who makes the model this choice runs.
    pub fn vendor(&self) -> ModelVendor {
        ModelVendor::named(&self.model).unwrap_or_else(|| ModelVendor::of_app(self.kind))
    }
}

impl Agents {
    /// Whether `role` judges the work of others: its `can` names the
    /// `review` bundle.
    pub fn checks_work(&self, role: &str) -> bool {
        self.roles.get(role).unwrap_or(&self.default).can.iter().any(
            |allowance| matches!(allowance, crate::capabilities::Allowance::Bundle(name) if name == REVIEW_BUNDLE),
        )
    }

    /// Who makes the model a runtime reports for a session, from the model
    /// and the provider instance it names; none when neither tells.
    pub fn reported_vendor(
        &self,
        instance: Option<&str>,
        model: Option<&str>,
    ) -> Option<ModelVendor> {
        model.and_then(ModelVendor::named).or_else(|| {
            let instance = instance?;
            self.profiles
                .values()
                .find(|profile| profile.instance.as_str() == instance)
                .map(|profile| ModelVendor::of_app(profile.kind))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vendor_is_the_same_through_every_app_that_serves_its_models() {
        let through_apps = [
            "claude-opus-5-6",
            "claude-opus-5.5",
            "anthropic/claude-sonnet-5-5",
            "openrouter/anthropic/claude-sonnet-5-5",
            "Opus",
        ]
        .map(ModelVendor::named);
        assert!(
            through_apps
                .iter()
                .all(|vendor| *vendor == Some(ModelVendor::of_app(HarnessKind::Claude)))
        );
    }

    #[test]
    fn an_unlisted_model_belongs_to_its_prefix_or_else_its_app() {
        assert_eq!(
            ModelVendor::named("moonshot/kimi-k5"),
            Some(ModelVendor("moonshot".into()))
        );
        let agents = Agents::parse("schema_version: 5\n").unwrap();
        assert_eq!(
            agents.reported_vendor(Some("claudeAgent"), Some("default")),
            Some(ModelVendor::of_app(HarnessKind::Claude))
        );
        assert_eq!(agents.reported_vendor(Some("removed"), Some("auto")), None);
    }

    #[test]
    fn the_review_bundle_makes_a_role_a_checker() {
        let agents = Agents::parse(
            "schema_version: 5\nroles:\n  build-reviewer: {candidates: [{profile: codex, model: gpt-6-astra}]}\n  legal-reader: {can: [read, review]}\n",
        )
        .unwrap();
        let checkers: Vec<_> = agents
            .roles
            .keys()
            .filter(|role| agents.checks_work(role))
            .collect();
        insta::assert_debug_snapshot!(checkers);
    }
}
