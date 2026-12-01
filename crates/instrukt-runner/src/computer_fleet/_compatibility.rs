//! What a computer advertises of itself to the fleet and what it may be
//! asked to honour (`project/instrukt/spec/feature/runner/
//! computer-fleet-compatibility`): its wire protocol version, its capability
//! identifiers, and the bounds every peer-supplied value is read within.
//! Every value read from a peer passes through one of the parsers here.

use serde::{Deserialize, Serialize};

/// The fleet wire protocol this build speaks. Peers on another protocol
/// refuse each other's coordinated requests.
pub const LOCAL_PROTOCOL_VERSION: u32 = 1;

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

/// Whether `value` is 1 to `max` bytes, each `allowed`.
fn bounded(value: &str, max: usize, allowed: impl Fn(u8) -> bool) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(allowed)
}

/// Printable ASCII, space included.
fn printable(byte: u8) -> bool {
    (b' '..=b'~').contains(&byte)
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
    /// Whether this advertisement lists `capability`.
    pub fn lists(&self, capability: &Capability) -> bool {
        self.capabilities.contains(capability)
    }
}

impl Default for Advertisement {
    /// This build's advertisement on the `stable` channel, until the
    /// machine's configured channel is passed in its place.
    fn default() -> Self {
        Self {
            version: VersionString(env!("CARGO_PKG_VERSION").to_owned()),
            channel: ChannelToken("stable".to_owned()),
            protocol_version: LOCAL_PROTOCOL_VERSION,
            capabilities: LOCAL_CAPABILITIES
                .iter()
                .map(|capability| Capability((*capability).to_owned()))
                .collect(),
        }
    }
}
