//! The state database's schema: the baseline that creates it at its
//! version, and each later version's migration, oldest first. instrukt owns
//! every one; each migration moves the schema forward by one version and is
//! never edited once shipped. Tables and columns are the `state-database`
//! spec's.

use std::num::NonZeroU32;

/// One migration: a script, or a step that looks at the database first.
pub enum Migration {
    Sql(&'static str),
    Step(fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>),
}

/// A store's schema: the script that creates an empty store at the
/// `baseline` version, and the migrations of each version after it, oldest
/// first. A store below the baseline is refused; its schema version is the
/// baseline plus the count of later migrations. A stored version of 0 is a
/// store not created yet, so no baseline is 0.
#[derive(Clone, Copy)]
pub struct Schema {
    pub baseline: NonZeroU32,
    pub create: &'static str,
    pub migrations: &'static [Migration],
}

impl Schema {
    /// The schema version this build writes.
    pub fn version(&self) -> u32 {
        self.baseline.get() + self.migrations.len() as u32
    }

    /// `version` as the baseline of a schema declared as a constant, where
    /// a version of 0 fails to compile.
    pub const fn baseline(version: u32) -> NonZeroU32 {
        match NonZeroU32::new(version) {
            Some(baseline) => baseline,
            None => unreachable!(),
        }
    }
}

/// The state database's schema this build ships.
pub(super) const SCHEMA: Schema = Schema {
    baseline: Schema::baseline(45),
    create: include_str!("schema-v45.sql"),
    migrations: &[Migration::Sql("DROP TABLE company_issuers;")],
};
