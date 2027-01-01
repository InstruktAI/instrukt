//! Reflection of local items to GitHub (`github-record`): the local
//! record is the one authority, and GitHub shows it one way — the issue,
//! its output labels, the native artifacts, the pull request and its
//! reviews, and the board. Nothing read from GitHub changes the record
//! except people's controls on the issue (`/instrukt` commands and the
//! `hold` label), which the session applies once each. Retries recognize
//! writes that already landed: an issue by the identity its body names, an
//! artifact version by its digest, a review by its body and commit.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use instrukt_core::config::BoardRef;
use instrukt_runner::sources::{CANONICAL_REMOTE, INTEGRATE_BRANCH};

use super::_envelope::{self, TODO_LABEL};
use super::_github::{Fetched, GitHub, GitHubError};
use super::_model::{TodoRecord, digest_of};
use super::_store::{IssueRef, KeptRefusal, LocalItem, ReflectionState, RefusedTarget};
use crate::evidence::{StampFact, TodoStatus};

/// What a read of a changed issue found: the issue snapshot whose `ETag` is
/// kept on `reflection.etag` once every `on-hold` label action and output-label
/// check has settled.
pub(crate) struct IssueRead {
    pub number: u64,
    pub issue: Value,
}

/// Reads the item's issue metadata for `on-hold` label controls and output-label
/// drift via a conditional request (`If-None-Match` on `reflection.etag`).
/// A gone issue leaves the item to be reflected again by the next flush.
pub(crate) fn read_issue(
    gh: &GitHub,
    reflection: &mut ReflectionState,
) -> Result<Option<IssueRead>, GitHubError> {
    let Some(issue) = reflection.issue else {
        return Ok(None);
    };
    let (body, etag) = match gh.get(
        &format!("/issues/{}", issue.number),
        reflection.etag.as_deref(),
    ) {
        Ok(Fetched::NotModified) => return Ok(None),
        Ok(Fetched::Fresh { body, etag }) => (body, etag),
        Err(GitHubError::NotFound { .. }) => {
            // The issue is gone; the next flush reflects the item again.
            *reflection = ReflectionState {
                pending: true,
                ..ReflectionState::default()
            };
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    reflection.etag = etag;
    Ok(Some(IssueRead {
        number: issue.number,
        issue: body,
    }))
}

/// The events of `issue` from the stored position on, as (page, event)
/// in order: from the stored page while it still holds the last event
/// read, else once in full from the first page.
pub(crate) fn read_events(
    gh: &GitHub,
    issue: IssueRef,
    reflection: &ReflectionState,
) -> Result<Vec<(u64, Value)>, GitHubError> {
    use super::_positions::{EVENTS_PAGE, resumes_at};
    let read_page = |page: u64| -> Result<Vec<Value>, GitHubError> {
        let path = format!(
            "/issues/{}/events?per_page={EVENTS_PAGE}&page={page}",
            issue.number
        );
        match gh.read(&path)? {
            Value::Array(events) => Ok(events),
            _ => Err(GitHubError::Decode {
                path,
                message: "expected a list".to_owned(),
            }),
        }
    };
    let mut page = reflection.events_page.unwrap_or(1).max(1);
    let mut events = read_page(page)?;
    let ids: Vec<u64> = events.iter().filter_map(|e| e["id"].as_u64()).collect();
    if !resumes_at(page, &ids, reflection.events_last) {
        page = 1;
        events = read_page(page)?;
    }
    let mut read = Vec::new();
    loop {
        let full = events.len() as u64 >= EVENTS_PAGE;
        read.extend(events.into_iter().map(|event| (page, event)));
        if !full {
            return Ok(read);
        }
        page += 1;
        events = read_page(page)?;
    }
}

/// The bidirectional label applied while a todo waits on human
/// irreversibility sign-off (`github-record`, `needs-sign-off`).
pub(crate) const NEEDS_SIGN_OFF_LABEL: &str = "needs-sign-off";

/// Options passed from [`super::_reflection_session::ReflectionSession::flush_pass`]
/// into [`flush`] for one reflected item.
pub(crate) struct FlushOptions<'a> {
    pub board: Option<&'a BoardRef>,
    pub needs_you: bool,
    pub irreversible_sign_off: bool,
    pub waiting_sign_off: bool,
    pub preserve_remote_bidirectional_labels: bool,
    pub sign_off_sync_owed: bool,
    pub native_sync_owed: bool,
    /// [`pull_request_due`] as the pass found it.
    pub pull_request_due: bool,
    pub orchestrator_link: Option<&'a str>,
    pub native: super::_native_issue::NativeFlushContext<'a>,
}

/// Writes the item's pending changes to GitHub: its issue, any artifact
/// versions not yet uploaded, native Issue Type and relationship links, and
/// one final issue presentation update; then the linked pull request and the
/// board. No comment is read or written: the record lives on this computer only.
pub(crate) fn flush(
    gh: &GitHub,
    item: &mut LocalItem,
    root: &std::path::Path,
    base: &str,
    opts: &mut FlushOptions<'_>,
) -> Result<(), GitHubError> {
    if item.reflection.pending || opts.sign_off_sync_owed || opts.native_sync_owed {
        // Create new issues without speculative fallback kind labels or
        // relationship lines; reconcile native state first, then compose one
        // final presentation from the confirmed/refused outcomes.
        let create_fields = _envelope::issue_with_orchestrator_link(
            &item.record,
            opts.irreversible_sign_off,
            opts.orchestrator_link,
            &_envelope::NativePresentation::default(),
        );
        let issue_newly_bound = item.reflection.issue.is_none();
        let Some(mut issue) = ensure_issue(gh, item, &create_fields)? else {
            // GitHub refused the issue itself: kept with its reason, and
            // not sent again until the record changes it.
            item.reflection.pending = false;
            return Ok(());
        };
        if item.reflection.pending && !opts.preserve_remote_bidirectional_labels {
            upload_artifacts(gh, item, issue, issue_newly_bound)?;
        }
        let snapshot = gh.read(&format!("/issues/{}", issue.number))?;
        let native_result = super::_native_issue::reconcile_native(
            gh,
            &item.record,
            &mut item.reflection.native_issue,
            &mut issue,
            &snapshot,
            opts.native.catalog,
            opts.native.validated,
        );
        item.reflection.issue = Some(issue);
        let presentation = super::_native_issue::presentation_for(
            &item.record,
            &item.reflection.native_issue,
            opts.native.catalog,
        );
        let mut fields = _envelope::issue_with_orchestrator_link(
            &item.record,
            opts.irreversible_sign_off,
            opts.orchestrator_link,
            &presentation,
        );
        fields.labels = merge_issue_labels(
            fields.labels,
            &snapshot,
            opts.preserve_remote_bidirectional_labels,
        );
        let presentation_differs = presentation_differs_from_snapshot(&fields, &snapshot);
        // Set `pending` before propagating a partial native failure or running
        // the final presentation PATCH so an interrupted presentation update
        // stays owed even once all native effects have already converged.
        if presentation_differs {
            item.reflection.pending = true;
        }
        native_result?;
        if item.reflection.pending || opts.sign_off_sync_owed || presentation_differs {
            item.reflection.pending = true;
            let path = format!("/issues/{}", issue.number);
            let body = fields.update_json();
            let sent = send(
                &mut item.reflection,
                RefusedTarget::Issue,
                request_identity("PATCH", &path, &body, None),
                || gh.patch(&path, &body),
            )?;
            item.reflection.etag = None;
            let deferred_artifacts = opts.preserve_remote_bidirectional_labels
                && item
                    .record
                    .artifacts
                    .iter()
                    .any(|artifact| artifact.versions.iter().any(|v| v.remote.is_none()));
            item.reflection.pending = deferred_artifacts;
            item.reflection.failure = None;
            if matches!(sent, Sent::Accepted(_)) {
                item.reflection.remote_revision = Some(item.record.revision);
                if !opts.preserve_remote_bidirectional_labels {
                    item.reflection.sign_off_reflected = opts.waiting_sign_off;
                }
            }
        } else {
            item.reflection.failure = None;
        }
        tracing::debug!(
            event = "work_reflected",
            todo = %item.record.slug,
            issue = issue.number,
            revision = item.record.revision,
            "work record reflected"
        );
    }
    if opts.pull_request_due
        && let Some(issue) = item.reflection.issue
    {
        reflect_pull_request(gh, item, issue, root, base)?;
    }
    if let (Some(board), Some(issue)) = (opts.board, item.reflection.issue) {
        reflect_board(gh, board, item, issue, opts.needs_you)?;
    }
    Ok(())
}

/// A board's identity as membership records it: `<owner>/<number>`.
fn board_key(board: &BoardRef) -> String {
    format!("{}/{}", board.owner, board.number)
}

/// The values instrukt writes to a todo's card, as kept in
/// `board_status`: its `Record status`, and whether `Needs you` is set.
/// Compared for equality only.
fn card(record: &TodoRecord, needs_you: bool) -> String {
    let status = _envelope::record_status(record).as_str();
    if needs_you {
        format!("{status}, needs you")
    } else {
        status.to_owned()
    }
}

/// The identity of putting `card` for `issue` on `board`.
fn card_identity(board: &BoardRef, issue: IssueRef, card: &str) -> String {
    digest_of(&format!("{}\n{}\n{card}", board_key(board), issue.id))
        .as_str()
        .to_owned()
}

/// Whether `item`'s card on `board` is owed a write: it is not on that
/// board yet, its last board update failed, or what the record gives differs
/// from what was last written (`github-record`, the board is a display). A
/// card GitHub answered it cannot find is owed again only at a `sweep`.
pub(crate) fn card_owed(item: &LocalItem, board: &BoardRef, needs_you: bool, sweep: bool) -> bool {
    let reflection = &item.reflection;
    if !sweep
        && reflection.issue.is_some_and(|issue| {
            let identity = card_identity(board, issue, &card(&item.record, needs_you));
            refused_before(&reflection.refusals, &RefusedTarget::Card, &identity)
        })
    {
        return false;
    }
    reflection.board_item.is_none()
        || reflection.board_failure.is_some()
        || reflection.board.as_deref() != Some(board_key(board).as_str())
        || reflection.board_status.as_deref() != Some(card(&item.record, needs_you).as_str())
}

/// Puts the issue on the board with the record's status. A failure is kept
/// for the next attempt ([`card_owed`]) and never blocks the issue or the
/// record; only a GitHub that stopped answering ends the command's reflection.
fn reflect_board(
    gh: &GitHub,
    board: &BoardRef,
    item: &mut LocalItem,
    issue: IssueRef,
    needs_you: bool,
) -> Result<(), GitHubError> {
    let status = _envelope::record_status(&item.record).as_str();
    let attempt = (|| {
        let content = gh.read(&format!("/issues/{}", issue.number))?["node_id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| GitHubError::Decode {
                path: format!("/issues/{}", issue.number),
                message: "an issue without a node id".to_owned(),
            })?;
        let account = gh.for_role(None, instrukt_core::github::Operation::Board);
        super::_board::reflect(&account, board, &content, status, needs_you)
    })();
    let refusals = &mut item.reflection.refusals;
    refusals.retain(|kept| kept.target != RefusedTarget::Card);
    if let Err(err) = &attempt
        && err.is_absence()
    {
        refusals.push(KeptRefusal {
            target: RefusedTarget::Card,
            identity: card_identity(board, issue, &card(&item.record, needs_you)),
            detail: err.to_string(),
        });
    }
    match attempt {
        Ok(board_item) => {
            item.reflection.board_item = Some(board_item);
            item.reflection.board = Some(board_key(board));
            item.reflection.board_status = Some(card(&item.record, needs_you));
            item.reflection.board_failure = None;
            Ok(())
        }
        Err(
            err @ (GitHubError::RateLimited { .. }
            | GitHubError::Unreachable(_)
            | GitHubError::TransportInterrupted(_)
            | GitHubError::App(
                instrukt_core::github::AppError::RateLimited { .. }
                | instrukt_core::github::AppError::Unreachable,
            )),
        ) => {
            item.reflection.board_failure = Some(err.to_string());
            Err(err)
        }
        Err(err) => {
            tracing::warn!(
                event = "work_board_pending",
                todo = %item.record.slug,
                error = %err,
                next = if err.is_absence() { "sweep" } else { "pass" },
                "board reflection failed; it is retried on its own"
            );
            item.reflection.board_failure = Some(err.to_string());
            Ok(())
        }
    }
}

/// Whether the linked pull request still owes creation, a review or its
/// closing (`github-record`: "If the branch is not available on GitHub,
/// creation remains pending"). A delivered todo that never had one, and whose
/// branch is gone, owes none once that was settled.
pub(crate) fn pull_request_owed(item: &LocalItem) -> bool {
    let record = &item.record;
    if !_envelope::is_repository_work(record.kind)
        || record.branch.is_none()
        || record.status == TodoStatus::Removed
    {
        return false;
    }
    match item.reflection.pull {
        None => record.delivery.is_none() || !item.reflection.pull_closed,
        Some(_) => {
            build_verdicts(record)
                .iter()
                .any(|v| !item.reflection.reviews.contains(&v.sequence))
                || (record.delivery.is_some() && !item.reflection.pull_closed)
        }
    }
}

/// Whether this pass asks GitHub about what [`pull_request_owed`] names. Once
/// delivery closed the pull request, instrukt pushes nothing to it any more: a
/// review still owed waits for what a person does there, which a `sweep`
/// finds, or for its findings, which the issue owes first. Likewise a pull
/// request GitHub refused to open stays refused until what opens it changes;
/// one that a person opened meanwhile is found by a `sweep`.
pub(crate) fn pull_request_due(item: &LocalItem, base: &str, sweep: bool) -> bool {
    let reflection = &item.reflection;
    let closed = item.record.delivery.is_some() && reflection.pull_closed;
    let refused = reflection.pull.is_none()
        && reflection
            .issue
            .and_then(|issue| pull_creation(item, issue, base))
            .is_some_and(|(_, identity)| {
                refused_before(
                    &reflection.refusals,
                    &RefusedTarget::PullCreation,
                    &identity,
                )
            });
    pull_request_owed(item) && (sweep || reflection.pending || !(closed || refused))
}

/// The request that opens the todo's pull request against `base`, and its
/// identity.
fn pull_creation(item: &LocalItem, issue: IssueRef, base: &str) -> Option<(Value, String)> {
    let body = json!({
        "title": item.record.slug.as_str(),
        "head": item.record.branch.as_ref()?,
        "base": base,
        "body": pull_body(&item.record, issue),
    });
    let head = item.reflection.published_head.as_ref();
    let identity = request_identity(
        "POST",
        "/pulls",
        &body,
        head.map(instrukt_core::ids::CommitSha::as_str),
    );
    Some((body, identity))
}

/// The item's issue, created when GitHub holds none yet; `None` while
/// GitHub refuses its creation.
fn ensure_issue(
    gh: &GitHub,
    item: &mut LocalItem,
    fields: &_envelope::IssueFields,
) -> Result<Option<IssueRef>, GitHubError> {
    if let Some(issue) = item.reflection.issue {
        return Ok(Some(issue));
    }
    let issue = match find_issue(gh, &item.record)? {
        Some(issue) => issue,
        None => {
            let body = fields.create_json();
            let sent = send(
                &mut item.reflection,
                RefusedTarget::Issue,
                request_identity("POST", "/issues", &body, None),
                || gh.post("/issues", &body),
            )?;
            let Sent::Accepted(created) = sent else {
                return Ok(None);
            };
            issue_ref(&created, "/issues")?
        }
    };
    item.reflection.issue = Some(issue);
    Ok(Some(issue))
}

/// What sending one request to a reflected target came to.
enum Sent<T> {
    /// GitHub accepted it, with its answer.
    Accepted(T),
    /// GitHub refused it as invalid, now or before: kept with its reason.
    Refused,
}

/// Sends a request to a reflected `target` through `request`, unless the
/// target's kept refusal has the same `identity`: content GitHub refused is
/// not sent again until it changes (SC-12). A refused answer is kept for
/// the target with GitHub's detail, and an accepted one drops the target's
/// refusal. Any other failure is the request's and returned.
fn send<T>(
    reflection: &mut ReflectionState,
    target: RefusedTarget,
    identity: String,
    request: impl FnOnce() -> Result<T, GitHubError>,
) -> Result<Sent<T>, GitHubError> {
    if refused_before(&reflection.refusals, &target, &identity) {
        return Ok(Sent::Refused);
    }
    match request() {
        Ok(answer) => {
            reflection.refusals.retain(|kept| kept.target != target);
            Ok(Sent::Accepted(answer))
        }
        Err(GitHubError::Invalid { detail, path, .. }) => {
            tracing::warn!(
                event = "work_reflection_refused",
                path,
                detail,
                "GitHub refused reflected content; it is not sent again until it changes"
            );
            reflection.refusals.retain(|kept| kept.target != target);
            reflection.refusals.push(KeptRefusal {
                target,
                identity,
                detail,
            });
            Ok(Sent::Refused)
        }
        Err(err) => Err(err),
    }
}

/// Whether `refusals` keeps a refusal of `target` for a request with
/// `identity`.
fn refused_before(refusals: &[KeptRefusal], target: &RefusedTarget, identity: &str) -> bool {
    refusals
        .iter()
        .any(|kept| &kept.target == target && kept.identity == identity)
}

/// The identity of a request: a digest of its method, path and body, and of
/// the branch head it concerns when it concerns one.
pub(super) fn request_identity(
    method: &str,
    path: &str,
    body: &Value,
    head: Option<&str>,
) -> String {
    digest_of(&format!(
        "{method} {path}\n{}\n{}",
        head.unwrap_or_default(),
        body
    ))
    .as_str()
    .to_owned()
}

/// The issue already reflecting `record` (a retry after an answer that
/// never arrived), found by the identity its body names.
fn find_issue(gh: &GitHub, record: &TodoRecord) -> Result<Option<IssueRef>, GitHubError> {
    let issues = gh.list(&format!("/issues?labels={TODO_LABEL}&state=all"))?;
    for issue in issues {
        if issue["body"].as_str().and_then(_envelope::issue_identity) == Some(record.id.clone()) {
            return issue_ref(&issue, "/issues").map(Some);
        }
    }
    Ok(None)
}

pub(super) fn issue_ref(value: &Value, path: &str) -> Result<IssueRef, GitHubError> {
    match (value["number"].as_u64(), value["id"].as_u64()) {
        (Some(number), Some(id)) => Ok(IssueRef { number, id }),
        _ => Err(GitHubError::Decode {
            path: path.to_owned(),
            message: "an issue without number or id".to_owned(),
        }),
    }
}

/// Validates that `value` is a non-pull-request GitHub issue with both numeric
/// `number` and REST `id`.
pub(super) fn validated_issue_ref(value: &Value, path: &str) -> Result<IssueRef, GitHubError> {
    if value.get("pull_request").is_some_and(|pr| !pr.is_null()) {
        return Err(GitHubError::Decode {
            path: path.to_owned(),
            message: "expected an issue, found a pull request".to_owned(),
        });
    }
    issue_ref(value, path)
}

enum UploadError {
    MissingAddress,
    GitHub(GitHubError),
}

fn clear_artifact_remote(artifact: &mut super::_model::Artifact) {
    artifact.address = None;
    for version in &mut artifact.versions {
        version.remote = None;
    }
}

/// Verifies every recorded artifact address on `item` against `existing` (the
/// artifacts currently on `issue`), clearing any recorded address that does
/// not exist on `issue` or names a different artifact there. Returns `true`
/// when any artifact's remote bindings were cleared.
fn reconcile_recorded_addresses(item: &mut LocalItem, issue: IssueRef, existing: &[Value]) -> bool {
    let mut cleared = false;
    for artifact in &mut item.record.artifacts {
        let Some(stale_address) = artifact.address else {
            continue;
        };
        let matches = existing.iter().any(|a| {
            a["number"].as_u64() == Some(stale_address)
                && a["name"].as_str() == Some(artifact.name.as_str())
        });
        if !matches {
            tracing::warn!(
                event = "work_artifact_reconcile",
                todo = %item.record.slug,
                issue = issue.number,
                artifact = %artifact.name,
                stale_address,
                "recorded artifact address does not match issue; clearing bindings to reconcile"
            );
            clear_artifact_remote(artifact);
            cleared = true;
        }
    }
    cleared
}

/// Uploads every artifact version not yet on GitHub and learns the
/// provider's version numbers by digest. An upload to an artifact whose
/// address the record holds reads no earlier version: it is confirmed by
/// GitHub's newest version alone, so the cost does not grow with the
/// artifact's history (SC-11). The versions newer than the last one
/// confirmed are read only to recover: for an address just found on the
/// issue (a creation whose answer was lost), whose versions a retry then
/// reuses instead of uploading them twice, for a confirmation that does not
/// match, or when a newly bound issue or a `NotFound` PATCH reveals recorded
/// artifact addresses missing or mismatched on GitHub (`github-record`,
/// Reflection retains unfinished work across retries).
fn upload_artifacts(
    gh: &GitHub,
    item: &mut LocalItem,
    issue: IssueRef,
    issue_newly_bound: bool,
) -> Result<(), GitHubError> {
    let number = issue.number;
    let mut listed: Option<Vec<Value>> = None;
    let mut reconciled = false;

    if issue_newly_bound && item.record.artifacts.iter().any(|a| a.address.is_some()) {
        let existing = gh.list(&format!("/issues/{number}/artifacts"))?;
        reconcile_recorded_addresses(item, issue, &existing);
        listed = Some(existing);
        reconciled = true;
    }

    'pass: loop {
        for idx in 0..item.record.artifacts.len() {
            if item.record.artifacts[idx]
                .versions
                .iter()
                .all(|v| v.remote.is_some())
            {
                continue;
            }
            if item.record.artifacts[idx].address.is_none() && !reconciled {
                let existing = gh.list(&format!("/issues/{number}/artifacts"))?;
                let cleared = reconcile_recorded_addresses(item, issue, &existing);
                listed = Some(existing);
                reconciled = true;
                if cleared {
                    continue 'pass;
                }
            }
            let artifact = &mut item.record.artifacts[idx];
            match upload_artifact_once(
                gh,
                &mut item.reflection,
                number,
                artifact,
                &mut listed,
                !reconciled,
            ) {
                Ok(()) => {}
                Err(UploadError::MissingAddress) => {
                    let existing = gh.list(&format!("/issues/{number}/artifacts"))?;
                    let stale_address = item.record.artifacts[idx].address;
                    let cleared = reconcile_recorded_addresses(item, issue, &existing);
                    if !cleared && let Some(stale_address) = stale_address {
                        tracing::warn!(
                            event = "work_artifact_reconcile",
                            todo = %item.record.slug,
                            issue = issue.number,
                            artifact = %item.record.artifacts[idx].name,
                            stale_address,
                            "recorded artifact address returned NotFound on PATCH; clearing bindings to reconcile"
                        );
                        clear_artifact_remote(&mut item.record.artifacts[idx]);
                    }
                    listed = Some(existing);
                    reconciled = true;
                    continue 'pass;
                }
                Err(UploadError::GitHub(err)) => return Err(err),
            }
        }
        return Ok(());
    }
}

fn upload_artifact_once(
    gh: &GitHub,
    reflection: &mut ReflectionState,
    number: u64,
    artifact: &mut super::_model::Artifact,
    listed: &mut Option<Vec<Value>>,
    allow_reconcile: bool,
) -> Result<(), UploadError> {
    let recovered = artifact.address.is_none();
    if recovered {
        let existing = match listed {
            Some(list) => list,
            None => listed.insert(
                gh.list(&format!("/issues/{number}/artifacts"))
                    .map_err(UploadError::GitHub)?,
            ),
        };
        artifact.address = existing.iter().find_map(|a| {
            (a["name"].as_str() == Some(artifact.name.as_str()))
                .then(|| a["number"].as_u64())
                .flatten()
        });
    }
    let confirmed = artifact
        .versions
        .iter()
        .filter_map(|v| v.remote)
        .max()
        .unwrap_or(0);
    let mut remote = match artifact.address {
        Some(address) if recovered => {
            remote_versions(gh, number, address, confirmed).map_err(UploadError::GitHub)?
        }
        _ => Vec::new(),
    };
    // Uploaded or matched versions map strictly after `floor`; a version
    // repeating its predecessor's content inherits its remote version or refusal.
    let mut floor = 0;
    for i in 0..artifact.versions.len() {
        let (before, rest) = artifact.versions.split_at_mut(i);
        let version = &mut rest[0];
        if let Some(n) = version.remote {
            floor = floor.max(n);
            continue;
        }
        if let Some((n, _)) = remote
            .iter()
            .find(|(n, digest)| *n > floor && *digest == version.digest.as_str())
        {
            version.remote = Some(*n);
            floor = *n;
            continue;
        }
        // Content that does not change does not move: a version repeating the
        // one before it takes that version's place on GitHub, or its refusal.
        if let Some(previous) = before.last().filter(|p| p.digest == version.digest) {
            version.remote = previous.remote;
            continue;
        }
        let Some(content) = version.content.clone() else {
            reflection.failure = Some(format!(
                "artifact `{}` holds a version whose content this computer does not have",
                artifact.name
            ));
            break;
        };
        let target = RefusedTarget::Artifact {
            name: artifact.name.clone(),
            sequence: version.sequence,
        };
        // What an artifact version sends is its content, whichever
        // request carries it: a version refused as a new artifact is not
        // sent again as an update of one.
        let version_identity = version.digest.as_str().to_owned();
        let sent = match artifact.address {
            None => {
                let path = format!("/issues/{number}/artifacts");
                let body = json!({
                    "type": _envelope::artifact_type(artifact.name.as_str()),
                    "name": artifact.name.as_str(),
                    "body": content,
                });
                match send(reflection, target, version_identity, || {
                    gh.post(&path, &body)
                })
                .map_err(UploadError::GitHub)?
                {
                    Sent::Accepted(created) => {
                        artifact.address = created["number"].as_u64();
                        true
                    }
                    Sent::Refused => false,
                }
            }
            Some(address) => {
                let path = format!("/issues/{number}/artifacts/{address}");
                let body = json!({"body": content});
                match send(reflection, target, version_identity, || {
                    gh.patch(&path, &body)
                }) {
                    Ok(Sent::Accepted(_)) => true,
                    Ok(Sent::Refused) => false,
                    Err(GitHubError::NotFound { .. }) if allow_reconcile => {
                        return Err(UploadError::MissingAddress);
                    }
                    Err(err) => return Err(UploadError::GitHub(err)),
                }
            }
        };
        if !sent {
            // A refused version is followed by the next.
            continue;
        }
        let Some(address) = artifact.address else {
            return Err(UploadError::GitHub(GitHubError::Decode {
                path: format!("/issues/{number}/artifacts"),
                message: "a created artifact without a number".to_owned(),
            }));
        };
        version.remote = match newest_version(gh, number, address).map_err(UploadError::GitHub)? {
            Some((n, digest)) if n > floor && digest == version.digest.as_str() => Some(n),
            _ => {
                remote =
                    remote_versions(gh, number, address, floor).map_err(UploadError::GitHub)?;
                remote
                    .iter()
                    .rev()
                    .find(|(n, digest)| *n > floor && *digest == version.digest.as_str())
                    .map(|(n, _)| *n)
            }
        };
        floor = version.remote.unwrap_or(floor);
    }
    Ok(())
}

/// How many artifact versions one page of GitHub's answer holds.
const VERSIONS_PAGE: u64 = 100;

/// One page of an artifact's versions on GitHub, newest first, as
/// (version, digest), and whether GitHub has a next page.
fn versions_page(
    gh: &GitHub,
    number: u64,
    address: u64,
    per_page: u64,
    page: u64,
) -> Result<(Vec<(u64, String)>, bool), GitHubError> {
    let read = gh.read(&format!(
        "/issues/{number}/artifacts/{address}?per_page={per_page}&page={page}"
    ))?;
    let versions = read["versions"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|v| {
                    Some((
                        v["version"].as_u64()?,
                        digest_of(v["body"].as_str()?).as_str().to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok((versions, read["has_next_page"].as_bool().unwrap_or(false)))
}

/// The newest version of an artifact on GitHub, as (version, digest).
fn newest_version(
    gh: &GitHub,
    number: u64,
    address: u64,
) -> Result<Option<(u64, String)>, GitHubError> {
    Ok(versions_page(gh, number, address, 1, 1)?
        .0
        .into_iter()
        .next())
}

/// An artifact's versions on GitHub newer than `floor`, oldest first, as
/// (version, digest): GitHub's pages, newest first, are read until one
/// reaches `floor` or the history ends, so every version newer than it is
/// read however long the history (SC-10).
fn remote_versions(
    gh: &GitHub,
    number: u64,
    address: u64,
    floor: u64,
) -> Result<Vec<(u64, String)>, GitHubError> {
    let mut versions = Vec::new();
    let mut page = 1;
    loop {
        let (read, has_next) = versions_page(gh, number, address, VERSIONS_PAGE, page)?;
        let numbers: Vec<u64> = read.iter().map(|(n, _)| *n).collect();
        versions.extend(read.into_iter().filter(|(n, _)| *n > floor));
        if walk_ends(&numbers, has_next, floor) {
            break;
        }
        page += 1;
    }
    versions.sort_by_key(|(n, _)| *n);
    Ok(versions)
}

/// Whether a newest-first walk of an artifact's versions ends after a page
/// holding `numbers`: the history ends there, or the page reached `floor`,
/// below which every version is already confirmed.
fn walk_ends(numbers: &[u64], has_next: bool, floor: u64) -> bool {
    !has_next || numbers.is_empty() || numbers.iter().any(|n| *n <= floor)
}

fn reflect_pull_request(
    gh: &GitHub,
    item: &mut LocalItem,
    issue: IssueRef,
    root: &std::path::Path,
    base: &str,
) -> Result<(), GitHubError> {
    let Some(branch) = item.record.branch.clone() else {
        return Ok(());
    };
    let role = item
        .record
        .bindings
        .iter()
        .find(|binding| binding.attempt.branch.as_ref() == Some(&branch))
        .map(|binding| binding.role.as_str());
    let author = gh.for_role(role, instrukt_core::github::Operation::Author);
    if item.reflection.pull.is_none() {
        if at_foreign_candidate(item, root) {
            item.reflection.pull_outstanding = Some(format!(
                "the pull request waits for the todo's first commit: branch `{branch}` is at the commit of `{INTEGRATE_BRANCH}`"
            ));
            return Ok(());
        }
        let owner = gh.repository().split('/').next().unwrap_or_default();
        let head = encode(&format!("{owner}:{branch}"));
        let existing = gh.list(&format!("/pulls?state=all&head={head}"))?;
        if let Some(number) = existing.first().and_then(|p| p["number"].as_u64()) {
            item.reflection.pull = Some(number);
            // One GitHub refused to open is open after all.
            item.reflection
                .refusals
                .retain(|kept| kept.target != RefusedTarget::PullCreation);
        } else {
            match gh.read(&format!("/branches/{}", encode(&branch))) {
                Ok(_) => {}
                // Delivery ended the publication of the branch, so none comes
                // back for instrukt to open a pull request from.
                Err(GitHubError::NotFound { .. }) if item.record.delivery.is_some() => {
                    item.reflection.pull_closed = true;
                    item.reflection.pull_outstanding = None;
                    item.reflection
                        .refusals
                        .retain(|kept| kept.target != RefusedTarget::PullCreation);
                    tracing::info!(
                        event = "work_pull_request_settled",
                        todo = %item.record.slug,
                        branch,
                        "delivered without a pull request and its branch is gone; none is opened any more"
                    );
                    return Ok(());
                }
                Err(GitHubError::NotFound { .. }) => {
                    item.reflection.pull_outstanding = Some(format!(
                        "the pull request waits for branch `{branch}` on GitHub"
                    ));
                    return Ok(());
                }
                Err(err) => return Err(err),
            }
            let Some((body, identity)) = pull_creation(item, issue, base) else {
                return Ok(());
            };
            match send(
                &mut item.reflection,
                RefusedTarget::PullCreation,
                identity,
                || author.post("/pulls", &body),
            )? {
                Sent::Accepted(pull) => item.reflection.pull = pull["number"].as_u64(),
                Sent::Refused => return Ok(()),
            }
        }
    }
    let Some(pull) = item.reflection.pull else {
        return Ok(());
    };
    item.reflection.pull_outstanding = Some(format!("pull request #{pull} is not up to date"));
    let verdicts = build_verdicts(&item.record);
    let owed: Vec<&BuildVerdictView> = verdicts
        .iter()
        .filter(|v| !item.reflection.reviews.contains(&v.sequence))
        .collect();
    let mut waiting = None;
    if !owed.is_empty() {
        let pull_view = gh.read(&format!("/pulls/{pull}"))?;
        let pull_head = pull_view["head"]["sha"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut links: BTreeMap<u64, String> = BTreeMap::new();
        for verdict in owed {
            let BuildVerdictView {
                sequence,
                verdict,
                commit,
                report,
                role,
            } = verdict;
            // A verdict is reviewed once its report is a saved
            // review-findings version on the issue and its commit is on the
            // pull request (`github-record`, Issues and visible work).
            let findings = item
                .record
                .artifact(crate::evidence::artifact_names::REVIEW_FINDINGS)
                .and_then(|artifact| {
                    let version = artifact
                        .versions
                        .iter()
                        .find(|v| v.digest.as_str() == report.as_str() && v.remote.is_some())?;
                    Some((artifact.address?, version.content.clone()?))
                });
            let Some((address, findings)) = findings else {
                waiting = Some(format!(
                    "the review of commit {commit} waits for its review findings on the issue"
                ));
                continue;
            };
            if !on_pull_head(root, commit, &pull_head) {
                waiting = Some(format!(
                    "the review of commit {commit} waits for that commit on pull request #{pull}"
                ));
                continue;
            }
            let link = match links.get(&address) {
                Some(link) => link.clone(),
                None => match gh.read(&format!(
                    "/issues/{}/artifacts/{address}?per_page=1&page=1",
                    issue.number
                )) {
                    Ok(read) => {
                        let link = read["artifact"]["html_url"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned();
                        links.insert(address, link.clone());
                        link
                    }
                    Err(GitHubError::NotFound { .. }) => {
                        if let Some(artifact) = item.record.artifacts.iter_mut().find(|a| {
                            a.name.as_str() == crate::evidence::artifact_names::REVIEW_FINDINGS
                        }) {
                            tracing::warn!(
                                event = "work_artifact_reconcile",
                                todo = %item.record.slug,
                                issue = issue.number,
                                artifact = %artifact.name,
                                stale_address = address,
                                "recorded review-findings artifact address returned NotFound; clearing bindings to reconcile"
                            );
                            clear_artifact_remote(artifact);
                        }
                        item.reflection.pending = true;
                        waiting = Some(format!(
                            "the review of commit {commit} waits for its review findings on the issue"
                        ));
                        continue;
                    }
                    Err(err) => return Err(err),
                },
            };
            let reviewer = gh.for_role(role.as_deref(), instrukt_core::github::Operation::Review);
            let bot = reviewer.bot()?;
            if bot.matches(&pull_view["user"]) {
                return Err(reviewer.app_failure(instrukt_core::github::AppError::Setup("native review requires a different roles.<role>.github_app from the pull request author".into())));
            }
            let body = review_body(verdict, commit, &findings, &link);
            let state = if *verdict == "approve" {
                "APPROVED"
            } else {
                "CHANGES_REQUESTED"
            };
            let reviews = gh.list(&format!("/pulls/{pull}/reviews"))?;
            let landed = reviews.iter().any(|review| {
                bot.matches(&review["user"])
                    && review["commit_id"].as_str() == Some(commit)
                    && review["body"].as_str() == Some(&body)
                    && review["state"].as_str() == Some(state)
            });
            if !landed {
                let path = format!("/pulls/{pull}/reviews");
                let review = json!({"event":if *verdict=="approve" {"APPROVE"} else {"REQUEST_CHANGES"}, "commit_id":commit, "body":body});
                let identity = request_identity("POST", &path, &review, None);
                let target = RefusedTarget::Review { verdict: *sequence };
                if let Sent::Refused = send(&mut item.reflection, target, identity, || {
                    reviewer.post(&path, &review)
                })? {
                    // A refused verdict holds back no other.
                    continue;
                }
            }
            item.reflection.reviews.push(*sequence);
        }
    }
    if item.record.delivery.is_some() && !item.reflection.pull_closed {
        author.patch(
            &format!("/pulls/{pull}"),
            &json!({"state": "closed", "body": pull_body(&item.record, issue)}),
        )?;
        item.reflection.pull_closed = true;
    }
    item.reflection.pull_outstanding = waiting;
    Ok(())
}

/// Whether the published work branch is at the integration candidate and that
/// commit is not the todo's own work. GitHub's required checks read only the
/// newest run of each workflow on a commit, so a pull request opened there
/// takes the place of the candidate's checks. A candidate that is the todo's
/// own work was build-reviewed at that commit, and its pull request is where
/// people review it. Read from the checkout at `root`, whose tracking ref
/// each tick's observation of the remote keeps current, so that waiting makes
/// no GitHub call.
fn at_foreign_candidate(item: &LocalItem, root: &std::path::Path) -> bool {
    let Some(head) = &item.reflection.published_head else {
        return false;
    };
    let candidate = format!("refs/remotes/{CANONICAL_REMOTE}/{INTEGRATE_BRANCH}");
    instrukt_core::git::run(root, ["rev-parse", "--verify", "--quiet", &candidate])
        .is_ok_and(|commit| commit.trim() == head.as_str())
        && !build_verdicts(&item.record)
            .iter()
            .any(|verdict| verdict.commit == head.as_str())
}

/// Whether `commit` is the pull request's head `head` or an ancestor of it
/// in the repository at `root`; not while this computer lacks either.
fn on_pull_head(root: &std::path::Path, commit: &str, head: &str) -> bool {
    !head.is_empty()
        && (commit == head
            || instrukt_core::git::succeeds(root, ["merge-base", "--is-ancestor", commit, head])
                .unwrap_or(false))
}

/// A build review's body: the verdict and the reviewed commit, then the
/// findings, readable in place and shortened within the body limit, with
/// the link to the complete review-findings artifact (SC-9).
fn review_body(verdict: &str, commit: &str, findings: &str, link: &str) -> String {
    let said = if verdict == "approve" {
        "approved"
    } else {
        "changes requested"
    };
    let head = format!("**Build review: {said}** · reviewed commit `{commit}`\n\n");
    let content = format!(
        "{}\n\n[Complete review findings]({link})",
        findings.trim_end()
    );
    super::review::shortened(&head, &content, &shortened_note(link))
}

/// The closing line of a shortened review body: where the complete
/// findings are, at `link`.
fn shortened_note(link: &str) -> String {
    format!("\n\n(shortened; [the complete review findings]({link}) give them whole)\n")
}

fn pull_body(record: &TodoRecord, issue: IssueRef) -> String {
    match &record.delivery {
        Some(delivery) => format!(
            "Implements #{}.\n\nDelivered in {}.\n",
            issue.number, delivery.commit
        ),
        None => format!("Implements #{}.\n", issue.number),
    }
}

/// One build-review verdict of a record, as its review reflects it.
struct BuildVerdictView {
    /// Its stamp's record order.
    sequence: u64,
    verdict: &'static str,
    commit: String,
    report: String,
    /// The role of the session that recorded it.
    role: Option<String>,
}

/// The record's build-review verdicts, oldest first.
fn build_verdicts(record: &TodoRecord) -> Vec<BuildVerdictView> {
    record
        .stamps
        .iter()
        .filter_map(|stamp| match &stamp.fact {
            StampFact::BuildVerdict {
                verdict,
                target,
                report,
            } => Some(BuildVerdictView {
                sequence: stamp.sequence,
                verdict: match verdict {
                    crate::evidence::BuildVerdict::Approve => "approve",
                    crate::evidence::BuildVerdict::ChangesRequested => "changes_requested",
                },
                commit: target.to_string(),
                report: report.to_string(),
                role: match &stamp.actor {
                    crate::evidence::Actor::Session(session) => record
                        .bindings
                        .iter()
                        .find(|b| b.session.as_ref() == Some(session))
                        .map(|b| b.role.to_string()),
                    _ => None,
                },
            }),
            _ => None,
        })
        .collect()
}

/// `text` percent-encoded for a URL path or query, keeping unreserved
/// characters and the `/` and `:` a branch reference uses.
pub(super) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn presentation_differs_from_snapshot(fields: &_envelope::IssueFields, snapshot: &Value) -> bool {
    let remote_title = snapshot["title"].as_str().unwrap_or_default();
    let remote_body = snapshot["body"].as_str().unwrap_or_default();
    let remote_closed = snapshot["state"].as_str() == Some("closed");
    let remote_labels: std::collections::BTreeSet<&str> = snapshot["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| label["name"].as_str())
        .collect();
    let desired_labels: std::collections::BTreeSet<&str> =
        fields.labels.iter().map(String::as_str).collect();
    remote_title != fields.title
        || remote_body != fields.body
        || remote_closed != fields.closed
        || remote_labels != desired_labels
}

/// Combines locally derived output labels with collaborator-owned labels from
/// `snapshot`. When `preserve_remote_bidirectional_labels` is true (inbound
/// `on-hold` or `needs-sign-off` events remained unverified or unread on this
/// tick), preserves remote presence of both bidirectional labels from
/// `snapshot` instead of overwriting them from local state.
fn merge_issue_labels(
    mut labels: Vec<String>,
    snapshot: &Value,
    preserve_remote_bidirectional_labels: bool,
) -> Vec<String> {
    let remote_names: Vec<&str> = snapshot["labels"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|l| l["name"].as_str()).collect())
        .unwrap_or_default();
    if preserve_remote_bidirectional_labels {
        for bidirectional in ["on-hold", NEEDS_SIGN_OFF_LABEL] {
            let remote_has = remote_names.contains(&bidirectional);
            labels.retain(|l| l != bidirectional);
            if remote_has {
                labels.push(bidirectional.to_owned());
            }
        }
    }
    labels.extend(
        remote_names
            .into_iter()
            .filter(|l| !output_label(l))
            .map(str::to_owned),
    );
    labels
}

pub(crate) fn output_label(label: &str) -> bool {
    label == TODO_LABEL
        || label == "instrukt:todo"
        || label == "on-hold"
        || label == NEEDS_SIGN_OFF_LABEL
        || _envelope::is_kind_output_label(label)
        || label.strip_prefix("status:").is_some_and(|s| {
            _envelope::ALL_STATUSES
                .iter()
                .any(|&status| _envelope::status_name(status) == s)
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use instrukt_core::ids::{ProjectSlug, TodoSlug};
    use instrukt_runner::interfaces::{CatchUp, TodoKind};

    use crate::evidence::{Actor, HoldRecord, HoldSource};

    use super::{
        KeptRefusal, RefusedTarget, refused_before, request_identity, review_body, walk_ends,
    };

    #[test]
    fn a_request_is_identified_by_what_it_sends_and_the_head_it_concerns() {
        let body = json!({"body": "the report"});
        let same = request_identity("PATCH", "/issues/1/artifacts/2", &body, None);
        assert_eq!(
            same,
            request_identity("PATCH", "/issues/1/artifacts/2", &body, None)
        );
        assert_ne!(
            same,
            request_identity(
                "PATCH",
                "/issues/1/artifacts/2",
                &json!({"body": "changed"}),
                None
            )
        );
        assert_ne!(
            request_identity("POST", "/pulls", &body, Some("aaa")),
            request_identity("POST", "/pulls", &body, Some("bbb"))
        );
    }

    #[test]
    fn only_the_same_request_to_the_same_target_is_skipped_as_refused() {
        let kept = [KeptRefusal {
            target: RefusedTarget::Artifact {
                name: crate::evidence::ArtifactName::new("prd"),
                sequence: 3,
            },
            identity: "same".into(),
            detail: "Validation Failed".into(),
        }];
        let target = RefusedTarget::Artifact {
            name: crate::evidence::ArtifactName::new("prd"),
            sequence: 3,
        };
        assert!(refused_before(&kept, &target, "same"));
        assert!(!refused_before(&kept, &target, "changed"));
        assert!(!refused_before(&kept, &RefusedTarget::Issue, "same"));
    }

    #[test]
    fn long_findings_are_shortened_within_the_limit_and_keep_what_fits() {
        let link = "https://github.test/acme/demo/issues/1/artifacts/4";
        let line = "a finding\n";
        let findings = line.repeat(20_000);
        let body = review_body("changes_requested", "abc123", &findings, link);
        let length = body.chars().count();
        assert!(length <= super::super::review::BODY_LIMIT);
        // The findings fill the body to within two lines of the limit.
        assert!(length > super::super::review::BODY_LIMIT - 2 * line.chars().count());
    }

    #[test]
    fn a_version_walk_ends_where_the_history_ends() {
        assert!(walk_ends(&[3, 2, 1], false, 0));
        assert!(walk_ends(&[], true, 0));
    }

    #[test]
    fn a_version_walk_ends_at_the_last_confirmed_version() {
        assert!(walk_ends(&[205, 204, 203], true, 204));
        assert!(!walk_ends(&[205, 204, 203], true, 120));
        assert!(!walk_ends(&[205], true, 0));
    }

    #[test]
    fn merge_issue_labels_preserves_remote_bidirectional_labels_when_deferred() {
        let local_waiting = vec![
            "instrukt".to_owned(),
            "kind:change".to_owned(),
            "status:active".to_owned(),
            super::NEEDS_SIGN_OFF_LABEL.to_owned(),
        ];
        // Remote has on-hold added and needs-sign-off removed while inbound
        // verification is deferred.
        let remote_snapshot = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:change"},
                {"name": "status:active"},
                {"name": "on-hold"},
                {"name": "team-owned"}
            ]
        });
        let preserved = super::merge_issue_labels(local_waiting.clone(), &remote_snapshot, true);
        assert!(preserved.contains(&"on-hold".to_owned()));
        assert!(!preserved.contains(&super::NEEDS_SIGN_OFF_LABEL.to_owned()));
        assert!(preserved.contains(&"team-owned".to_owned()));

        let overwritten = super::merge_issue_labels(local_waiting, &remote_snapshot, false);
        assert!(!overwritten.contains(&"on-hold".to_owned()));
        assert!(overwritten.contains(&super::NEEDS_SIGN_OFF_LABEL.to_owned()));
        assert!(overwritten.contains(&"team-owned".to_owned()));
    }

    #[test]
    fn every_emitted_issue_label_is_classified_as_output() {
        let sample_hold = HoldRecord {
            source: HoldSource::Manual,
            reason: "waiting".into(),
            needs_human: true,
            needs_human_by: Actor::Person { name: "dev".into() },
            needs_human_at: jiff::Timestamp::UNIX_EPOCH,
            by: Actor::Person { name: "dev".into() },
            at: jiff::Timestamp::UNIX_EPOCH,
        };
        for kind in TodoKind::ALL {
            for status in super::_envelope::ALL_STATUSES {
                for held in [false, true] {
                    let record = super::TodoRecord {
                        schema: super::super::_model::SCHEMA,
                        id: super::super::_model::TodoId::parse(&"11".repeat(16)).unwrap(),
                        project: ProjectSlug::parse("demo").unwrap(),
                        slug: TodoSlug::parse("item").unwrap(),
                        prior_slugs: Vec::new(),
                        kind,
                        status,
                        created: jiff::Timestamp::UNIX_EPOCH,
                        created_by: Actor::Person { name: "dev".into() },
                        human_involved: None,
                        revision: 1,
                        sequence: 1,
                        artifacts: Vec::new(),
                        stamps: Vec::new(),
                        claim: None,
                        bindings: Vec::new(),
                        hold: held.then(|| sample_hold.clone()),
                        hold_history: Vec::new(),
                        label_actions: Vec::new(),
                        after: Vec::new(),
                        group: None,
                        schedule: None,
                        catch_up: CatchUp::Once,
                        branch: None,
                        delivery: None,
                        removal: None,
                    };
                    for waiting in [false, true] {
                        for emit_kind in [false, true] {
                            for label in
                                super::_envelope::output_labels(&record, waiting, emit_kind)
                            {
                                assert!(
                                    super::output_label(&label),
                                    "emitted label `{label}` for ({kind:?}, {status:?}, held={held}, waiting={waiting}, emit_kind={emit_kind}) must be an output label"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(super::output_label(super::NEEDS_SIGN_OFF_LABEL));
        assert!(!super::output_label("team-owned"));
    }

    #[test]
    fn merge_issue_labels_does_not_duplicate_holder_status_label_on_re_reflection() {
        let remote_holder = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:bug"},
                {"name": "status:holder"},
                {"name": "team-owned"}
            ]
        });
        let re_reflected = super::merge_issue_labels(
            vec![
                "instrukt".to_owned(),
                "kind:bug".to_owned(),
                "status:holder".to_owned(),
            ],
            &remote_holder,
            false,
        );
        assert_eq!(
            re_reflected,
            vec!["instrukt", "kind:bug", "status:holder", "team-owned"]
        );
    }

    #[test]
    fn merge_issue_labels_removes_holder_status_label_when_withdrawn_while_keeping_collaborator_labels()
     {
        let remote_holder = json!({
            "labels": [
                {"name": "instrukt"},
                {"name": "kind:bug"},
                {"name": "status:holder"},
                {"name": "team-owned"}
            ]
        });
        let withdrawn = super::merge_issue_labels(
            vec![
                "instrukt".to_owned(),
                "kind:bug".to_owned(),
                "status:removed".to_owned(),
            ],
            &remote_holder,
            false,
        );
        assert_eq!(
            withdrawn,
            vec!["instrukt", "kind:bug", "status:removed", "team-owned"]
        );
    }
}
