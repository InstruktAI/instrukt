//! The fleet membership record (`project/instrukt/spec/domain/runner`,
//! "Fleet query and membership"): one key-value bucket on the cluster NATS
//! endpoint, a key per member's computer identity holding when it was last
//! seen. Each computer writes only its own key; nothing removes one.

use async_nats::jetstream::kv;
use instrukt_core::machine::MachineId;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::_query::Fleet;
use crate::transport::{NatsClient, NatsError};

/// The record's bucket.
const MEMBERS: &str = "instrukt_fleet_members";

/// One member's entry value.
#[derive(Serialize, Deserialize)]
struct Entry {
    last_seen: Timestamp,
}

/// The membership record as read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Members {
    /// Every entry that names a computer identity, by identity.
    pub members: Vec<Member>,
    /// How many entries name no computer identity.
    pub unidentified: usize,
}

/// One member on the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub computer: MachineId,
    pub last_seen: LastSeen,
}

/// When a member was last seen, as its entry says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastSeen {
    At(Timestamp),
    /// The entry's time cannot be read.
    Unknown,
}

/// Why the record could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MembersUnread {
    /// The cluster store could not be reached.
    Unreachable,
    /// The store answered but refused the read.
    Refused,
}

/// Makes sure of the record's bucket on `cluster`: it keeps only each key's
/// latest value and never expires one.
pub(crate) fn provision(cluster: &NatsClient) -> Result<(), NatsError> {
    cluster.ensure_bucket(kv::Config {
        bucket: MEMBERS.into(),
        history: 1,
        ..Default::default()
    })
}

/// Sets `computer`'s own entry: last seen at `now`. One write, its own key
/// only.
pub(crate) fn write(
    cluster: &NatsClient,
    computer: &MachineId,
    now: Timestamp,
) -> Result<(), NatsError> {
    let value =
        serde_json::to_vec(&Entry { last_seen: now }).map_err(|error| NatsError::Failed {
            what: "membership entry",
            detail: error.to_string(),
        })?;
    provision(cluster)?;
    cluster.put(MEMBERS, computer.as_str(), value)
}

/// The record from its fields as found: an entry naming no computer
/// identity is counted, one whose time cannot be read is a member last seen
/// at an unknown time. This is the one place record fields are read.
fn decode(fields: Vec<(String, Vec<u8>)>) -> Members {
    let mut members = Members::default();
    for (field, value) in fields {
        let Some(computer) = MachineId::parse(&field) else {
            members.unidentified += 1;
            continue;
        };
        let last_seen = serde_json::from_slice::<Entry>(&value)
            .map_or(LastSeen::Unknown, |entry| LastSeen::At(entry.last_seen));
        members.members.push(Member {
            computer,
            last_seen,
        });
    }
    members.members.sort_by(|a, b| a.computer.cmp(&b.computer));
    members
}

impl Fleet {
    /// The whole membership record: every key of the bucket with its value
    /// as read, a key whose value is gone by then left out.
    pub fn members(&self) -> Result<Members, MembersUnread> {
        self.cluster()
            .and_then(|cluster| {
                provision(&cluster)?;
                cluster.entries(MEMBERS)
            })
            .map(decode)
            .map_err(|error| {
                tracing::warn!(event = "fleet_members_unread", %error);
                if error.is_unreachable() {
                    MembersUnread::Unreachable
                } else {
                    MembersUnread::Refused
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{LastSeen, Member, Members, decode};
    use instrukt_core::machine::MachineId;
    use jiff::Timestamp;

    #[test]
    fn entries_are_read_as_found_and_never_fail_the_read() {
        let seen: Timestamp = "2026-11-26T10:00:00Z".parse().unwrap();
        let members = decode(vec![
            (
                "bbbbbbbbbbbbbbbb".into(),
                r#"{"last_seen":"2026-11-26T10:00:00Z"}"#.into(),
            ),
            ("not a computer".into(), r#"{"last_seen":"x"}"#.into()),
            ("aaaaaaaaaaaaaaaa".into(), "{".into()),
            (
                "cccccccccccccccc".into(),
                r#"{"last_seen":"2026-11-26T10:00:00Z","later":1}"#.into(),
            ),
        ]);
        let id = |id: &str| MachineId::parse(id).unwrap();
        assert_eq!(
            members,
            Members {
                members: vec![
                    Member {
                        computer: id("aaaaaaaaaaaaaaaa"),
                        last_seen: LastSeen::Unknown,
                    },
                    Member {
                        computer: id("bbbbbbbbbbbbbbbb"),
                        last_seen: LastSeen::At(seen),
                    },
                    Member {
                        computer: id("cccccccccccccccc"),
                        last_seen: LastSeen::At(seen),
                    },
                ],
                unidentified: 1,
            }
        );
    }
}
