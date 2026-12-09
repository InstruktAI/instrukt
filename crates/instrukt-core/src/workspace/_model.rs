use std::{fmt, num::NonZeroU64, path::PathBuf, str::FromStr};

use jiff::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};

use crate::ids::ProjectSlug;

use super::{
    _sources::{SourceRecord, merge_source, validate_sources},
    Error,
};

pub(super) const SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "project",
    rename_all = "lowercase",
    deny_unknown_fields
)]
pub enum Scope {
    Global,
    Project(ProjectSlug),
}

impl Scope {
    pub(super) fn relative(&self) -> PathBuf {
        match self {
            Self::Global => PathBuf::from("global"),
            Self::Project(project) => PathBuf::from("project").join(project.as_str()),
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.relative().display().fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Active,
    Archived,
}

impl Status {
    pub const ALL: &'static [Self] = &[Self::Active, Self::Archived];
    pub const fn name(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Archived => "archived",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Status {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        Self::ALL
            .iter()
            .copied()
            .find(|status| status.name() == value)
            .ok_or_else(|| Error::Input("invalid workspace status".into()))
    }
}

#[derive(Debug, Clone, Copy)]
pub enum StatusFilter {
    All,
    Only(Status),
}

impl StatusFilter {
    pub const ALL: &'static [Self] = &[
        Self::Only(Status::Active),
        Self::Only(Status::Archived),
        Self::All,
    ];
    pub const fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Only(status) => status.name(),
        }
    }
}
impl Default for StatusFilter {
    fn default() -> Self {
        Self::Only(Status::Active)
    }
}
impl fmt::Display for StatusFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
impl FromStr for StatusFilter {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        if value == "all" {
            Ok(Self::All)
        } else {
            value.parse().map(Self::Only)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Tag(String);

impl Tag {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let normalized = value
            .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
            .to_ascii_lowercase();
        if normalized.is_empty()
            || !normalized
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(Error::Input(
                "invalid tag; use lowercase ASCII kebab-case".into(),
            ));
        }
        Ok(Self(normalized))
    }
}
impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Tag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        let tag = Self::parse(&raw).map_err(serde::de::Error::custom)?;
        if tag.0 != raw {
            return Err(serde::de::Error::custom("stored tag is not canonical"));
        }
        Ok(tag)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct Repository(String);

impl Repository {
    pub fn parse(value: &str) -> Result<Self, Error> {
        let parts: Vec<_> = value.split('/').collect();
        if parts.len() != 3
            || parts.iter().any(|part| {
                part.is_empty()
                    || matches!(*part, "." | "..")
                    || part
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | ':'))
            })
        {
            return Err(Error::Input(
                "invalid repository; use a path-safe host/owner/repository triple without a scheme"
                    .into(),
            ));
        }
        Ok(Self(value.to_owned()))
    }
}
impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for Repository {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::parse(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Default)]
pub struct Init {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub repos: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Update {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: Option<Status>,
    pub tags: Vec<String>,
    pub untags: Vec<String>,
    pub repos: Vec<String>,
    pub unrepos: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "Wire")]
pub struct Metadata {
    schema_version: u32,
    title: String,
    summary: String,
    status: Status,
    tags: Vec<Tag>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    repos: Vec<Repository>,
    revisions: NonZeroU64,
    created_at: Timestamp,
    updated_at: Timestamp,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sources: Vec<SourceRecord>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema_version: u32,
    title: String,
    summary: String,
    status: Status,
    tags: Vec<Tag>,
    #[serde(default)]
    repos: Vec<Repository>,
    revisions: NonZeroU64,
    created_at: Timestamp,
    updated_at: Timestamp,
    #[serde(default)]
    sources: Vec<SourceRecord>,
}

impl TryFrom<Wire> for Metadata {
    type Error = Error;
    fn try_from(wire: Wire) -> Result<Self, Error> {
        Self {
            schema_version: wire.schema_version,
            title: wire.title,
            summary: wire.summary,
            status: wire.status,
            tags: wire.tags,
            repos: wire.repos,
            revisions: wire.revisions,
            created_at: wire.created_at,
            updated_at: wire.updated_at,
            sources: wire.sources,
        }
        .validate()
    }
}

pub(super) fn ordered<T: Ord>(values: &[T]) -> bool {
    values.windows(2).all(|pair| pair[0] < pair[1])
}
pub(super) fn canonical<T: Ord>(mut values: Vec<T>) -> Vec<T> {
    values.sort();
    values.dedup();
    values
}

pub(super) struct MigratedMetadata {
    pub title: String,
    pub summary: String,
    pub status: Status,
    pub tags: Vec<Tag>,
    pub repos: Vec<Repository>,
    pub revisions: NonZeroU64,
    pub sources: Vec<SourceRecord>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Metadata {
    pub(super) fn from_migrated(fields: MigratedMetadata) -> Result<Self, Error> {
        Self {
            schema_version: SCHEMA_VERSION,
            title: fields.title,
            summary: fields.summary,
            status: fields.status,
            tags: fields.tags,
            repos: fields.repos,
            revisions: fields.revisions,
            created_at: fields.created_at,
            updated_at: fields.updated_at,
            sources: fields.sources,
        }
        .validate()
    }

    fn validate(self) -> Result<Self, Error> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(Error::Input(format!(
                "unsupported schema version {}",
                self.schema_version
            )));
        }
        for (field, value) in [("title", &self.title), ("summary", &self.summary)] {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(Error::Input(format!(
                    "{field} must be a non-empty single line"
                )));
            }
        }
        if !ordered(&self.tags) || !ordered(&self.repos) {
            return Err(Error::Input(
                "stored sets must be sorted and deduplicated".into(),
            ));
        }
        validate_sources(&self.sources)?;
        if self.updated_at < self.created_at {
            return Err(Error::Input("updated_at precedes created_at".into()));
        }
        Ok(self)
    }

    pub(super) fn create(input: Init, now: Timestamp) -> Result<Self, Error> {
        let (Some(title), Some(summary)) = (input.title, input.summary) else {
            return Err(Error::Input(
                "creating a workspace requires --title and --summary".into(),
            ));
        };
        Self {
            schema_version: SCHEMA_VERSION,
            title,
            summary,
            status: Status::Active,
            tags: canonical(
                input
                    .tags
                    .iter()
                    .map(|tag| Tag::parse(tag))
                    .collect::<Result<_, _>>()?,
            ),
            repos: canonical(
                input
                    .repos
                    .iter()
                    .map(|repo| Repository::parse(repo))
                    .collect::<Result<_, _>>()?,
            ),
            revisions: NonZeroU64::MIN,
            created_at: now,
            updated_at: now,
            sources: Vec::new(),
        }
        .validate()
    }

    pub(super) fn update(mut self, input: Update, now: Timestamp) -> Result<Self, Error> {
        if let Some(title) = input.title {
            self.title = title;
        }
        if let Some(summary) = input.summary {
            self.summary = summary;
        }
        if let Some(status) = input.status {
            self.status = status;
        }
        self.tags.extend(
            input
                .tags
                .iter()
                .map(|tag| Tag::parse(tag))
                .collect::<Result<Vec<_>, _>>()?,
        );
        let untags = input
            .untags
            .iter()
            .map(|tag| Tag::parse(tag))
            .collect::<Result<Vec<_>, _>>()?;
        self.tags.retain(|tag| !untags.contains(tag));
        self.tags = canonical(self.tags);
        self.repos.extend(
            input
                .repos
                .iter()
                .map(|repo| Repository::parse(repo))
                .collect::<Result<Vec<_>, _>>()?,
        );
        let unrepos = input
            .unrepos
            .iter()
            .map(|repo| Repository::parse(repo))
            .collect::<Result<Vec<_>, _>>()?;
        self.repos.retain(|repo| !unrepos.contains(repo));
        self.repos = canonical(self.repos);
        self.revisions = self.revisions.checked_add(1).ok_or_else(|| {
            Error::Input("revision counter overflow; metadata was preserved".into())
        })?;
        self.updated_at = now;
        self.validate()
    }

    pub(super) fn record_source(
        mut self,
        entry: SourceRecord,
        now: Timestamp,
    ) -> Result<Self, Error> {
        merge_source(&mut self.sources, entry);
        self.revisions = self.revisions.checked_add(1).ok_or_else(|| {
            Error::Input("revision counter overflow; metadata was preserved".into())
        })?;
        self.updated_at = now;
        self.validate()
    }

    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn status(&self) -> Status {
        self.status
    }
    pub fn tags(&self) -> &[Tag] {
        &self.tags
    }
    pub fn repos(&self) -> &[Repository] {
        &self.repos
    }
    pub fn sources(&self) -> &[SourceRecord] {
        &self.sources
    }
}
