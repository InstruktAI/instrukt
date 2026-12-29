//! Creating, joining and filling Slack channels, and reading who a channel is
//! open to (`project/instrukt/spec/feature/company/slack-connector`, Customer
//! channels).
//!
//! Invariants:
//! - A channel is judged by `conversations.info` for its id. Listings serve to
//!   find an id, never to decide what a channel is.
//! - Every field the judgment rests on must be present; an absent one is
//!   [`ChannelConcern::Undecided`].
//! - A listing cut off by the page bound is an error.
use async_trait::async_trait;
use instrukt_connector::{
    Account, ChannelConcern, ChannelCreation, ChannelFacts, ChannelProvisioning, ChannelRef,
    ConnectorError, ReachableMember, RefusedInvitation,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::_manifest::GRANT_SCOPES;
use crate::_targets::scan;
use crate::{Me, SLACKBOT, Slack, SlackError, admission, name, slack_failed};

/// The method that invites people to a channel.
pub(crate) const INVITE: &str = "conversations.invite";

/// The most people Slack takes in one [`INVITE`].
const MAX_INVITED_PER_CALL: usize = 1000;

#[derive(Serialize)]
struct CreateChannel<'a> {
    name: &'a str,
    is_private: bool,
}

#[derive(Serialize)]
struct JoinChannel<'a> {
    channel: &'a str,
}

#[derive(Serialize)]
struct InviteToChannel<'a> {
    channel: &'a str,
    users: String,
    force: bool,
}

#[async_trait]
impl ChannelProvisioning for Slack {
    async fn channel(
        &self,
        channel: ChannelRef<'_>,
    ) -> Result<Option<ChannelFacts>, ConnectorError> {
        let found;
        let id = match channel {
            ChannelRef::Id(id) => id,
            ChannelRef::Name(name) => match id_by_name(self, name).await? {
                Some(id) => {
                    found = id;
                    &found
                }
                None => return Ok(None),
            },
        };
        let me = self.me().await.map_err(slack_failed)?;
        match self
            .api
            .read("conversations.info", &[("channel", id)])
            .await
        {
            Ok(body) => match body.get("channel") {
                Some(record) if record.get("id").and_then(Value::as_str) == Some(id) => {
                    Ok(Some(facts(id, record, &me)))
                }
                _ => Err(ConnectorError::new(format!(
                    "Slack answered for another channel than `{id}`"
                ))),
            },
            Err(SlackError::Api { cause, .. }) if cause == "channel_not_found" => Ok(None),
            Err(error) => Err(slack_failed(error)),
        }
    }

    async fn create_channel(&self, name: &str) -> Result<ChannelCreation, ConnectorError> {
        let me = self.me().await.map_err(slack_failed)?;
        let request = CreateChannel {
            name,
            is_private: false,
        };
        match self
            .api
            .post_json::<_, Value>("conversations.create", &request)
            .await
        {
            Ok(body) => body
                .pointer("/channel/id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| ChannelCreation::Created {
                    id: id.to_owned(),
                    workspace: me.team,
                })
                .ok_or_else(|| {
                    ConnectorError::new("Slack created a channel without naming its id")
                }),
            Err(SlackError::Api { cause, .. }) if cause == "name_taken" => {
                Ok(ChannelCreation::NameTaken)
            }
            Err(error) => Err(provisioning_failed(error, "channels:manage")),
        }
    }

    async fn join_channel(&self, id: &str) -> Result<(), ConnectorError> {
        self.api
            .post_json::<_, Value>("conversations.join", &JoinChannel { channel: id })
            .await
            .map(drop)
            .map_err(|error| provisioning_failed(error, "channels:join"))
    }

    async fn directory(&self) -> Result<Vec<Account>, ConnectorError> {
        let me = self.me().await.map_err(slack_failed)?;
        let mut accounts = Vec::new();
        let complete = scan(self, "users.list", &[], "members", |record| {
            accounts.extend(account(record, &me));
            false
        })
        .await
        .map_err(slack_failed)?;
        whole(accounts, complete, "the workspace's members")
    }

    async fn readers(&self, id: &str) -> Result<Vec<String>, ConnectorError> {
        let mut readers = Vec::new();
        let complete = scan(
            self,
            "conversations.members",
            &[("channel", id)],
            "members",
            |reader| {
                readers.extend(reader.as_str().map(str::to_owned));
                false
            },
        )
        .await
        .map_err(slack_failed)?;
        whole(readers, complete, "the people in the channel")
    }

    async fn invite(
        &self,
        id: &str,
        members: &[String],
    ) -> Result<Vec<RefusedInvitation>, ConnectorError> {
        let mut refused = Vec::new();
        for batch in members.chunks(MAX_INVITED_PER_CALL) {
            let request = InviteToChannel {
                channel: id,
                users: batch.join(","),
                force: true,
            };
            match self.api.post_json::<_, Value>(INVITE, &request).await {
                // Slack does not document whether it accepts such a call too.
                Ok(answer) => refused.extend(refused_people(&answer.to_string())),
                Err(SlackError::RefusedPeople(people)) => refused.extend(people),
                Err(error) => return Err(provisioning_failed(error, "channels:manage")),
            }
        }
        Ok(refused)
    }
}

/// The people a refused invitation names, each with Slack's reason. Empty when
/// Slack refused the call itself, which names nobody.
pub(crate) fn refused_people(answer: &str) -> Vec<RefusedInvitation> {
    #[derive(Deserialize)]
    struct Answer {
        errors: Vec<Refusal>,
    }
    #[derive(Deserialize)]
    struct Refusal {
        user: String,
        error: String,
    }
    serde_json::from_str::<Answer>(answer)
        .map(|answer| answer.errors)
        .unwrap_or_default()
        .into_iter()
        .map(|refusal| RefusedInvitation {
            member: refusal.user,
            cause: refusal.error,
        })
        .collect()
}

fn whole<T>(read: Vec<T>, complete: bool, what: &str) -> Result<Vec<T>, ConnectorError> {
    complete.then_some(read).ok_or_else(|| {
        ConnectorError::new(format!(
            "Slack has more to list than instrukt reads; {what} are not known completely"
        ))
    })
}

fn provisioning_failed(error: SlackError, scope: &str) -> ConnectorError {
    match error {
        SlackError::Api { method, cause } if cause == "missing_scope" => {
            ConnectorError::new(format!(
                "Slack {method}: missing_scope (the Slack app lacks `{scope}`; {GRANT_SCOPES})"
            ))
        }
        SlackError::Api { method, cause } if cause == "restricted_action" => {
            ConnectorError::new(format!(
                "Slack {method}: restricted_action (this workspace does not let the app do that; a person who may can do it in Slack)"
            ))
        }
        error => slack_failed(error),
    }
}

/// The id of the channel called `name` among those Slack lists for the app:
/// every public channel, archived ones included, and the private ones it is in.
async fn id_by_name(slack: &Slack, name: &str) -> Result<Option<String>, ConnectorError> {
    let mut id = None;
    let complete = scan(
        slack,
        "conversations.list",
        &[("types", "public_channel,private_channel")],
        "channels",
        |record| {
            let named = record
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|present| present.eq_ignore_ascii_case(name));
            if named {
                id = record.get("id").and_then(Value::as_str).map(str::to_owned);
            }
            id.is_some()
        },
    )
    .await
    .map_err(slack_failed)?;
    if id.is_none() && !complete {
        return Err(ConnectorError::new(format!(
            "Slack has more channels than instrukt searches; name `#{name}` by its channel id"
        )));
    }
    Ok(id)
}

/// How a record of Slack's directory counts as a channel's reader.
fn account(record: &Value, me: &Me) -> Option<Account> {
    let id = record.get("id").and_then(Value::as_str)?;
    let flag = |field: &str| record.get(field).and_then(Value::as_bool) == Some(true);
    if let Some(sender) = admission(record, me) {
        return Some(Account::Member(ReachableMember {
            id: id.to_owned(),
            name: sender.name,
            email: sender.email,
            is_admin: sender.is_admin,
        }));
    }
    let id = id.to_owned();
    Some(if id == SLACKBOT || flag("is_bot") || flag("deleted") {
        Account::NoReader { id }
    } else {
        let name = name(record).unwrap_or_else(|| id.clone());
        Account::Outsider { id, name }
    })
}

fn facts(id: &str, record: &Value, me: &Me) -> ChannelFacts {
    let flag = |field: &str| record.get(field).and_then(Value::as_bool);
    let address = record
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map_or_else(|| id.to_owned(), |name| format!("#{name}"));
    ChannelFacts {
        id: id.to_owned(),
        address,
        workspace: me.team.clone(),
        joined: flag("is_member") == Some(true),
        created_here: record.get("creator").and_then(Value::as_str) == Some(me.user.as_str()),
        concerns: concerns(record, me),
    }
}

/// Every reason `record` is not established to be an active, public channel of
/// the app's own workspace alone.
fn concerns(record: &Value, me: &Me) -> Vec<ChannelConcern> {
    let flag = |field: &str| record.get(field).and_then(Value::as_bool);
    let others = |field: &str| {
        record
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|teams| {
                teams
                    .iter()
                    .any(|team| team.as_str() != Some(me.team.as_str()))
            })
    };
    let mut concerns = Vec::new();
    let mut judge =
        |answer: Option<bool>, concern: ChannelConcern, question: &'static str| match answer {
            Some(false) => {}
            Some(true) => concerns.push(concern),
            None => concerns.push(ChannelConcern::Undecided(question)),
        };
    judge(
        flag("is_archived"),
        ChannelConcern::Archived,
        "whether it is archived",
    );
    // A direct or group message has no channel flag; it is as private.
    judge(
        flag("is_private").map(|private| private || flag("is_channel") != Some(true)),
        ChannelConcern::Private,
        "whether it is private",
    );
    judge(
        flag("is_general"),
        ChannelConcern::General,
        "whether it is the general channel",
    );
    judge(
        flag("is_ext_shared"),
        ChannelConcern::SharedOutside,
        "whether it is shared with another organization",
    );
    judge(
        flag("is_pending_ext_shared").map(|pending| {
            pending
                || ["pending_shared", "pending_connected_team_ids"]
                    .iter()
                    .any(|field| others(field))
        }),
        ChannelConcern::SharingPending,
        "whether sharing it is pending",
    );
    judge(
        flag("is_org_shared").map(|shared| {
            shared
                || (flag("is_shared") != Some(false) && flag("is_ext_shared") != Some(true))
                || (others("shared_team_ids") && flag("is_ext_shared") != Some(true))
        }),
        ChannelConcern::SharedWorkspaces,
        "whether it is shared with another workspace",
    );
    judge(
        record
            .get("context_team_id")
            .and_then(Value::as_str)
            .map(|team| team != me.team),
        ChannelConcern::OtherWorkspace,
        "which workspace it belongs to",
    );
    concerns
}

#[cfg(test)]
mod tests {
    use super::{account, concerns, refused_people};
    use crate::Me;
    use instrukt_connector::{Account, ChannelConcern};
    use serde_json::{Value, json};

    fn me() -> Me {
        Me {
            user: "UBOT".into(),
            bot: None,
            team: "T1".into(),
        }
    }

    /// `conversations.info` for an ordinary public channel, with `field`
    /// changed or, for `null`, absent.
    fn channel(field: &str, value: Value) -> Value {
        let mut record = json!({
            "id": "C1", "name": "acme", "is_channel": true, "is_private": false,
            "is_archived": false, "is_general": false, "is_shared": false,
            "is_ext_shared": false, "is_org_shared": false, "is_pending_ext_shared": false,
            "pending_shared": [], "pending_connected_team_ids": [],
            "shared_team_ids": ["T1"], "context_team_id": "T1"
        });
        if let Some(fields) = record.as_object_mut() {
            if value.is_null() {
                fields.remove(field);
            } else {
                fields.insert(field.into(), value);
            }
        }
        record
    }

    #[test]
    fn an_ordinary_public_channel_of_the_workspace_raises_no_concern() {
        assert_eq!(concerns(&channel("name", json!("acme")), &me()), []);
    }

    #[test]
    fn a_pending_connection_listed_without_its_flag_counts_as_pending_sharing() {
        assert_eq!(
            concerns(&channel("pending_connected_team_ids", json!(["T9"])), &me()),
            [ChannelConcern::SharingPending]
        );
    }

    #[test]
    fn a_channel_of_two_workspaces_counts_as_shared_whatever_its_flags_say() {
        assert_eq!(
            concerns(&channel("shared_team_ids", json!(["T1", "T2"])), &me()),
            [ChannelConcern::SharedWorkspaces]
        );
    }

    #[test]
    fn a_fact_slack_leaves_out_is_undecided() {
        assert_eq!(
            concerns(&channel("is_ext_shared", Value::Null), &me()),
            [ChannelConcern::Undecided(
                "whether it is shared with another organization"
            )]
        );
    }

    #[test]
    fn each_refused_person_keeps_its_own_reason_and_a_refused_call_names_nobody() {
        let refused = |answer: &str| -> Vec<(String, String)> {
            refused_people(answer)
                .into_iter()
                .map(|refusal| (refusal.member, refusal.cause))
                .collect()
        };
        assert_eq!(
            refused(
                r#"{"ok":false,"error":"user_not_found","errors":[
                    {"user":"U1","ok":false,"error":"user_not_found"},
                    {"user":"U2","ok":false,"error":"cant_invite"}]}"#
            ),
            [
                ("U1".into(), "user_not_found".into()),
                ("U2".into(), "cant_invite".into())
            ]
        );
        assert_eq!(refused(r#"{"ok":false,"error":"missing_scope"}"#), []);
    }

    #[test]
    fn a_guest_reads_and_an_app_does_not() {
        let person = |restricted: bool, bot: bool| {
            json!({
                "id": "U1", "team_id": "T1", "deleted": false, "is_bot": bot,
                "is_restricted": restricted, "is_ultra_restricted": false,
                "real_name": "Robin"
            })
        };
        assert_eq!(
            account(&person(true, false), &me()),
            Some(Account::Outsider {
                id: "U1".into(),
                name: "Robin".into()
            })
        );
        assert_eq!(
            account(&person(false, true), &me()),
            Some(Account::NoReader { id: "U1".into() })
        );
    }
}
