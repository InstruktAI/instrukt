//! Inputs and effects of an admitted state database upgrade.

use std::collections::BTreeMap;

use super::{
    CredentialInventory, PacketRefFn, StateCredentialKey, StateMigrationContext, Store, StoreDb,
    StoreError,
};

/// Steps crossed by the version pair returned by [`Store::pending`].
#[derive(Clone, Copy)]
pub struct StateUpgrade {
    read_back: bool,
    credentials: bool,
}

impl StateUpgrade {
    pub fn new(found: u32, known: u32) -> Self {
        let steps = found + 1..=known;
        Self {
            read_back: steps.contains(&51),
            credentials: steps.contains(&56),
        }
    }

    /// The connector store must be copied and then read before taking the writer.
    pub fn needs_read_back(self) -> bool {
        self.read_back
    }

    pub fn needs_credentials(self) -> bool {
        self.credentials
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
