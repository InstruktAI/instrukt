//! The waiting graph of a project's work (`dependencies-and-holds`): what
//! each todo waits on, and the cycles its edges and memberships make. Pure
//! rules over records, independent of where the records are kept: a
//! command's check of the graph it read and its transaction's check of the
//! graph it commits to apply the same ones.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use instrukt_core::ids::TodoSlug;

use super::_model::{TodoId, TodoRecord};
use crate::evidence::TodoStatus;

/// Whether a record in `status` counts as a current member of its group
/// (`dependencies-and-holds`): withdrawal takes a child out immediately, even
/// while recovery is possible; active, iceboxed, structural-holder and
/// delivered children all count.
pub(crate) fn counts_as_member(status: TodoStatus) -> bool {
    match status {
        TodoStatus::Active
        | TodoStatus::Iceboxed
        | TodoStatus::StructuralHolder
        | TodoStatus::Delivered => true,
        TodoStatus::Removed => false,
    }
}

/// Whether `record` is a completed structural holder: `Delivered` with at
/// least one retained counted member (`dependencies-and-holds`, `todos`).
pub(crate) fn is_completed_holder<'a>(
    record: &TodoRecord,
    records: impl IntoIterator<Item = &'a TodoRecord>,
) -> bool {
    record.status == TodoStatus::Delivered
        && records.into_iter().any(|child| {
            child.group.as_ref().is_some_and(|g| g.id == record.id)
                && counts_as_member(child.status)
        })
}

/// Compact project membership node for structural-holder completion
/// (`dependencies-and-holds`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GroupNode {
    pub id: TodoId,
    pub status: TodoStatus,
    pub group: Option<TodoId>,
}

impl GroupNode {
    pub(crate) fn of(record: &TodoRecord) -> Self {
        Self {
            id: record.id.clone(),
            status: record.status,
            group: record.group.as_ref().map(|g| g.id.clone()),
        }
    }
}

/// The holder identities in the upward group chains starting at `seeds` (each
/// seed itself plus every ancestor reachable through `group`).
pub(crate) fn ancestor_chains(nodes: &[GroupNode], seeds: &[TodoId]) -> BTreeSet<TodoId> {
    let by_id: BTreeMap<&TodoId, &GroupNode> = nodes.iter().map(|n| (&n.id, n)).collect();
    let mut allowed = BTreeSet::new();
    for seed in seeds {
        let mut current = Some(seed);
        while let Some(id) = current {
            if !allowed.insert(id.clone()) {
                break;
            }
            current = by_id.get(id).and_then(|node| node.group.as_ref());
        }
    }
    allowed
}

/// The structural holders in `nodes` that qualify to transition to `Delivered`
/// through their counted children, innermost first and independent of slice
/// order (`dependencies-and-holds`).
///
/// Only `StructuralHolder` rows with at least one counted member (`!Removed`)
/// and zero blocking members (`Active`, `Iceboxed`, or unresolved
/// `StructuralHolder`) transition, each at most once. Holders in `protected`
/// (open withdrawal intent) stay open and keep their ancestors waiting. When
/// `scope` is `Some`, only holders in `scope` may transition.
pub(crate) fn completable_holders(
    nodes: &[GroupNode],
    protected: &BTreeSet<TodoId>,
    scope: Option<&BTreeSet<TodoId>>,
) -> Vec<TodoId> {
    let index_by_id: BTreeMap<&TodoId, usize> = nodes
        .iter()
        .enumerate()
        .map(|(idx, node)| (&node.id, idx))
        .collect();
    let mut total_members = vec![0usize; nodes.len()];
    let mut blocking_members = vec![0usize; nodes.len()];
    for node in nodes {
        if !counts_as_member(node.status) {
            continue;
        }
        let Some(parent_id) = &node.group else {
            continue;
        };
        let Some(&parent_idx) = index_by_id.get(parent_id) else {
            continue;
        };
        // Non-empty membership is tracked separately from blocking count so an
        // empty or all-removed holder never completes vacuously.
        total_members[parent_idx] += 1;
        match node.status {
            TodoStatus::Delivered => {}
            TodoStatus::Active | TodoStatus::Iceboxed | TodoStatus::StructuralHolder => {
                blocking_members[parent_idx] += 1;
            }
            TodoStatus::Removed => {}
        }
    }

    let is_eligible = |idx: usize, blocking: &[usize]| -> bool {
        let node = &nodes[idx];
        node.status == TodoStatus::StructuralHolder
            && !protected.contains(&node.id)
            && scope.is_none_or(|allowed| allowed.contains(&node.id))
            && total_members[idx] > 0
            && blocking[idx] == 0
    };

    let mut queued = vec![false; nodes.len()];
    let mut queue = VecDeque::new();
    for &idx in index_by_id.values() {
        if is_eligible(idx, &blocking_members) {
            queued[idx] = true;
            queue.push_back(idx);
        }
    }

    let mut completed = Vec::new();
    while let Some(idx) = queue.pop_front() {
        completed.push(nodes[idx].id.clone());
        let Some(parent_id) = &nodes[idx].group else {
            continue;
        };
        let Some(&parent_idx) = index_by_id.get(parent_id) else {
            continue;
        };
        blocking_members[parent_idx] = blocking_members[parent_idx].saturating_sub(1);
        if !queued[parent_idx] && is_eligible(parent_idx, &blocking_members) {
            queued[parent_idx] = true;
            queue.push_back(parent_idx);
        }
    }
    completed
}

/// A todo as the waiting graph sees it (`dependencies-and-holds`): its
/// prerequisites, its group, and whether it is a structural holder, which
/// waits on its children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WaitNode {
    pub id: TodoId,
    pub slug: TodoSlug,
    pub after: Vec<TodoId>,
    pub group: Option<TodoId>,
    pub holder: bool,
    pub live: bool,
    /// A local item, rather than a listing copy.
    pub local: bool,
}

impl WaitNode {
    /// `record` as the waiting graph sees it; `local` for a local item's
    /// record, rather than a listing copy's.
    pub(crate) fn of(record: &TodoRecord, local: bool) -> Self {
        Self {
            id: record.id.clone(),
            slug: record.slug.clone(),
            after: record.after.iter().map(|r| r.id.clone()).collect(),
            group: record.group.as_ref().map(|g| g.id.clone()),
            holder: record.status == TodoStatus::StructuralHolder,
            live: record.is_live(),
            local,
        }
    }
}

/// What `of` waits on in `graph` (`dependencies-and-holds`): its
/// prerequisites, and for a structural holder its children, a listing
/// copy's only while it is live. A prerequisite the graph does not hold is
/// named all the same; what it waits on is unknown.
pub(crate) fn waits_on<'g>(graph: &'g [WaitNode], of: &'g WaitNode) -> Vec<&'g TodoId> {
    let mut next: Vec<&TodoId> = of.after.iter().collect();
    if of.holder {
        next.extend(
            graph
                .iter()
                .filter(|c| c.group.as_ref() == Some(&of.id) && (c.local || c.live))
                .map(|c| &c.id),
        );
    }
    next
}

/// The first cycle of waiting ([`waits_on`]) through one of `through` in
/// `graph`: the one rule both a command's check of the graph it read and
/// its transaction's check of the graph it commits to apply.
pub(crate) fn first_cycle(graph: &[WaitNode], through: &[TodoId]) -> Option<Vec<TodoSlug>> {
    let node = |id: &TodoId| graph.iter().find(|n| &n.id == id);
    let waits = |of: &WaitNode| -> Vec<&WaitNode> {
        waits_on(graph, of).into_iter().filter_map(node).collect()
    };
    for start in through.iter().filter_map(node) {
        let mut stack: Vec<Vec<&WaitNode>> = waits(start)
            .into_iter()
            .map(|next| vec![start, next])
            .collect();
        let mut seen: BTreeSet<&TodoId> = BTreeSet::new();
        while let Some(path) = stack.pop() {
            let Some(last) = path.last().copied() else {
                continue;
            };
            if last.id == start.id {
                return Some(path.iter().map(|n| n.slug.clone()).collect());
            }
            if !seen.insert(&last.id) {
                continue;
            }
            for next in waits(last) {
                let mut longer = path.clone();
                longer.push(next);
                stack.push(longer);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node of the waiting graph named `slug`, its identity derived from
    /// the slug's first letter.
    fn node(slug: &str, after: &[&str], group: Option<&str>) -> WaitNode {
        let id = |slug: &str| TodoId::parse(&format!("{:02x}", slug.as_bytes()[0]).repeat(16));
        WaitNode {
            id: id(slug).unwrap(),
            slug: TodoSlug::parse(slug).unwrap(),
            after: after.iter().map(|a| id(a).unwrap()).collect(),
            group: group.map(|g| id(g).unwrap()),
            holder: false,
            live: true,
            local: true,
        }
    }

    fn holder(mut node: WaitNode) -> WaitNode {
        node.holder = true;
        node
    }

    #[test]
    fn a_prerequisite_on_a_holder_whose_member_waits_on_the_dependent_is_a_cycle() {
        // H holds X and, through a membership committed meanwhile, B; B
        // waits on A; A now waits on H.
        let graph = [
            node("alpha", &["hold"], None),
            node("beta", &["alpha"], Some("hold")),
            holder(node("hold", &[], None)),
            node("xray", &[], Some("hold")),
        ];
        let cycle = first_cycle(&graph, &[graph[0].id.clone()]).unwrap();
        let names: Vec<&str> = cycle.iter().map(TodoSlug::as_str).collect();
        assert_eq!(names, ["alpha", "hold", "beta", "alpha"]);
    }

    #[test]
    fn edges_committed_from_both_ends_of_a_pair_are_a_cycle() {
        let graph = [
            node("alpha", &["beta"], None),
            node("beta", &["alpha"], None),
        ];
        assert!(first_cycle(&graph, &[graph[0].id.clone()]).is_some());
    }

    #[test]
    fn a_withdrawn_listing_copy_is_no_member_its_holder_waits_on() {
        let mut gone = node("beta", &["alpha"], Some("hold"));
        gone.local = false;
        gone.live = false;
        let graph = [
            node("alpha", &["hold"], None),
            gone,
            holder(node("hold", &[], None)),
        ];
        assert_eq!(first_cycle(&graph, &[graph[0].id.clone()]), None);
    }

    fn gid(tag: &str) -> TodoId {
        let byte = tag.as_bytes()[0];
        let second = tag.as_bytes().get(1).copied().unwrap_or(byte);
        TodoId::parse(&format!("{byte:02x}{second:02x}").repeat(8)).unwrap()
    }

    fn gnode(tag: &str, status: TodoStatus, group: Option<&str>) -> GroupNode {
        GroupNode {
            id: gid(tag),
            status,
            group: group.map(gid),
        }
    }

    #[test]
    fn nested_holders_complete_bottom_up_regardless_of_input_order() {
        let forward = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("in", TodoStatus::StructuralHolder, Some("ou")),
            gnode("c1", TodoStatus::Delivered, Some("in")),
            gnode("c2", TodoStatus::Delivered, Some("ou")),
        ];
        let reversed: Vec<GroupNode> = forward.iter().rev().cloned().collect();
        let none = BTreeSet::new();

        let first = completable_holders(&forward, &none, None);
        assert_eq!(first, vec![gid("in"), gid("ou")]);
        assert_eq!(completable_holders(&reversed, &none, None), first);
    }

    #[test]
    fn already_delivered_holders_are_not_returned_again() {
        let nodes = vec![
            gnode("ou", TodoStatus::Delivered, None),
            gnode("in", TodoStatus::Delivered, Some("ou")),
            gnode("c1", TodoStatus::Delivered, Some("in")),
            gnode("c2", TodoStatus::Delivered, Some("ou")),
        ];
        assert!(completable_holders(&nodes, &BTreeSet::new(), None).is_empty());
    }

    #[test]
    fn empty_holder_stays_open_and_blocks_outer_holder() {
        let nodes = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("em", TodoStatus::StructuralHolder, Some("ou")),
            gnode("d1", TodoStatus::Delivered, Some("ou")),
        ];
        assert!(completable_holders(&nodes, &BTreeSet::new(), None).is_empty());
    }

    #[test]
    fn holder_with_only_removed_children_stays_open_and_blocks_outer_holder() {
        let nodes = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("rm", TodoStatus::StructuralHolder, Some("ou")),
            gnode("r1", TodoStatus::Removed, Some("rm")),
            gnode("d1", TodoStatus::Delivered, Some("ou")),
        ];
        assert!(completable_holders(&nodes, &BTreeSet::new(), None).is_empty());
        assert!(!counts_as_member(TodoStatus::Removed));
        assert!(counts_as_member(TodoStatus::Delivered));
        assert!(counts_as_member(TodoStatus::Active));
        assert!(counts_as_member(TodoStatus::Iceboxed));
        assert!(counts_as_member(TodoStatus::StructuralHolder));
    }

    #[test]
    fn removed_sibling_does_not_block_holder_completion() {
        let nodes = vec![
            gnode("h1", TodoStatus::StructuralHolder, None),
            gnode("d1", TodoStatus::Delivered, Some("h1")),
            gnode("r1", TodoStatus::Removed, Some("h1")),
        ];
        assert_eq!(
            completable_holders(&nodes, &BTreeSet::new(), None),
            vec![gid("h1")]
        );
    }

    #[test]
    fn active_inner_child_blocks_nested_holder_completion() {
        let nodes = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("in", TodoStatus::StructuralHolder, Some("ou")),
            gnode("d1", TodoStatus::Delivered, Some("in")),
            gnode("b1", TodoStatus::Active, Some("in")),
            gnode("d2", TodoStatus::Delivered, Some("ou")),
        ];
        assert!(completable_holders(&nodes, &BTreeSet::new(), None).is_empty());
    }

    #[test]
    fn iceboxed_inner_child_blocks_nested_holder_completion() {
        let nodes = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("in", TodoStatus::StructuralHolder, Some("ou")),
            gnode("d1", TodoStatus::Delivered, Some("in")),
            gnode("b1", TodoStatus::Iceboxed, Some("in")),
            gnode("d2", TodoStatus::Delivered, Some("ou")),
        ];
        assert!(completable_holders(&nodes, &BTreeSet::new(), None).is_empty());
    }

    #[test]
    fn moved_members_complete_source_group_and_block_destination_group() {
        let none = BTreeSet::new();
        // Moving active child `m1` from `h1` to `h2` leaves `h1` with only delivered `d1`
        // while `h2` gains an active blocker.
        let nodes = vec![
            gnode("h1", TodoStatus::StructuralHolder, None),
            gnode("h2", TodoStatus::StructuralHolder, None),
            gnode("d1", TodoStatus::Delivered, Some("h1")),
            gnode("d2", TodoStatus::Delivered, Some("h2")),
            gnode("m1", TodoStatus::Active, Some("h2")),
        ];
        let scope = ancestor_chains(&nodes, &[gid("h1"), gid("h2")]);
        assert_eq!(
            completable_holders(&nodes, &none, Some(&scope)),
            vec![gid("h1")]
        );
    }

    #[test]
    fn scoped_chains_ignore_unrelated_qualifying_holders() {
        let nodes = vec![
            gnode("u1", TodoStatus::StructuralHolder, None),
            gnode("ud", TodoStatus::Delivered, Some("u1")),
            gnode("t1", TodoStatus::StructuralHolder, None),
            gnode("td", TodoStatus::Delivered, Some("t1")),
        ];
        let scope = ancestor_chains(&nodes, &[gid("t1")]);
        assert_eq!(
            completable_holders(&nodes, &BTreeSet::new(), Some(&scope)),
            vec![gid("t1")]
        );
    }

    #[test]
    fn unscoped_completion_includes_all_qualifying_holders_and_ignores_unknown_parents() {
        let nodes = vec![
            gnode("u1", TodoStatus::StructuralHolder, None),
            gnode("ud", TodoStatus::Delivered, Some("u1")),
            gnode("t1", TodoStatus::StructuralHolder, None),
            gnode("td", TodoStatus::Delivered, Some("t1")),
            gnode("or", TodoStatus::Delivered, Some("zz")),
        ];
        assert_eq!(
            completable_holders(&nodes, &BTreeSet::new(), None),
            vec![gid("t1"), gid("u1")]
        );
    }

    #[test]
    fn protected_inner_holder_stays_open_and_keeps_outer_waiting() {
        let nested = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("in", TodoStatus::StructuralHolder, Some("ou")),
            gnode("d1", TodoStatus::Delivered, Some("in")),
        ];
        let inner_protected = BTreeSet::from([gid("in")]);
        assert!(completable_holders(&nested, &inner_protected, None).is_empty());
    }

    #[test]
    fn protected_outer_holder_stays_open_while_unprotected_inner_completes() {
        let nested = vec![
            gnode("ou", TodoStatus::StructuralHolder, None),
            gnode("in", TodoStatus::StructuralHolder, Some("ou")),
            gnode("d1", TodoStatus::Delivered, Some("in")),
        ];
        let outer_protected = BTreeSet::from([gid("ou")]);
        assert_eq!(
            completable_holders(&nested, &outer_protected, None),
            vec![gid("in")]
        );
    }

    #[test]
    fn cyclic_holders_never_complete() {
        let cyclic = vec![
            gnode("a1", TodoStatus::StructuralHolder, Some("b1")),
            gnode("b1", TodoStatus::StructuralHolder, Some("a1")),
            gnode("s1", TodoStatus::StructuralHolder, Some("s1")),
        ];
        assert!(completable_holders(&cyclic, &BTreeSet::new(), None).is_empty());
    }
}
