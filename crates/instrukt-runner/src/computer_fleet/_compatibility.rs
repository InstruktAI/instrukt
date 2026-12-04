//! What a computer advertises of itself to the fleet and what it may be
//! asked to honour (`project/instrukt/spec/feature/runner/
//! computer-fleet-compatibility`): its wire protocol version, its capability
//! identifiers, and the bounds every peer-supplied value is read within.
//! Every value read from a peer passes through one of the parsers here.

use instrukt_core::config::ReleaseChannel;
use serde::{Deserialize, Serialize};

/// The fleet wire protocol this build speaks. Peers on another protocol
/// refuse each other's coordinated requests.
pub const LOCAL_PROTOCOL_VERSION: u32 = 1;

/// The protocol of a request in the flat form and of a member advertising
/// nothing: every build before advertisement speaks it.
pub(crate) const BASELINE_PROTOCOL_VERSION: u32 = 1;

/// The capabilities this build supports and advertises.
pub const LOCAL_CAPABILITIES: [&str; 3] = [
    "fleet.events.open-envelope",
    "fleet.membership.metadata",
    "fleet.query.negotiation",
];

/// The largest membership entry value read; a larger one is unreadable.
pub(crate) const MAX_ENTRY_BYTES: usize = 16 * 1024;
/// The most capabilities a member may advertise.
pub(crate) const MAX_ADVERTISED: usize = 128;
/// The most capabilities a request may require or a refusal name missing.
pub(crate) const MAX_REQUIRED: usize = 64;
/// The longest diagnostic summary a refusal may carry.
pub(crate) const MAX_DIAGNOSTIC: usize = 200;

/// The key a structured request's envelope travels under.
pub(crate) const ENVELOPE: &str = "instrukt_fleet_envelope";
/// The key a refusal travels under in a reply.
pub(crate) const REFUSAL: &str = "instrukt_fleet_refusal";
/// The form of a refusal this build writes and reads.
const REFUSAL_FORM: u32 = 1;

/// A refusal's summary when the request's protocol is not this build's.
pub const PROTOCOL_REFUSED: &str =
    "the responding computer does not speak the fleet wire protocol the request uses";
/// A refusal's summary when the request requires a capability this build
/// lacks.
pub const CAPABILITY_REFUSED: &str =
    "the responding computer lacks a capability the request requires";

/// Whether `value` is 1 to `max` bytes, each `allowed`.
fn bounded(value: &str, max: usize, allowed: impl Fn(u8) -> bool) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(allowed)
}

/// Printable ASCII, space included.
fn printable(byte: u8) -> bool {
    (b' '..=b'~').contains(&byte)
}

/// Whether `value` is a diagnostic summary a refusal may carry.
pub(crate) fn is_diagnostic(value: &str) -> bool {
    bounded(value, MAX_DIAGNOSTIC, printable)
}

macro_rules! token {
    ($(#[$doc:meta])* $name:ident, $max:expr, $allowed:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// `value` when it is within the token's bounds.
            pub fn parse(value: &str) -> Option<Self> {
                bounded(value, $max, $allowed).then(|| Self(value.to_owned()))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;
            fn try_from(value: String) -> Result<Self, String> {
                Self::parse(&value).ok_or_else(|| format!("out of bounds: {value:?}"))
            }
        }

        impl From<$name> for String {
            fn from(token: $name) -> String {
                token.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

token!(
    /// A capability identifier: 1 to 64 of `[A-Za-z0-9._:-]`.
    Capability,
    64,
    |b: u8| b.is_ascii_alphanumeric() || b".:_-".contains(&b)
);
token!(
    /// A release channel, opaque to the runner: 1 to 32 of `[A-Za-z0-9._-]`.
    ChannelToken,
    32,
    |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b)
);
token!(
    /// A running version: 1 to 64 printable ASCII characters.
    VersionString,
    64,
    printable
);

/// What a computer advertises on its membership entry beside when it was
/// last seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Advertisement {
    pub version: VersionString,
    pub channel: ChannelToken,
    pub protocol_version: u32,
    pub capabilities: Vec<Capability>,
}

impl Advertisement {
    /// This build's advertisement for the machine's resolved release `channel`.
    pub fn for_channel(channel: ReleaseChannel) -> Self {
        Self {
            version: VersionString(instrukt_core::BUILD_VERSION.to_owned()),
            channel: ChannelToken(channel.as_str().to_owned()),
            protocol_version: LOCAL_PROTOCOL_VERSION,
            capabilities: LOCAL_CAPABILITIES
                .iter()
                .map(|capability| Capability((*capability).to_owned()))
                .collect(),
        }
    }

    /// Whether this advertisement lists `capability`.
    pub fn lists(&self, capability: &Capability) -> bool {
        self.capabilities.contains(capability)
    }
}

impl Default for Advertisement {
    /// This build's advertisement on the default `stable` release channel.
    fn default() -> Self {
        Self::for_channel(ReleaseChannel::Stable)
    }
}

/// Whether this build supports `capability`.
pub(crate) fn supported(capability: &Capability) -> bool {
    LOCAL_CAPABILITIES.contains(&capability.as_str())
}

/// Why a responder refused a request it could read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RefusalKind {
    ProtocolIncompatible,
    MissingCapability,
}

/// A refusal as it travels, under [`REFUSAL`] in the reply. Its diagnostic
/// is one of this build's fixed summaries; the cause in detail stays in the
/// refusing computer's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WireRefusal {
    pub version: u32,
    pub kind: RefusalKind,
    pub responder_protocol_version: u32,
    #[serde(default)]
    pub requested_protocol_version: Option<u32>,
    #[serde(default)]
    pub missing_capabilities: Vec<Capability>,
    pub diagnostic: String,
}

impl WireRefusal {
    /// This build's refusal of a request on protocol `requested`.
    pub(crate) fn protocol(requested: u32) -> Self {
        Self::of(RefusalKind::ProtocolIncompatible, requested, Vec::new())
    }

    /// This build's refusal of a request on protocol `requested` requiring
    /// `missing`, which it lacks.
    pub(crate) fn missing(requested: u32, missing: Vec<Capability>) -> Self {
        Self::of(RefusalKind::MissingCapability, requested, missing)
    }

    fn of(kind: RefusalKind, requested: u32, missing: Vec<Capability>) -> Self {
        Self {
            version: REFUSAL_FORM,
            kind,
            responder_protocol_version: LOCAL_PROTOCOL_VERSION,
            requested_protocol_version: Some(requested),
            missing_capabilities: missing,
            diagnostic: match kind {
                RefusalKind::ProtocolIncompatible => PROTOCOL_REFUSED,
                RefusalKind::MissingCapability => CAPABILITY_REFUSED,
            }
            .to_owned(),
        }
    }

    /// The reply body carrying this refusal.
    pub(crate) fn body(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut body = serde_json::Map::new();
        body.insert(REFUSAL.to_owned(), serde_json::to_value(self)?);
        serde_json::to_vec(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisement_for_channel_carries_compiled_build_version_and_configured_channel() {
        let edge = Advertisement::for_channel(ReleaseChannel::Edge);
        assert_eq!(edge.version.as_str(), instrukt_core::BUILD_VERSION);
        assert_eq!(edge.channel.as_str(), ReleaseChannel::Edge.as_str());
        assert_eq!(edge.protocol_version, LOCAL_PROTOCOL_VERSION);

        let default = Advertisement::default();
        assert_eq!(default.version.as_str(), instrukt_core::BUILD_VERSION);
        assert_eq!(default.channel.as_str(), ReleaseChannel::Stable.as_str());
    }
}
