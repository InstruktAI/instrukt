//! Inputs and effects of an admitted state database upgrade.

use std::collections::BTreeMap;

use crate::home::Home;

use super::{
    CredentialInventory, PacketRefFn, StateCredentialKey, StateDbError, StateMigrationContext,
    Store, StoreDb, StoreError,
};

/// Steps crossed by the version pair returned by [`Store::pending`].
#[derive(Clone, Copy)]
pub struct StateUpgrade {
    read_back: bool,
    credentials: bool,
    retires_task_preferences: bool,
}

impl StateUpgrade {
    /// First schema that protects stored credentials.
    pub const CREDENTIAL_SCHEMA: u32 = 56;

    pub fn new(found: u32, known: u32) -> Self {
        let crosses = |version| found < version && version <= known;
        Self {
            read_back: crosses(51),
            credentials: crosses(Self::CREDENTIAL_SCHEMA),
            retires_task_preferences: crosses(57),
        }
    }

    /// The connector store must be copied and then read before taking the writer.
    pub fn needs_read_back(self) -> bool {
        self.read_back
    }

    pub fn needs_credentials(self) -> bool {
        self.credentials
    }

    /// Operator guidance for steps that actually committed, including on partial failure.
    pub fn completion_notice(self) -> Option<&'static str> {
        self.retires_task_preferences.then_some(
            "Task model preferences retired. New starts and later firings use the role even when task text names a provider. Existing sessions keep their selection.",
        )
    }

    /// Resolve the machine key before backup and writer acquisition. An
    /// existing envelope must never cause a replacement key to be generated.
    pub fn credential_key(
        home: &Home,
        live: CredentialInventory,
        earlier: CredentialInventory,
    ) -> Result<Option<StateCredentialKey>, StateDbError> {
        if live.has_envelopes() || earlier.has_envelopes() {
            StateCredentialKey::load(home).map(Some)
        } else if live.has_plaintext() || earlier.has_plaintext() {
            StateCredentialKey::ensure(home).map(Some)
        } else {
            Ok(None)
        }
    }

    /// Apply the admitted steps under the store writer and reclaim plaintext
    /// pages before releasing it. Company input has already been read.
    pub fn migrate(
        self,
        store: &Store,
        legacy_read_back_watermarks: BTreeMap<(String, String), i64>,
        packet_ref: &PacketRefFn<'_>,
        state_key: Option<&StateCredentialKey>,
        live: CredentialInventory,
    ) -> Result<(), StoreError> {
        if !self.credentials && !self.read_back {
            return StoreDb::open_migrating(store).map(drop);
        }
        let context = StateMigrationContext {
            legacy_read_back_watermarks,
            packet_ref: self.read_back.then_some(packet_ref),
            state_key,
        };
        let mut db = StoreDb::open_migrating_with(store, &context)?;
        if live.has_plaintext() {
            db.reclaim_truncate()?;
        }
        Ok(())
    }
}
