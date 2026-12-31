//! The fleet membership record (`project/instrukt/spec/domain/runner`,
//! "Fleet query and membership"): one key-value bucket on the cluster NATS
//! endpoint, a key per member's computer identity holding when it was last
//! seen and what it advertises of itself (`project/instrukt/spec/feature/
//! runner/computer-fleet-compatibility`). Each computer writes only its own
//! key; nothing removes one. Reading it only reads: an absent bucket is the
//! empty record.

use async_nats::jetstream::{ErrorCode, kv};
use instrukt_core::machine::MachineId;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize as _, Serialize};
use serde_json::{Map, Value};

use super::_compatibility::{Advertisement, Capability, MAX_ADVERTISED, MAX_ENTRY_BYTES};
use super::_query::{Fleet, Unopened};
use crate::transport::{NatsClient, NatsError};

/// The record's bucket.
const MEMBERS: &str = "instrukt_fleet_members";

/// How long after a member was last seen it counts as away. A running member
/// writes its entry at least once a minute; the rest is room for a long wake
/// and for clocks that differ.
const AWAY_AFTER: SignedDuration = SignedDuration::from_mins(5);

/// The entry keys an advertisement is read from; none present is an entry
/// written before advertisement.
const ADVERTISED: [&str; 4] = ["version", "channel", "protocol_version", "capabilities"];

/// One member's entry value as written.
#[derive(Serialize)]
struct Entry<'a> {
    last_seen: Timestamp,
    #[serde(flatten)]
    advertisement: &'a Advertisement,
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
    pub compatibility: Compatibility,
}

/// When a member was last seen, as its entry says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum LastSeen {
    At(Timestamp),
    /// The entry's time cannot be read.
    Unknown,
}

impl LastSeen {
    /// Whether a member last seen then is away at `now`: its runner has let
    /// its entry grow older than a running one does. An unknown time, or one
    /// after `now`, says nothing of the kind.
    pub(super) fn is_away(self, now: Timestamp) -> bool {
        match self {
            Self::At(seen) => now.duration_since(seen) > AWAY_AFTER,
            Self::Unknown => false,
        }
    }
}

/// What a member's entry says of its compatibility.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Compatibility {
    /// Every advertised field, each within its bounds.
    Advertised(Advertisement),
    /// No advertised field: written before advertisement, read as the
    /// baseline protocol with no capability.
    Absent,
    /// Some advertised field is missing, out of bounds or of the wrong form.
    Unreadable,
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
/// latest value and never expires one. This configuration is shared by
/// every build writing the record, so it never changes within a protocol.
pub(crate) fn provision(cluster: &NatsClient) -> Result<(), NatsError> {
    cluster.ensure_bucket(kv::Config {
        bucket: MEMBERS.into(),
        history: 1,
        ..Default::default()
    })
}

/// Sets `computer`'s own entry: last seen at `now`, advertising
/// `advertisement`. One write, its own key only.
pub(crate) fn write(
    cluster: &NatsClient,
    computer: &MachineId,
    now: Timestamp,
    advertisement: &Advertisement,
) -> Result<(), NatsError> {
    let value = serde_json::to_vec(&Entry {
        last_seen: now,
        advertisement,
    })
    .map_err(|error| NatsError::Failed {
        what: "membership entry",
        detail: error.to_string(),
    })?;
    provision(cluster)?;
    cluster.put(MEMBERS, computer.as_str(), value)
}

/// One entry value's time and compatibility, each read on its own.
fn entry(value: &[u8]) -> (LastSeen, Compatibility) {
    let fields = (value.len() <= MAX_ENTRY_BYTES)
        .then(|| serde_json::from_slice::<Map<String, Value>>(value).ok())
        .flatten();
    let Some(fields) = fields else {
        return (LastSeen::Unknown, Compatibility::Unreadable);
    };
    let last_seen = fields
        .get("last_seen")
        .and_then(|seen| Timestamp::deserialize(seen).ok())
        .map_or(LastSeen::Unknown, LastSeen::At);
    let compatibility = if ADVERTISED.iter().all(|key| !fields.contains_key(*key)) {
        Compatibility::Absent
    } else {
        serde_json::from_value::<Advertisement>(Value::Object(fields))
            .ok()
            .filter(|advertised| {
                advertised.protocol_version >= 1 && advertised.capabilities.len() <= MAX_ADVERTISED
            })
            .map_or(Compatibility::Unreadable, Compatibility::Advertised)
    };
    (last_seen, compatibility)
}

/// The record from its fields as found: an entry naming no computer
/// identity is counted, and each member's time and compatibility degrade
/// on their own, never failing the read. This is the one place record
/// fields are read.
fn decode(fields: Vec<(String, Vec<u8>)>) -> Members {
    let mut members = Members::default();
    for (field, value) in fields {
        let Some(computer) = MachineId::parse(&field) else {
            members.unidentified += 1;
            continue;
        };
        let (last_seen, compatibility) = entry(&value);
        members.members.push(Member {
            computer,
            last_seen,
            compatibility,
        });
    }
    members.members.sort_by(|a, b| a.computer.cmp(&b.computer));
    members
}

impl Fleet {
    /// The whole membership record: every key of the bucket with its value
    /// as read, a key whose value is gone by then left out. It only reads:
    /// nothing is provisioned, and an absent bucket is the empty record.
    pub fn members(&self) -> Result<Members, MembersUnread> {
        match self.endpoint().and_then(|cluster| cluster.entries(MEMBERS)) {
            Ok(fields) => Ok(decode(fields)),
            Err(error) if error.refusal() == Some(ErrorCode::STREAM_NOT_FOUND) => {
                Ok(Members::default())
            }
            Err(error) => {
                tracing::warn!(event = "fleet_members_unread", %error);
                Err(if error.is_unreachable() {
                    MembersUnread::Unreachable
                } else {
                    MembersUnread::Refused
                })
            }
        }
    }

    /// Whether removing what `capability` stands for is safe across the
    /// fleet, from one read of the record.
    pub fn check_capability_removal(&self, capability: &Capability) -> RemovalAssessment {
        match self.members() {
            Ok(members) => evaluate_removal(RemovalView::Read(&members), capability),
            Err(unread) => evaluate_removal(RemovalView::Unread(unread), capability),
        }
    }
}

/// What a removal check has of the membership record.
pub enum RemovalView<'a> {
    /// The fleet could not be opened.
    Unopened(&'a Unopened),
    /// The record could not be read.
    Unread(MembersUnread),
    Read(&'a Members),
}

/// A condition that leaves removal unsafe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Blocking {
    StoreNotConfigured,
    StoreUnusable,
    StoreUnreachable,
    StoreRefused,
    /// The record holds no identified member.
    EmptyView,
    /// Entries name no computer identity.
    Unidentified {
        entries: usize,
    },
    LastSeenUnknown {
        computer: MachineId,
    },
    MetadataUnreadable {
        computer: MachineId,
    },
    MetadataAbsent {
        computer: MachineId,
    },
    CapabilityMissing {
        computer: MachineId,
    },
}

/// Whether a capability's removal is safe, and every condition against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemovalAssessment {
    pub capability: Capability,
    pub blocking: Vec<Blocking>,
}

impl RemovalAssessment {
    /// Safe exactly when nothing blocks it.
    pub fn safe(&self) -> bool {
        self.blocking.is_empty()
    }
}

/// Every condition in `view` against removing `capability`: removal is safe
/// only on a readable record of at least one identified member, each seen
/// at a known time and positively advertising `capability`, whatever
/// version it names.
pub fn evaluate_removal(view: RemovalView<'_>, capability: &Capability) -> RemovalAssessment {
    let mut blocking = Vec::new();
    match view {
        RemovalView::Unopened(Unopened::NotConfigured) => {
            blocking.push(Blocking::StoreNotConfigured)
        }
        RemovalView::Unopened(Unopened::Unusable(_)) => blocking.push(Blocking::StoreUnusable),
        RemovalView::Unread(MembersUnread::Unreachable) => {
            blocking.push(Blocking::StoreUnreachable)
        }
        RemovalView::Unread(MembersUnread::Refused) => blocking.push(Blocking::StoreRefused),
        RemovalView::Read(members) => {
            if members.members.is_empty() {
                blocking.push(Blocking::EmptyView);
            }
            if members.unidentified > 0 {
                blocking.push(Blocking::Unidentified {
                    entries: members.unidentified,
                });
            }
            for member in &members.members {
                let computer = member.computer.clone();
                if member.last_seen == LastSeen::Unknown {
                    blocking.push(Blocking::LastSeenUnknown {
                        computer: computer.clone(),
                    });
                }
                match &member.compatibility {
                    Compatibility::Unreadable => {
                        blocking.push(Blocking::MetadataUnreadable { computer });
                    }
                    Compatibility::Absent => blocking.push(Blocking::MetadataAbsent { computer }),
                    Compatibility::Advertised(advertised) if !advertised.lists(capability) => {
                        blocking.push(Blocking::CapabilityMissing { computer });
                    }
                    Compatibility::Advertised(_) => {}
                }
            }
        }
    }
    RemovalAssessment {
        capability: capability.clone(),
        blocking,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Advertisement, Blocking, Capability, Compatibility, Entry, LastSeen, MAX_ENTRY_BYTES,
        Member, Members, MembersUnread, RemovalView, Unopened, decode, entry, evaluate_removal,
    };
    use instrukt_core::machine::MachineId;
    use jiff::Timestamp;

    fn seen() -> Timestamp {
        "2026-11-26T10:00:00Z".parse().unwrap()
    }

    fn id(id: &str) -> MachineId {
        MachineId::parse(id).unwrap()
    }

    fn capability(name: &str) -> Capability {
        Capability::parse(name).unwrap()
    }

    #[test]
    fn a_member_is_away_once_its_entry_is_older_than_a_running_one_keeps_it() {
        let after = |seconds| seen() + jiff::SignedDuration::from_secs(seconds);
        assert!(!LastSeen::At(seen()).is_away(after(60)));
        assert!(LastSeen::At(seen()).is_away(after(3600)));
    }

    #[test]
    fn a_member_whose_clock_runs_ahead_or_cannot_be_read_is_not_away() {
        let before = seen() - jiff::SignedDuration::from_secs(3600);
        assert!(!LastSeen::At(seen()).is_away(before));
        assert!(!LastSeen::Unknown.is_away(seen()));
    }

    #[test]
    fn entries_are_read_as_found_and_never_fail_the_read() {
        let members = decode(vec![
            (
                "bbbbbbbbbbbbbbbb".into(),
                r#"{"last_seen":"2026-11-26T10:00:00Z"}"#.into(),
            ),
            ("not a computer".into(), r#"{"last_seen":"x"}"#.into()),
            ("aaaaaaaaaaaaaaaa".into(), "{".into()),
        ]);
        assert_eq!(
            members,
            Members {
                members: vec![
                    Member {
                        computer: id("aaaaaaaaaaaaaaaa"),
                        last_seen: LastSeen::Unknown,
                        compatibility: Compatibility::Unreadable,
                    },
                    Member {
                        computer: id("bbbbbbbbbbbbbbbb"),
                        last_seen: LastSeen::At(seen()),
                        compatibility: Compatibility::Absent,
                    },
                ],
                unidentified: 1,
            }
        );
    }

    #[test]
    fn an_entry_this_build_writes_reads_as_its_advertisement() {
        let advertisement = Advertisement::default();
        let value = serde_json::to_vec(&Entry {
            last_seen: seen(),
            advertisement: &advertisement,
        })
        .unwrap();
        assert_eq!(
            entry(&value),
            (
                LastSeen::At(seen()),
                Compatibility::Advertised(advertisement)
            )
        );
    }

    #[test]
    fn a_newer_entry_keeps_unfamiliar_capabilities_and_ignores_unfamiliar_fields() {
        let (_, compatibility) = entry(
            br#"{"last_seen":"2026-11-26T10:00:00Z","version":"9.0.0-edge.1","channel":"edge",
                "protocol_version":1,"capabilities":["fleet.membership.metadata","fleet.later:x"],
                "region":{"rack":4}}"#,
        );
        let Compatibility::Advertised(advertised) = compatibility else {
            panic!("not advertised: {compatibility:?}");
        };
        assert_eq!(
            advertised.capabilities,
            [
                capability("fleet.membership.metadata"),
                capability("fleet.later:x")
            ]
        );
    }

    #[test]
    fn an_oversized_entry_is_unreadable_at_an_unknown_time() {
        let padding = "x".repeat(MAX_ENTRY_BYTES);
        let value = format!(r#"{{"last_seen":"2026-11-26T10:00:00Z","pad":"{padding}"}}"#);
        assert_eq!(
            entry(value.as_bytes()),
            (LastSeen::Unknown, Compatibility::Unreadable)
        );
    }

    #[test]
    fn a_partial_advertisement_is_unreadable_while_its_time_still_reads() {
        assert_eq!(
            entry(br#"{"last_seen":"2026-11-26T10:00:00Z","version":"1.0.0"}"#),
            (LastSeen::At(seen()), Compatibility::Unreadable)
        );
    }

    #[test]
    fn a_protocol_below_one_is_unreadable() {
        let (_, compatibility) = entry(
            br#"{"version":"1.0.0","channel":"stable","protocol_version":0,"capabilities":[]}"#,
        );
        assert_eq!(compatibility, Compatibility::Unreadable);
    }

    #[test]
    fn an_out_of_bounds_channel_is_unreadable() {
        let (_, compatibility) = entry(
            br#"{"version":"1.0.0","channel":"edge/../x","protocol_version":1,"capabilities":[]}"#,
        );
        assert_eq!(compatibility, Compatibility::Unreadable);
    }

    fn member(computer: &str, last_seen: LastSeen, compatibility: Compatibility) -> Member {
        Member {
            computer: id(computer),
            last_seen,
            compatibility,
        }
    }

    /// An advertisement listing `capabilities` under `version`.
    fn advertising(version: &str, capabilities: &[&str]) -> Compatibility {
        Compatibility::Advertised(Advertisement {
            version: super::super::_compatibility::VersionString::parse(version).unwrap(),
            capabilities: capabilities.iter().map(|name| capability(name)).collect(),
            ..Advertisement::default()
        })
    }

    const RETIRED: &str = "fleet.membership.metadata";

    /// What blocks retiring [`RETIRED`] on a record of `members`.
    fn blocking(members: Vec<Member>, unidentified: usize) -> Vec<Blocking> {
        let members = Members {
            members,
            unidentified,
        };
        evaluate_removal(RemovalView::Read(&members), &capability(RETIRED)).blocking
    }

    #[test]
    fn removal_is_safe_when_every_member_advertises_the_capability() {
        let members = Members {
            members: vec![member(
                "aaaaaaaaaaaaaaaa",
                LastSeen::At(seen()),
                advertising("1.0.0", &[RETIRED]),
            )],
            unidentified: 0,
        };
        assert!(evaluate_removal(RemovalView::Read(&members), &capability(RETIRED)).safe());
    }

    #[test]
    fn a_member_without_the_capability_blocks_whatever_version_it_names() {
        assert_eq!(
            blocking(
                vec![member(
                    "aaaaaaaaaaaaaaaa",
                    LastSeen::At(seen()),
                    advertising("999.0.0", &["fleet.query.negotiation"]),
                )],
                0
            ),
            [Blocking::CapabilityMissing {
                computer: id("aaaaaaaaaaaaaaaa")
            }]
        );
    }

    #[test]
    fn a_member_without_advertisement_blocks() {
        assert_eq!(
            blocking(
                vec![member(
                    "aaaaaaaaaaaaaaaa",
                    LastSeen::At(seen()),
                    Compatibility::Absent
                )],
                0
            ),
            [Blocking::MetadataAbsent {
                computer: id("aaaaaaaaaaaaaaaa")
            }]
        );
    }

    #[test]
    fn a_member_with_unreadable_advertisement_blocks() {
        assert_eq!(
            blocking(
                vec![member(
                    "aaaaaaaaaaaaaaaa",
                    LastSeen::At(seen()),
                    Compatibility::Unreadable
                )],
                0
            ),
            [Blocking::MetadataUnreadable {
                computer: id("aaaaaaaaaaaaaaaa")
            }]
        );
    }

    #[test]
    fn a_member_seen_at_an_unknown_time_blocks() {
        assert_eq!(
            blocking(
                vec![member(
                    "aaaaaaaaaaaaaaaa",
                    LastSeen::Unknown,
                    advertising("1.0.0", &[RETIRED]),
                )],
                0
            ),
            [Blocking::LastSeenUnknown {
                computer: id("aaaaaaaaaaaaaaaa")
            }]
        );
    }

    #[test]
    fn an_unidentified_entry_blocks() {
        assert_eq!(
            blocking(
                vec![member(
                    "aaaaaaaaaaaaaaaa",
                    LastSeen::At(seen()),
                    advertising("1.0.0", &[RETIRED]),
                )],
                2
            ),
            [Blocking::Unidentified { entries: 2 }]
        );
    }

    #[test]
    fn an_empty_record_blocks() {
        assert_eq!(blocking(Vec::new(), 0), [Blocking::EmptyView]);
    }

    #[test]
    fn an_unreachable_store_blocks() {
        let assessed = evaluate_removal(
            RemovalView::Unread(MembersUnread::Unreachable),
            &capability(RETIRED),
        );
        assert_eq!(assessed.blocking, [Blocking::StoreUnreachable]);
    }

    #[test]
    fn a_refusing_store_blocks() {
        let assessed = evaluate_removal(
            RemovalView::Unread(MembersUnread::Refused),
            &capability(RETIRED),
        );
        assert_eq!(assessed.blocking, [Blocking::StoreRefused]);
    }

    #[test]
    fn an_unconfigured_store_blocks() {
        let assessed = evaluate_removal(
            RemovalView::Unopened(&Unopened::NotConfigured),
            &capability(RETIRED),
        );
        assert_eq!(assessed.blocking, [Blocking::StoreNotConfigured]);
    }

    #[test]
    fn an_unusable_store_blocks() {
        let unusable = Unopened::Unusable(instrukt_core::config::ConfigError::InvalidValue {
            key: "nats".into(),
            message: "unusable".into(),
        });
        let assessed = evaluate_removal(RemovalView::Unopened(&unusable), &capability(RETIRED));
        assert_eq!(assessed.blocking, [Blocking::StoreUnusable]);
    }
}
