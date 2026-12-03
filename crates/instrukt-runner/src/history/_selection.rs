//! Select dialogue from established authorship and exact input/run membership.
mod _migration;
pub(super) use _migration::{Context, migrate};

use crate::{
    interfaces::{ColdMembership, Membership},
    runtime::cold_text::{Authorship, MessageParts, Role},
};
use instrukt_core::ids::{RunId, SessionRef};
use std::collections::BTreeSet;

/// Changes to these rules invalidate cursor reuse and earlier capture coverage.
pub(super) const REVISION: &str = "human-dialogue-1";

pub(super) enum InputEvidence {
    Human(String),
    Excluded,
    Unknown,
}

pub(super) struct Selection {
    pub messages: Vec<MessageParts>,
    pub excluded: Vec<String>,
    pub human: bool,
    pub complete: bool,
}

/// One message with the input evidence its owner resolved for it.
pub(super) struct Classified {
    pub message: MessageParts,
    pub input: InputEvidence,
}

/// The application resolves owner evidence before the pure selection decision,
/// one evidence per message.
pub(super) fn classify(
    session: &SessionRef,
    messages: Vec<MessageParts>,
    membership: &dyn ColdMembership,
) -> Vec<Classified> {
    messages
        .into_iter()
        .map(|message| {
            let input = match message.provenance.authorship {
                Authorship::DirectHuman if message.role == Role::User => {
                    InputEvidence::Human(message.text.clone())
                }
                Authorship::Operational => InputEvidence::Excluded,
                _ if message.role == Role::User => {
                    let p = &message.provenance;
                    match membership.input(session, p.input.as_ref(), p.run.as_ref()) {
                        Membership::Confirmed => membership
                            .input_text(session, p.input.as_ref(), p.run.as_ref(), &message.text)
                            .map(|body| InputEvidence::Human(body.to_owned()))
                            .unwrap_or(InputEvidence::Unknown),
                        Membership::NotMember if p.authorship == Authorship::Automation => {
                            InputEvidence::Excluded
                        }
                        Membership::NotMember | Membership::Unavailable => InputEvidence::Unknown,
                    }
                }
                _ => InputEvidence::Unknown,
            };
            Classified { message, input }
        })
        .collect()
}

pub(super) fn select(classified: Vec<Classified>) -> Selection {
    let mut human_runs = BTreeSet::<RunId>::new();
    let mut other_runs = BTreeSet::<RunId>::new();
    let mut human = false;
    let mut complete = true;
    for Classified { message, input } in &classified {
        if message.role != Role::User {
            continue;
        }
        match input {
            InputEvidence::Human(_) => {
                human = true;
                if let Some(run) = &message.provenance.run {
                    human_runs.insert(run.clone());
                } else {
                    complete = false;
                }
            }
            InputEvidence::Excluded => {
                if let Some(run) = &message.provenance.run {
                    other_runs.insert(run.clone());
                }
            }
            InputEvidence::Unknown => complete = false,
        }
    }
    let mut selected = Vec::new();
    let mut excluded = Vec::new();
    for Classified { mut message, input } in classified {
        match input {
            InputEvidence::Human(body) => {
                message.text = body;
                selected.push(message);
            }
            InputEvidence::Excluded => excluded.push(message.id),
            InputEvidence::Unknown
                if message.role == Role::Assistant
                    && message.provenance.authorship == Authorship::Agent =>
            {
                match message.provenance.run.as_ref() {
                    Some(run) if human_runs.contains(run) => selected.push(message),
                    Some(run) if other_runs.contains(run) => excluded.push(message.id),
                    _ => complete = false,
                }
            }
            InputEvidence::Unknown => complete = false,
        }
    }
    Selection {
        messages: selected,
        excluded,
        human,
        complete,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::cold_text::MessageProvenance;
    use serde_json::json;

    fn paired(messages: Vec<MessageParts>, inputs: Vec<InputEvidence>) -> Vec<Classified> {
        assert_eq!(messages.len(), inputs.len());
        messages
            .into_iter()
            .zip(inputs)
            .map(|(message, input)| Classified { message, input })
            .collect()
    }

    fn message(id: &str, role: Role, author: Authorship, run: Option<&str>) -> MessageParts {
        MessageParts {
            id: id.into(),
            role,
            text: id.into(),
            created_at: None,
            updated_at: None,
            record: json!({}),
            provenance: MessageProvenance {
                authorship: author,
                input: None,
                run: run.map(|r| RunId::parse(r).unwrap()),
            },
        }
    }

    #[test]
    fn coaching_retains_only_the_human_input_and_its_correlated_reply() {
        let messages = vec![
            message("auto", Role::User, Authorship::Automation, Some("auto-run")),
            message(
                "auto-reply",
                Role::Assistant,
                Authorship::Agent,
                Some("auto-run"),
            ),
            message(
                "human",
                Role::User,
                Authorship::DirectHuman,
                Some("human-run"),
            ),
            message(
                "reply",
                Role::Assistant,
                Authorship::Agent,
                Some("human-run"),
            ),
            message("notice", Role::System, Authorship::Operational, None),
        ];
        let result = select(paired(
            messages,
            vec![
                InputEvidence::Excluded,
                InputEvidence::Unknown,
                InputEvidence::Human("coaching".into()),
                InputEvidence::Unknown,
                InputEvidence::Excluded,
            ],
        ));
        assert_eq!(
            result
                .messages
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            vec!["human", "reply"]
        );
        assert!(result.messages.iter().all(|m| !m.text.is_empty()));
        assert_eq!(result.excluded, vec!["auto", "auto-reply", "notice"]);
        assert!(result.human && result.complete);
    }

    #[test]
    fn unknown_input_or_unattributed_reply_withholds_complete_capture() {
        for unknown in [
            message("unknown", Role::User, Authorship::Unknown, Some("r")),
            message("unknown", Role::Assistant, Authorship::Agent, None),
        ] {
            let result = select(paired(
                vec![
                    message("human", Role::User, Authorship::DirectHuman, Some("r")),
                    unknown,
                ],
                vec![
                    InputEvidence::Human("request".into()),
                    InputEvidence::Unknown,
                ],
            ));
            assert!(result.human && !result.complete);
            assert_eq!(
                result
                    .messages
                    .iter()
                    .map(|m| m.id.as_str())
                    .collect::<Vec<_>>(),
                vec!["human"]
            );
            assert!(result.excluded.is_empty());
        }
    }

    #[test]
    fn a_user_role_without_human_evidence_does_not_admit_dialogue() {
        let result = select(paired(
            vec![
                message("auto", Role::User, Authorship::Automation, Some("r")),
                message("answer", Role::Assistant, Authorship::Agent, Some("r")),
            ],
            vec![InputEvidence::Excluded, InputEvidence::Unknown],
        ));
        assert!(!result.human);
        assert!(result.messages.is_empty());
        assert_eq!(result.excluded, vec!["auto", "answer"]);
    }
}
