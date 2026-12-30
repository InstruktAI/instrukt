//! What the one agent of a channel is given when it is called
//! (`project/instrukt/spec/feature/company/channel-agent`): the channel as the
//! provider shows it now, compared with what the agent was given before.
//!
//! Invariants:
//! - Every place, the top level or one thread, gives its most recent changes up
//!   to the connector's limit. All of its changes count as given, those left
//!   out included.
//! - A thread is read only when something can have changed in it: it is noted,
//!   its replies differ from the last reading, or the agent is called in it.
//! - A listing that cannot be read fails the capture; it never passes for a
//!   channel in which messages were removed.
use std::collections::{BTreeMap, BTreeSet, HashSet};

use instrukt_connector::{
    Accompanying, ChannelHistory, ChannelPost, Connector, ConnectorError, Earlier, OriginEvidence,
    ThreadListing, TopLevel,
};
use instrukt_core::ids::SessionRef;
use instrukt_runner::state::RunnerState;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use super::_channel_store::{Removal, ThreadNote, given, notes};
use super::_context::{CaptureScope, Captured};
use super::_delivery_identity::{answer_address, matches_post_origin};
use super::_store::micros;

/// How far back single messages are compared: the top level is read this far
/// at every call.
const COMPARED: SignedDuration = SignedDuration::from_hours(30 * 24);

/// How many threads are remembered, those the agent was given last first. In a
/// forgotten one it starts as in a thread it was given nothing of.
const THREADS_KEPT: usize = 1000;

/// What a channel's agent was given, without any text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Given {
    /// When the channel was read for it.
    read_us: i64,
    /// When the latest message that called the agent was written.
    called_us: i64,
    top: Place,
    /// By the id of the message each thread started with.
    threads: BTreeMap<String, Place>,
}

impl Given {
    pub(super) fn read_us(&self) -> i64 {
        self.read_us
    }
}

/// What was given of the top level or of one thread.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    /// Every message written before this was given or left out; zero where
    /// nothing was given yet.
    through_us: i64,
    /// How many replies the provider counted.
    replies: u64,
    posts: BTreeMap<String, Known>,
}

/// One message as it was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    written_us: i64,
    /// Its last edit, or its writing.
    version_us: i64,
    author: String,
    own: bool,
}

/// What accompanies a message that calls the agent of a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChannelContext {
    pub sections: Vec<Section>,
    /// The [`Given`] that holds once the agent has it, as recorded.
    pub given: String,
    /// When the channel was read for what this was compared with; `None` for an
    /// agent called first.
    pub compared_with_us: Option<i64>,
}

/// The changes of one place, in the order they were written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Section {
    /// The thread; `None` for the top level.
    pub thread: Option<ThreadHead>,
    pub left_out: bool,
    pub entries: Vec<ChannelEntry>,
}

/// The message a thread started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ThreadHead {
    pub conversation: String,
    pub message: String,
    /// The message itself; `None` when the provider no longer has it or the
    /// same context gives it already.
    pub started_with: Option<Earlier>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ChannelEntry {
    pub message: Earlier,
    pub change: Change,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    New,
    Edited(Timestamp),
    Removed,
}

/// The message that calls the agent of a channel.
#[derive(Clone, Copy)]
pub(super) struct ChannelCall<'a> {
    pub channel: &'a str,
    /// The message its thread started with; itself at the top level.
    pub root: &'a str,
    pub written_at: Timestamp,
    /// When the version the agent receives was made.
    pub version_at: Timestamp,
    pub now: Timestamp,
}

struct Changed {
    post: ChannelPost,
    change: Change,
    /// When it happened, as far as it is known.
    at_us: i64,
}

/// One comparison of the channel with what was given of it.
struct Comparison<'a> {
    scope: CaptureScope<'a>,
    call: ChannelCall<'a>,
    /// When the channel was read before; never for an agent called first.
    read_before_us: Option<i64>,
    called_before_us: i64,
    since_us: i64,
    next: Given,
}

impl<'a> Comparison<'a> {
    fn new(scope: CaptureScope<'a>, call: ChannelCall<'a>, before: Option<Given>) -> Self {
        let read_before_us = before.as_ref().map(|given| given.read_us);
        let mut next = before.unwrap_or_default();
        let called_before_us = next.called_us;
        next.read_us = micros(call.now);
        next.called_us = called_before_us.max(micros(call.written_at));
        Self {
            scope,
            call,
            read_before_us,
            called_before_us,
            since_us: micros(call.now - COMPARED),
            next,
        }
    }

    fn first(&self) -> bool {
        self.read_before_us.is_none()
    }

    /// Whether the session that receives this call wrote `post` itself.
    fn by_receiver(&self, post: &ChannelPost) -> bool {
        match (&post.origin, self.scope.receiving_session) {
            (OriginEvidence::Present(origin), Some(session)) if post.own => matches_post_origin(
                origin,
                self.scope.company.as_str(),
                self.scope.connector,
                session,
            )
            .unwrap_or(false),
            _ => false,
        }
    }

    /// Whether the thread under `root`, listed at the top level, can hold
    /// something the agent was not given.
    fn thread_moved(&self, root: &ChannelPost) -> bool {
        if root.replies == 0 && !self.next.threads.contains_key(&root.id) {
            return false;
        }
        let written_after =
            |edge: i64| root.latest_reply.is_none_or(|latest| micros(latest) > edge);
        match self.next.threads.get(&root.id) {
            Some(place) => {
                place.replies != root.replies
                    || (root.replies > 0 && written_after(place.through_us))
            }
            None => !self.first() && written_after(self.called_before_us),
        }
    }

    /// Whether something happened in the thread under `root`, which the agent
    /// was given nothing of, since it was last called.
    fn started_since(
        &self,
        root: &str,
        listing: &[ChannelPost],
        removals: &[(&Removal, i64)],
    ) -> bool {
        let Some(read_before_us) = self.read_before_us else {
            return true;
        };
        self.next.threads.contains_key(root)
            || removals.iter().any(|(_, noted)| *noted > read_before_us)
            || listing.iter().any(|post| {
                happened_since(
                    (post.written_at, post.edited_at),
                    self.called_before_us,
                    read_before_us,
                )
            })
    }

    /// What changed in one place since it was last given, taking all of it as
    /// given: the top level, or the replies in the thread under `thread`.
    /// `listing` is everything the provider shows there. At the top level it can
    /// also hold older messages, which count when they were edited.
    fn compare(
        &mut self,
        thread: Option<&str>,
        listing: &[ChannelPost],
        removals: &[(&Removal, i64)],
    ) -> Vec<Changed> {
        let mut place = match thread {
            Some(root) => self.next.threads.remove(root).unwrap_or_default(),
            None => std::mem::take(&mut self.next.top),
        };
        let through_us = place.through_us;
        let before_us = micros(self.call.written_at);
        let read_before_us = self.read_before_us.unwrap_or(i64::MAX);
        let mut changes = Vec::new();
        for post in listing {
            if self.by_receiver(post) {
                continue;
            }
            let written_us = micros(post.written_at);
            let edited_us = post.edited_at.map(micros);
            let mut version_us = edited_us.unwrap_or(written_us);
            let known = place.posts.remove(&post.id);
            let edited = Change::Edited(post.edited_at.unwrap_or(post.written_at));
            let change = match &known {
                _ if post.id == self.scope.message => {
                    version_us = micros(self.call.version_at);
                    None
                }
                Some(_) if post.removed => Some(Change::Removed),
                Some(known) => (version_us > known.version_us).then_some(edited),
                None if post.removed || written_us >= before_us => continue,
                None if through_us == 0 || written_us > through_us => Some(Change::New),
                None => edited_us
                    .is_some_and(|at| at > read_before_us)
                    .then_some(edited),
            };
            if let Some(change) = change {
                changes.push(Changed {
                    at_us: match change {
                        Change::Removed => micros(self.call.now),
                        Change::New | Change::Edited(_) => version_us,
                    },
                    post: match (&known, change) {
                        (Some(known), Change::Removed) => known.removed(&post.id),
                        _ => post.clone(),
                    },
                    change,
                });
            }
            if !post.removed {
                place.posts.insert(
                    post.id.clone(),
                    Known {
                        written_us,
                        version_us,
                        author: post.author.clone(),
                        own: post.own,
                    },
                );
            }
        }
        let listed: HashSet<&str> = listing.iter().map(|post| post.id.as_str()).collect();
        let since_us = self.since_us;
        place.posts.retain(|id, known| {
            let gone =
                !listed.contains(id.as_str()) && (thread.is_some() || known.written_us >= since_us);
            if gone {
                changes.push(Changed {
                    post: known.removed(id),
                    change: Change::Removed,
                    at_us: micros(self.call.now),
                });
            }
            !gone && known.written_us >= since_us
        });
        // Older messages are remembered only by how far their place was given.
        for (removal, noted_us) in removals {
            if removal.written_us < self.since_us
                && removal.written_us <= through_us
                && !changes.iter().any(|c| c.post.id == removal.message)
            {
                changes.push(Changed {
                    post: Known {
                        written_us: removal.written_us,
                        version_us: removal.written_us,
                        author: removal.author.clone(),
                        own: false,
                    }
                    .removed(&removal.message),
                    change: Change::Removed,
                    at_us: *noted_us,
                });
            }
        }
        place.through_us = through_us.max(before_us);
        match thread {
            Some(root) => {
                self.next.threads.insert(root.to_owned(), place);
            }
            None => self.next.top = place,
        }
        changes
    }

    /// What holds once the agent has this context, bounded.
    fn given(mut self) -> Given {
        let mut threads: Vec<_> = std::mem::take(&mut self.next.threads).into_iter().collect();
        threads.sort_by_key(|(_, place)| std::cmp::Reverse(place.through_us));
        threads.truncate(THREADS_KEPT);
        for (_, place) in &mut threads {
            place
                .posts
                .retain(|_, known| known.written_us >= self.since_us);
        }
        self.next.threads = threads.into_iter().collect();
        self.next
    }
}

impl Known {
    /// The message `id` once the provider no longer has it.
    fn removed(&self, id: &str) -> ChannelPost {
        ChannelPost {
            id: id.to_owned(),
            author: self.author.clone(),
            own: self.own,
            origin: OriginEvidence::Absent,
            written_at: Timestamp::from_microsecond(self.written_us).unwrap_or_default(),
            edited_at: None,
            removed: true,
            text: String::new(),
            files: Vec::new(),
            replies: 0,
            latest_reply: None,
        }
    }
}

/// Whether a message, by when it was written and edited, is new since the agent
/// was called or was edited since the channel was read for it.
fn happened_since(
    (written_at, edited_at): (Timestamp, Option<Timestamp>),
    called_us: i64,
    read_us: i64,
) -> bool {
    micros(written_at) > called_us || edited_at.is_some_and(|at| micros(at) > read_us)
}

/// The `limit` most recent changes in the order they were written, and whether
/// there were more.
fn most_recent(mut changes: Vec<Changed>, limit: usize) -> (Vec<Changed>, bool) {
    let left_out = changes.len() > limit;
    changes.sort_by(|a, b| {
        (b.at_us, b.post.written_at, &b.post.id).cmp(&(a.at_us, a.post.written_at, &a.post.id))
    });
    changes.truncate(limit);
    changes.sort_by(|a, b| (a.post.written_at, &a.post.id).cmp(&(b.post.written_at, &b.post.id)));
    (changes, left_out)
}

/// The top level as far back as it is compared. For an agent called first it
/// reaches back to the most recent messages, however old they are.
async fn top_level(
    history: &dyn ChannelHistory,
    channel: &str,
    since: Timestamp,
    first: bool,
) -> Result<Vec<ChannelPost>, ConnectorError> {
    let mut posts = history.top_level(channel, TopLevel::Since(since)).await?;
    if first && posts.len() <= history.limit() {
        let page = TopLevel::Page {
            before: None,
            limit: history.limit() + 1,
        };
        for post in history.top_level(channel, page).await? {
            if !posts.iter().any(|listed| listed.id == post.id) {
                posts.push(post);
            }
        }
    }
    Ok(posts)
}

/// Capture a message that calls the agent of a channel: what it says, and what
/// changed in the channel since `scope.receiving_session` was last called.
pub(super) async fn capture_channel(
    connector: &dyn Connector,
    state: &RunnerState,
    scope: CaptureScope<'_>,
    call: ChannelCall<'_>,
    text: &str,
) -> Result<Captured, ConnectorError> {
    let failed = |error: &dyn std::fmt::Display| ConnectorError::new(error.to_string());
    let history = connector
        .channel_history()
        .ok_or_else(|| ConnectorError::new("this connector cannot read a channel as a whole"))?;
    let before = given(
        state,
        scope.company,
        scope.connector,
        call.channel,
        scope.receiving_session,
    )
    .map_err(|error| failed(&error))?;
    let noted: Vec<ThreadNote> = notes(state, scope.company, scope.connector, call.channel)
        .map_err(|error| failed(&error))?;
    let compared_with_us = before.as_ref().map(|given| given.read_us);
    let mut comparison = Comparison::new(scope, call, before);
    let top = top_level(
        history,
        call.channel,
        call.now - COMPARED,
        comparison.first(),
    )
    .await?;

    let places = changed_places(history, &mut comparison, top, &noted).await?;
    let mut captured = history
        .addressed(
            super::_binding::provider_conversation(scope.conversation),
            text,
        )
        .await?;
    let sections = sections(history, scope, call.channel, places).await;
    captured.selected_newest_first.clear();
    Ok(Captured {
        display: captured.display,
        fallback_label: captured.fallback_label,
        text: captured.text,
        accompanying: Accompanying::default(),
        attachments: captured.attachments,
        channel: Some(ChannelContext {
            sections,
            given: serde_json::to_string(&comparison.given()).map_err(|error| failed(&error))?,
            compared_with_us,
        }),
    })
}

/// One place, by the thread's message or the top level, that message as it is
/// now, and what of the place's changes is given.
type ReadPlace = (Option<String>, Option<ChannelPost>, (Vec<Changed>, bool));

/// Compare the top level and every thread in which something can have changed.
/// The message a thread started with stands at the top level, also when only
/// reading its thread shows it.
async fn changed_places(
    history: &dyn ChannelHistory,
    comparison: &mut Comparison<'_>,
    mut top: Vec<ChannelPost>,
    noted: &[ThreadNote],
) -> Result<Vec<ReadPlace>, ConnectorError> {
    let call = comparison.call;
    let removals = |of_root: bool, root: Option<&str>| -> Vec<(&Removal, i64)> {
        noted
            .iter()
            .filter(|note| root.is_none_or(|root| note.thread == root))
            .filter_map(|note| Some((note, note.removed.as_ref()?)))
            .filter(|(note, removal)| (note.thread == removal.message) == of_root)
            .map(|(note, removal)| (removal, note.noted_us))
            .collect()
    };
    let mut threads: BTreeSet<String> = top
        .iter()
        .filter(|post| comparison.thread_moved(post))
        .map(|post| post.id.clone())
        .collect();
    threads.insert(call.root.to_owned());
    if !comparison.first() {
        // What happened to the message at the top level itself is known from
        // there, or from the note when it was removed.
        threads.extend(
            noted
                .iter()
                .filter(|note| {
                    note.removed
                        .as_ref()
                        .is_none_or(|removal| removal.message != note.thread)
                })
                .filter(|note| {
                    top.iter()
                        .find(|post| post.id == note.thread)
                        .is_none_or(|post| post.replies > 0)
                })
                .map(|note| note.thread.clone()),
        );
    }
    // A message at the top level has no replies yet that precede it.
    threads.remove(comparison.scope.message);

    let limit = history.limit();
    let mut places = Vec::new();
    for root in threads {
        let mut replies = history.thread(call.channel, &root).await?;
        let started_with = replies
            .iter()
            .position(|post| post.id == root)
            .map(|at| replies.remove(at));
        let listed = top.iter().find(|post| post.id == root);
        let counted = listed.map(|post| post.replies);
        if listed.is_none() && !comparison.first() {
            top.extend(started_with.clone());
        }
        let removals = removals(false, Some(&root));
        if root != call.root && !comparison.started_since(&root, &replies, &removals) {
            continue;
        }
        let changes = comparison.compare(Some(&root), &replies, &removals);
        if let Some((place, counted)) = comparison.next.threads.get_mut(&root).zip(counted) {
            place.replies = counted;
        }
        places.push((Some(root), started_with, most_recent(changes, limit)));
    }
    let changes = comparison.compare(None, &top, &removals(true, None));
    places.insert(0, (None, None, most_recent(changes, limit)));
    Ok(places)
}

/// The places in which something changed, as the agent reads them.
async fn sections(
    history: &dyn ChannelHistory,
    scope: CaptureScope<'_>,
    channel: &str,
    places: Vec<ReadPlace>,
) -> Vec<Section> {
    let mut sections = Vec::new();
    let mut shown: HashSet<String> = HashSet::new();
    for (root, started_with, (changes, left_out)) in places {
        if changes.is_empty() {
            continue;
        }
        shown.extend(changes.iter().map(|changed| changed.post.id.clone()));
        let entries = described(history, scope, changes).await;
        let thread = match root {
            None => None,
            Some(root) => {
                let started_with = started_with
                    .filter(|post| !post.removed && !shown.contains(&post.id))
                    .map(|post| [post]);
                Some(ThreadHead {
                    conversation: history.thread_conversation(channel, &root),
                    message: root,
                    started_with: match &started_with {
                        Some(post) => history.described(post).await.pop(),
                        None => None,
                    },
                })
            }
        };
        sections.push(Section {
            thread,
            left_out,
            entries,
        });
    }
    sections
}

async fn described(
    history: &dyn ChannelHistory,
    scope: CaptureScope<'_>,
    changes: Vec<Changed>,
) -> Vec<ChannelEntry> {
    let (posts, kinds): (Vec<ChannelPost>, Vec<Change>) = changes
        .into_iter()
        .map(|changed| (changed.post, changed.change))
        .unzip();
    history
        .described(&posts)
        .await
        .into_iter()
        .zip(posts.into_iter().zip(kinds))
        .map(|(mut message, (post, change))| {
            message.answer_to = match &post.origin {
                OriginEvidence::Present(origin) if post.own => {
                    answer_address(origin, scope.company.as_str(), scope.connector)
                        .map(|session: SessionRef| session.to_string())
                }
                _ => None,
            };
            ChannelEntry {
                message,
                change,
                files: post.files,
            }
        })
        .collect()
}

/// Whether `listing`, a thread as a reconnect found it, differs from what the
/// agent of its channel was `given`.
pub(super) fn thread_changed(given: &Given, listing: &ThreadListing) -> bool {
    let Some(place) = given.threads.get(&listing.thread) else {
        return listing.posts.iter().any(|post| {
            happened_since(
                (post.written_at, post.edited_at),
                given.called_us,
                given.read_us,
            )
        });
    };
    let listed: HashSet<&str> = listing.posts.iter().map(|post| post.id.as_str()).collect();
    if place.posts.keys().any(|id| !listed.contains(id.as_str())) {
        return true;
    }
    listing
        .posts
        .iter()
        .any(|post| match place.posts.get(&post.id) {
            Some(known) => {
                post.removed
                    || post
                        .edited_at
                        .is_some_and(|at| micros(at) > known.version_us)
            }
            None => {
                !post.removed
                    && happened_since(
                        (post.written_at, post.edited_at),
                        place.through_us,
                        given.read_us,
                    )
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use instrukt_core::ids::ProjectSlug;

    const DAY: i64 = 86_400;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000 + second).unwrap()
    }

    fn post(id: &str, second: i64) -> ChannelPost {
        ChannelPost {
            id: id.to_owned(),
            author: "UANNA".to_owned(),
            own: false,
            origin: OriginEvidence::Absent,
            written_at: at(second),
            edited_at: None,
            removed: false,
            text: id.to_owned(),
            files: Vec::new(),
            replies: 0,
            latest_reply: None,
        }
    }

    /// What a call written at `second` finds in the thread `root`, and what
    /// counts as given after it.
    fn called(
        before: Option<Given>,
        second: i64,
        listing: &[ChannelPost],
        removals: &[(&Removal, i64)],
    ) -> (Vec<(String, Change)>, Given) {
        let company = ProjectSlug::parse("acme").unwrap();
        let mut comparison = Comparison::new(
            CaptureScope {
                company: &company,
                connector: "slack",
                conversation: "C1/call",
                message: "call",
                receiving_session: None,
            },
            ChannelCall {
                channel: "C1",
                root: "call",
                written_at: at(second),
                version_at: at(second),
                now: at(second),
            },
            before,
        );
        let changes = comparison
            .compare(Some("root"), listing, removals)
            .into_iter()
            .map(|changed| (changed.post.id, changed.change))
            .collect();
        (changes, comparison.given())
    }

    #[test]
    fn the_most_recent_changes_are_kept_by_when_they_happened_and_shown_as_written() {
        let changed = |id: &str, written: i64, happened: i64| Changed {
            post: post(id, written),
            change: Change::New,
            at_us: micros(at(happened)),
        };
        let (kept, left_out) = most_recent(
            vec![
                changed("edited-just-now", 1, 9),
                changed("early", 2, 2),
                changed("late", 3, 3),
            ],
            2,
        );
        let kept: Vec<_> = kept.into_iter().map(|c| c.post.id).collect();
        assert_eq!(kept, ["edited-just-now", "late"]);
        assert!(left_out);
    }

    #[test]
    fn a_message_forgotten_after_thirty_days_is_not_new_again_but_its_change_is_given() {
        let listing = [post("old", 1), post("older", 0)];
        let (first, given) = called(None, 10, &listing, &[]);
        assert_eq!(first.len(), 2);
        let (none, given) = called(Some(given), 40 * DAY, &listing, &[]);
        assert_eq!(none, []);

        let edited_at = at(45 * DAY);
        let edited = ChannelPost {
            edited_at: Some(edited_at),
            ..post("old", 1)
        };
        let removal = Removal {
            message: "older".to_owned(),
            author: "UANNA".to_owned(),
            written_us: micros(at(0)),
        };
        let noted = micros(at(46 * DAY));
        let (changes, _) = called(Some(given), 50 * DAY, &[edited], &[(&removal, noted)]);
        assert_eq!(
            changes,
            [
                ("old".to_owned(), Change::Edited(edited_at)),
                ("older".to_owned(), Change::Removed),
            ]
        );
    }

    #[test]
    fn a_message_written_and_removed_between_two_calls_is_not_mentioned() {
        let (_, given) = called(None, 10, &[post("known", 1)], &[]);
        let gone = ChannelPost {
            removed: true,
            ..post("short-lived", 12)
        };
        let (changes, _) = called(Some(given), 20, &[post("known", 1), gone], &[]);
        assert_eq!(changes, []);
    }

    #[test]
    fn an_earlier_message_tried_again_leaves_later_ones_and_what_they_were_given() {
        let listing = [post("a", 1), post("b", 15), post("c", 25)];
        let (_, later) = called(None, 20, &listing, &[]);
        let (changes, given) = called(Some(later), 10, &listing, &[]);
        assert_eq!(changes, []);
        let (changes, _) = called(Some(given), 30, &listing, &[]);
        assert_eq!(changes, [("c".to_owned(), Change::New)]);
    }

    /// A channel whose threads, listed with the message they started with, are
    /// `threads`.
    struct Threads(BTreeMap<String, Vec<ChannelPost>>);

    #[async_trait::async_trait]
    impl ChannelHistory for Threads {
        fn limit(&self) -> usize {
            10
        }
        fn channel_of<'a>(&self, conversation: &'a str) -> &'a str {
            conversation
        }
        fn thread_conversation(&self, channel: &str, root: &str) -> String {
            format!("{channel}/{root}")
        }
        async fn top_level(
            &self,
            _: &str,
            _: TopLevel<'_>,
        ) -> Result<Vec<ChannelPost>, ConnectorError> {
            Ok(Vec::new())
        }
        async fn thread(&self, _: &str, root: &str) -> Result<Vec<ChannelPost>, ConnectorError> {
            Ok(self.0.get(root).cloned().unwrap_or_default())
        }
        async fn addressed(
            &self,
            _: &str,
            _: &str,
        ) -> Result<instrukt_connector::CapturedSource, ConnectorError> {
            Err(ConnectorError::new("no message is addressed here"))
        }
        async fn described(&self, _: &[ChannelPost]) -> Vec<Earlier> {
            Vec::new()
        }
    }

    /// The places of a call on day fifty that show a change, for an agent that
    /// was called on day one, and the threads it knows afterwards.
    async fn places_on_day_fifty(
        threads: &Threads,
        noted: &[ThreadNote],
    ) -> (Vec<(Option<String>, Vec<(String, Change)>)>, Vec<String>) {
        let (_, mut given) = called(None, DAY, &[], &[]);
        given.threads.clear();
        given.top.through_us = given.called_us;
        let company = ProjectSlug::parse("acme").unwrap();
        let mut comparison = Comparison::new(
            CaptureScope {
                company: &company,
                connector: "slack",
                conversation: "C1/call",
                message: "call",
                receiving_session: None,
            },
            ChannelCall {
                channel: "C1",
                root: "call",
                written_at: at(50 * DAY),
                version_at: at(50 * DAY),
                now: at(50 * DAY),
            },
            Some(given),
        );
        let places = changed_places(threads, &mut comparison, Vec::new(), noted)
            .await
            .unwrap()
            .into_iter()
            .filter(|(_, _, (changes, _))| !changes.is_empty())
            .map(|(root, _, (changes, _))| {
                let changes = changes.into_iter().map(|c| (c.post.id, c.change));
                (root, changes.collect())
            })
            .collect();
        (places, comparison.given().threads.into_keys().collect())
    }

    fn noted(thread: &str, removed: Option<(&str, i64)>) -> ThreadNote {
        ThreadNote {
            thread: thread.to_owned(),
            noted_us: micros(at(45 * DAY)),
            removed: removed.map(|(message, written)| Removal {
                message: message.to_owned(),
                author: "UANNA".to_owned(),
                written_us: micros(at(written)),
            }),
        }
    }

    #[tokio::test]
    async fn an_old_message_of_the_top_level_is_removed_there_and_leaves_no_thread() {
        let gone = noted("old", Some(("old", 1)));
        let (places, threads) = places_on_day_fifty(&Threads(BTreeMap::new()), &[gone]).await;
        assert_eq!(places, [(None, vec![("old".to_owned(), Change::Removed)])]);
        assert!(threads.is_empty());
    }

    #[tokio::test]
    async fn a_top_level_message_written_and_removed_long_before_the_call_is_not_mentioned() {
        let gone = noted("short-lived", Some(("short-lived", 5 * DAY)));
        let (places, _) = places_on_day_fifty(&Threads(BTreeMap::new()), &[gone]).await;
        assert_eq!(places, []);
    }

    #[tokio::test]
    async fn an_old_message_of_the_top_level_is_edited_there_and_its_late_reply_in_its_thread() {
        let edited_at = at(45 * DAY);
        let root = ChannelPost {
            edited_at: Some(edited_at),
            ..post("old", 1)
        };
        let listing = vec![root, post("late", 44 * DAY)];
        let threads = Threads(BTreeMap::from([("old".to_owned(), listing)]));
        let (places, _) = places_on_day_fifty(&threads, &[noted("old", None)]).await;
        assert_eq!(
            places,
            [
                (None, vec![("old".to_owned(), Change::Edited(edited_at))]),
                (
                    Some("old".to_owned()),
                    vec![("late".to_owned(), Change::New)]
                ),
            ]
        );
    }
}
