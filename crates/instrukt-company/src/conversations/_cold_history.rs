//! Home-confined membership and hosting facts for cold dialogue consumers.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use instrukt_core::config::{self, Configuration, RootDocument};
use instrukt_core::home::Home;
use instrukt_core::ids::{InputId, ProjectSlug, RunId, SessionRef};
use instrukt_runner::interfaces::{
    ColdMembership, HistoryScope, HostedHistoryHome, HostedHistoryTarget, Membership,
    MembershipRevision,
};
use instrukt_runner::runtime::RuntimeStart;
use instrukt_runner::state::{self, RunnerState};
use serde::Serialize;

use super::_delivery_identity::addressed_input_id;
use super::ConversationError;
use super::envelopes::{self, Span};

#[derive(Default, Serialize)]
struct Inputs {
    inputs: BTreeSet<InputId>,
    runs: BTreeSet<RunId>,
    complete: bool,
}

struct Snapshot {
    home: PathBuf,
    scope: HistoryScope,
    revision: MembershipRevision,
    available: bool,
    members: BTreeMap<SessionRef, Inputs>,
    unknown: BTreeSet<SessionRef>,
    boundaries: BTreeMap<InputId, BTreeSet<String>>,
    run_boundaries: BTreeMap<RunId, BTreeSet<String>>,
    packets: BTreeMap<InputId, BTreeSet<String>>,
    run_packets: BTreeMap<RunId, BTreeSet<String>>,
}

impl ColdMembership for Snapshot {
    fn home(&self) -> &Path {
        &self.home
    }
    fn scope(&self) -> &HistoryScope {
        &self.scope
    }
    fn revision(&self) -> &MembershipRevision {
        &self.revision
    }

    fn session(&self, session: &SessionRef) -> Membership {
        if !self.available || self.unknown.contains(session) {
            Membership::Unavailable
        } else if self.members.contains_key(session) {
            Membership::Confirmed
        } else {
            Membership::NotMember
        }
    }

    fn input(
        &self,
        session: &SessionRef,
        input: Option<&InputId>,
        run: Option<&RunId>,
    ) -> Membership {
        if self.session(session) != Membership::Confirmed {
            return self.session(session);
        }
        let Some(known) = self.members.get(session) else {
            return Membership::Unavailable;
        };
        if input.is_some_and(|id| known.inputs.contains(id))
            || run.is_some_and(|id| known.runs.contains(id))
        {
            Membership::Confirmed
        } else if known.complete {
            Membership::NotMember
        } else {
            Membership::Unavailable
        }
    }

    fn input_text<'a>(
        &self,
        session: &SessionRef,
        input: Option<&InputId>,
        run: Option<&RunId>,
        source_text: &'a str,
    ) -> Option<&'a str> {
        if self.input(session, input, run) != Membership::Confirmed {
            return None;
        }
        let boundaries = input
            .and_then(|id| self.boundaries.get(id))
            .or_else(|| run.and_then(|id| self.run_boundaries.get(id)))?;
        let packets = input
            .and_then(|id| self.packets.get(id))
            .or_else(|| run.and_then(|id| self.run_packets.get(id)))?;
        envelopes::segment(source_text)
            .into_iter()
            .find_map(|span| match span {
                Span::Member { boundary, body, .. } if boundaries.contains(boundary) => {
                    let packet = packet_reference(source_text, body)?;
                    packets.contains(&packet).then_some(body)
                }
                _ => None,
            })
    }
}

fn packet_reference(source: &str, body: &str) -> Option<String> {
    // Both slices come from the registered parser; mask only its member-body field.
    let offset = body.as_ptr().addr().checked_sub(source.as_ptr().addr())?;
    let end = offset.checked_add(body.len())?;
    let mut packet = Vec::with_capacity(source.len().checked_sub(body.len())? + 8);
    packet.extend_from_slice(&(offset as u64).to_le_bytes());
    packet.extend_from_slice(source.get(..offset)?.as_bytes());
    packet.extend_from_slice(source.get(end..)?.as_bytes());
    Some(instrukt_runner::runtime::reference(&packet))
}

pub(crate) fn packet_for(source: &str, expected: &str) -> Option<String> {
    envelopes::segment(source)
        .into_iter()
        .find_map(|span| match span {
            Span::Member { boundary, body, .. } if boundary == expected => {
                packet_reference(source, body)
            }
            _ => None,
        })
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, ConversationError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(ConversationError::Refused(
            "company history scope document is a symbolic link".into(),
        )),
        Ok(_) => std::fs::read(path).map(Some).map_err(|error| {
            ConversationError::Refused(format!("company history scope is unreadable: {error}"))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConversationError::Refused(format!(
            "company history scope is unavailable: {error}"
        ))),
    }
}

/// The company a home's settings document names: its `company` key, a
/// valid name.
fn company_identity(settings: &[u8]) -> Option<ProjectSlug> {
    let document: serde_yaml_ng::Value = serde_yaml_ng::from_slice(settings).ok()?;
    ProjectSlug::parse(document.get("company")?.as_str()?).ok()
}

pub(super) fn scope(home: &Home) -> Result<HistoryScope, ConversationError> {
    let parent = home
        .root()
        .parent()
        .ok_or_else(|| ConversationError::Refused("history home has no parent".into()))?;
    let settings = read_optional(&parent.join(config::COMPANY_DOCUMENT))?;
    if let Some(settings) = settings {
        return company_identity(&settings)
            .map(HistoryScope::Company)
            .ok_or_else(|| {
                ConversationError::Refused("company history settings have no valid identity".into())
            });
    }
    let project = read_optional(&parent.join(config::CONFIG_FILE_NAME))?;
    match config::classify_root(project.as_deref()) {
        RootDocument::ProjectLayer {
            company_repository: true,
            ..
        } => Err(ConversationError::Refused(
            "company history settings are unavailable".into(),
        )),
        RootDocument::Unreadable(_) => Err(ConversationError::Refused(
            "history home scope is unreadable".into(),
        )),
        _ => Ok(HistoryScope::Operator),
    }
}

#[derive(Serialize)]
struct Binding {
    company: Option<String>,
    key: String,
    session: SessionRef,
    input: Option<InputId>,
    accepted: bool,
    turns_pruned: bool,
    boundary: Option<String>,
    packet: Option<String>,
}

#[derive(Serialize)]
struct Request {
    key: String,
    input: Option<InputId>,
    run: Option<RunId>,
    complete: bool,
    boundary: Option<String>,
    packet: Option<String>,
}

fn state_error(error: impl std::fmt::Display) -> ConversationError {
    ConversationError::Refused(format!(
        "company history membership is unavailable: {error}"
    ))
}

fn assemble(
    home: &Home,
    scope: HistoryScope,
    available: bool,
    bindings: Vec<Binding>,
    requests: Vec<Request>,
) -> Result<Snapshot, ConversationError> {
    let mut members = BTreeMap::<SessionRef, Inputs>::new();
    let mut unknown = BTreeSet::new();
    let mut boundaries = BTreeMap::<InputId, BTreeSet<String>>::new();
    let mut run_boundaries = BTreeMap::<RunId, BTreeSet<String>>::new();
    let mut packets = BTreeMap::<InputId, BTreeSet<String>>::new();
    let mut run_packets = BTreeMap::<RunId, BTreeSet<String>>::new();
    for binding in &bindings {
        let same_company = matches!(&scope, HistoryScope::Company(company) if binding.company.as_deref() == Some(company.as_str()));
        if !same_company || !binding.accepted {
            unknown.insert(binding.session.clone());
            continue;
        }
        let entry = members
            .entry(binding.session.clone())
            .or_insert_with(|| Inputs {
                complete: !binding.turns_pruned,
                ..Inputs::default()
            });
        entry.complete &= !binding.turns_pruned;
        if let Some(input) = &binding.input {
            entry.inputs.insert(input.clone());
            if let Some(boundary) = &binding.boundary {
                boundaries
                    .entry(input.clone())
                    .or_default()
                    .insert(boundary.clone());
            }
            if let Some(packet) = &binding.packet {
                packets
                    .entry(input.clone())
                    .or_default()
                    .insert(packet.clone());
            }
        } else {
            entry.complete = false;
        }
        for request in requests.iter().filter(|request| request.key == binding.key) {
            entry.complete &= request.complete;
            if let Some(input) = &request.input {
                entry.inputs.insert(input.clone());
                if let Some(boundary) = &request.boundary {
                    boundaries
                        .entry(input.clone())
                        .or_default()
                        .insert(boundary.clone());
                }
                if let Some(packet) = &request.packet {
                    packets
                        .entry(input.clone())
                        .or_default()
                        .insert(packet.clone());
                }
            }
            if let Some(run) = &request.run {
                entry.runs.insert(run.clone());
                if let Some(boundary) = &request.boundary {
                    run_boundaries
                        .entry(run.clone())
                        .or_default()
                        .insert(boundary.clone());
                }
                if let Some(packet) = &request.packet {
                    run_packets
                        .entry(run.clone())
                        .or_default()
                        .insert(packet.clone());
                }
            }
        }
    }
    let reference = instrukt_runner::runtime::reference(&serde_json::to_vec(&(
        home.root(),
        &scope,
        available,
        &bindings,
        &requests,
    ))?);
    Ok(Snapshot {
        home: home.root().into(),
        scope,
        revision: MembershipRevision::new(reference),
        available,
        members,
        unknown,
        boundaries,
        run_boundaries,
        packets,
        run_packets,
    })
}

pub(super) fn membership(home: &Home) -> Result<Arc<dyn ColdMembership>, ConversationError> {
    let scope = scope(home)?;
    let HistoryScope::Company(company) = &scope else {
        return Ok(Arc::new(assemble(
            home,
            scope,
            true,
            Vec::new(),
            Vec::new(),
        )?));
    };
    let records = RunnerState::new(&home.opened(instrukt_core::home::Opening::Quiet)).read(|conn, path| {
        let mut query = conn.prepare(
            "SELECT c.company,c.semantic_key,c.session,coalesce(b.request,c.request),1,c.turns_pruned
             FROM connected_conversations c LEFT JOIN runtime_bindings b ON b.semantic_key=c.semantic_key AND b.session=c.session WHERE c.session IS NOT NULL
             UNION SELECT c.company,b.semantic_key,b.session,b.request,b.accepted,coalesce(c.turns_pruned,0)
             FROM runtime_bindings b LEFT JOIN connected_conversations c ON c.semantic_key=b.semantic_key WHERE b.kind='conversation' AND b.session IS NOT NULL
             UNION SELECT c.company,g.semantic_key,g.session,g.request,g.accepted,coalesce(c.turns_pruned,0)
             FROM runtime_generations g LEFT JOIN connected_conversations c ON c.semantic_key=g.semantic_key LEFT JOIN runtime_bindings b ON b.runtime=g.runtime AND b.semantic_key=g.semantic_key WHERE g.session IS NOT NULL AND (c.company IS NOT NULL OR b.kind='conversation' OR b.kind IS NULL) ORDER BY 2,3,4,1,5,6"
        ).map_err(state::sql(path))?;
        let bindings = query.query_map([], |row| Ok((row.get::<_,Option<String>>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,bool>(4)?,row.get::<_,i32>(5)? != 0))).map_err(state::sql(path))?
            .collect::<Result<Vec<_>,_>>().map_err(state::sql(path))?;
        let mut query = conn.prepare(
            "SELECT c.semantic_key,t.conversation,t.message,t.boundary,t.dispatch_command_id,t.observed_run_id,t.retry_count,t.packet_ref
             FROM connected_conversations c JOIN conversation_turns t ON t.company=c.company AND t.connector=c.connector
             WHERE c.company=?1 AND (t.dispatch_command_id IS NOT NULL OR t.observed_run_id IS NOT NULL OR t.retry_count > 0) AND
             ((c.session_scope='conversation' AND c.conversation=t.conversation) OR (c.session_scope='company' AND NOT EXISTS(SELECT 1 FROM connected_conversations own WHERE own.company=t.company AND own.connector=t.connector AND own.conversation=t.conversation AND own.session_scope='conversation')))
             ORDER BY c.semantic_key,t.conversation,t.message"
        ).map_err(state::sql(path))?;
        let requests = query.query_map([company.as_str()], |row| Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,Option<String>>(3)?,row.get::<_,Option<String>>(4)?,row.get::<_,Option<String>>(5)?,row.get::<_,u32>(6)?,row.get::<_,Option<String>>(7)?))).map_err(state::sql(path))?
            .collect::<Result<Vec<_>,_>>().map_err(state::sql(path))?;
        Ok((bindings,requests))
    })?;
    let Some((raw_bindings, raw_requests)) = records else {
        return Ok(Arc::new(assemble(
            home,
            scope,
            false,
            Vec::new(),
            Vec::new(),
        )?));
    };
    let mut bindings = Vec::new();
    for (company, key, session, request, accepted, turns_pruned) in raw_bindings {
        let request = request
            .as_deref()
            .map(serde_json::from_str::<RuntimeStart>)
            .transpose()?;
        let boundary = request.as_ref().and_then(|request| {
            envelopes::segment(&request.brief)
                .into_iter()
                .find_map(|span| match span {
                    Span::Member { boundary, .. } => Some(boundary.to_owned()),
                    _ => None,
                })
        });
        let packet = request.as_ref().and_then(|request| {
            boundary
                .as_deref()
                .and_then(|boundary| packet_for(&request.brief, boundary))
        });
        let input = request
            .and_then(|request| request.native_launch)
            .map(|launch| InputId::parse(&launch.command_id).map_err(state_error))
            .transpose()?;
        bindings.push(Binding {
            company,
            key,
            session: SessionRef::parse(&session).map_err(state_error)?,
            input,
            accepted,
            turns_pruned,
            boundary,
            packet,
        });
    }
    let mut requests = Vec::new();
    for (key, conversation, message, boundary, dispatch, run, retries, packet) in raw_requests {
        let input = match dispatch {
            Some(id) => Some(InputId::parse(&id).map_err(state_error)?),
            None => boundary
                .as_deref()
                .map(|boundary| addressed_input_id(&key, &conversation, &message, boundary))
                .transpose()?
                .map(|id| InputId::parse(&id).map_err(state_error))
                .transpose()?,
        };
        requests.push(Request {
            key,
            complete: input.is_some() && retries == 0,
            input,
            run: run
                .map(|id| RunId::parse(&id).map_err(state_error))
                .transpose()?,
            boundary,
            packet,
        });
    }
    Ok(Arc::new(assemble(home, scope, true, bindings, requests)?))
}

fn confined(home: &Home, company: &ProjectSlug) -> Result<Home, ConversationError> {
    let directory = home.company_dir(company);
    let proposed = Home::at_user_home(directory.clone());
    for path in [&directory, proposed.root()] {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(ConversationError::Refused(
                    "hosted company history location is a symbolic link".into(),
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(state_error(error)),
        }
    }
    let root = home.companies_dir().canonicalize().map_err(state_error)?;
    let located = directory.canonicalize().map_err(state_error)?;
    if !located.starts_with(root) {
        return Err(ConversationError::Refused(
            "hosted company history is outside its catalog".into(),
        ));
    }
    if !proposed.state_dir().starts_with(&located) {
        return Err(ConversationError::Refused(
            "hosted history state is outside its company home".into(),
        ));
    }
    let quiet = home.opened(instrukt_core::home::Opening::Quiet);
    Configuration::load_company(&quiet, company)?;
    Ok(Home::at_user_home(located).opened(instrukt_core::home::Opening::Quiet))
}

pub(super) fn hosted(home: &Home) -> Result<Vec<HostedHistoryHome>, ConversationError> {
    if scope(home)? != HistoryScope::Operator {
        return Err(ConversationError::Refused(
            "hosted company history is available only from the operator environment".into(),
        ));
    }
    let mut result = Vec::new();
    for (company, unavailable) in config::company_folders(home)? {
        let target = match unavailable {
            Some(_) => HostedHistoryTarget::Unavailable("company home is unavailable".into()),
            None => {
                match confined(home, &company) {
                    Ok(home) => HostedHistoryTarget::Available(home),
                    Err(error) => {
                        tracing::warn!(event="company_history_home_unavailable",%company,%error);
                        HostedHistoryTarget::Unavailable("company history home is unavailable; inspect its host-side configuration".into())
                    }
                }
            }
        };
        result.push(HostedHistoryHome { company, target });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use instrukt_core::home::Home;
    use instrukt_core::ids::{InputId, ProjectSlug, SessionRef};
    use instrukt_runner::interfaces::{ColdMembership, HistoryScope, Membership};

    use super::super::_delivery_identity::addressed_input_id;
    use super::super::envelopes::{self, MemberEnvelope};
    use super::{Binding, assemble, packet_for};

    fn bound(session: &str, input: Option<&str>, accepted: bool) -> Binding {
        Binding {
            company: Some("acme".into()),
            key: "conversation".into(),
            session: SessionRef::parse(session).unwrap(),
            input: input.map(|id| InputId::parse(id).unwrap()),
            accepted,
            turns_pruned: false,
            boundary: None,
            packet: None,
        }
    }

    #[test]
    fn a_retired_generation_keeps_its_addressed_input_membership() {
        let directory = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(directory.path().into());
        let snapshot = assemble(
            &home,
            HistoryScope::Company(ProjectSlug::parse("acme").unwrap()),
            true,
            vec![
                bound("t3:current", Some("current-input"), true),
                bound("t3:retired", Some("retired-input"), true),
            ],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            snapshot.input(
                &SessionRef::parse("t3:retired").unwrap(),
                Some(&InputId::parse("retired-input").unwrap()),
                None
            ),
            Membership::Confirmed
        );
    }

    #[test]
    fn missing_historical_input_evidence_is_unavailable() {
        let directory = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(directory.path().into());
        let snapshot = assemble(
            &home,
            HistoryScope::Company(ProjectSlug::parse("acme").unwrap()),
            true,
            vec![bound("t3:retired", None, true)],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            snapshot.input(
                &SessionRef::parse("t3:retired").unwrap(),
                Some(&InputId::parse("unknown-input").unwrap()),
                None
            ),
            Membership::Unavailable
        );
    }

    #[test]
    fn a_missing_store_does_not_establish_nonmembership() {
        let directory = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(directory.path().into());
        let snapshot = assemble(
            &home,
            HistoryScope::Company(ProjectSlug::parse("acme").unwrap()),
            false,
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            snapshot.session(&SessionRef::parse("t3:unknown").unwrap()),
            Membership::Unavailable
        );
    }

    #[test]
    fn unaccepted_binding_evidence_does_not_establish_membership() {
        let directory = instrukt_core::fsx::temp_dir(&tempfile::Builder::new()).unwrap();
        let home = Home::at_user_home(directory.path().into());
        let snapshot = assemble(
            &home,
            HistoryScope::Company(ProjectSlug::parse("acme").unwrap()),
            true,
            vec![bound("t3:pending", Some("input"), false)],
            Vec::new(),
        )
        .unwrap();
        assert_eq!(
            snapshot.session(&SessionRef::parse("t3:pending").unwrap()),
            Membership::Unavailable
        );
    }

    #[test]
    fn changing_a_recorded_delivery_boundary_changes_its_input_identity() {
        let first = addressed_input_id(
            "key",
            "conversation",
            "message",
            "11111111111111111111111111111111",
        )
        .unwrap();
        let next = addressed_input_id(
            "key",
            "conversation",
            "message",
            "22222222222222222222222222222222",
        )
        .unwrap();
        assert_ne!(first, next);
    }

    fn member_packet(body: &str) -> String {
        envelopes::member(&MemberEnvelope {
            connector: "chat",
            conversation: "conversation",
            member: "member",
            email: None,
            is_admin: false,
            is_direct: true,
            at: Some("2026-01-01T00:00:00Z".parse().unwrap()),
            token: "11111111111111111111111111111111",
            text: body,
        })
    }

    #[test]
    fn editing_the_member_body_preserves_its_packet_identity() {
        let first = member_packet("First request.");
        let changed = member_packet("Edited request.");
        let first = packet_for(&first, "11111111111111111111111111111111");
        let changed = packet_for(&changed, "11111111111111111111111111111111");
        assert!(first.is_some());
        assert_eq!(first, changed);
    }

    #[test]
    fn editing_outside_the_member_body_invalidates_its_packet_identity() {
        let first = member_packet("Request.");
        let changed = format!("Unknown prefix.\n{first}");
        let first = packet_for(&first, "11111111111111111111111111111111");
        let changed = packet_for(&changed, "11111111111111111111111111111111");
        assert!(first.is_some());
        assert_ne!(first, changed);
    }
}
