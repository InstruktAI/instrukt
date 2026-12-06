//! In-memory keyed FIFO + chronological-order scheduler for [`super::KeyedConsumerRuntime`].
use std::collections::HashMap;

#[derive(Debug)]
pub(super) struct KeyedScheduler<T> {
    max_in_flight: usize,
    active: HashMap<String, u64>,
    /// Per-key waiting items sorted descending by `(order_key, token)` so
    /// `Vec::pop` promotes the lowest `(order_key, token)` in O(1).
    queues: HashMap<String, Vec<(Option<i64>, u64, T)>>,
    in_flight_count: usize,
    next_token: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum EnqueueDecision<T> {
    RunNow { token: u64, key: String, item: T },
    Queued { token: u64 },
}

impl<T> KeyedScheduler<T> {
    pub(super) fn new(max_in_flight: usize) -> Self {
        Self {
            max_in_flight,
            active: HashMap::new(),
            queues: HashMap::new(),
            in_flight_count: 0,
            next_token: 1,
        }
    }

    pub(super) fn available_slots(&self) -> usize {
        self.max_in_flight.saturating_sub(self.in_flight_count)
    }

    pub(super) fn enqueue(
        &mut self,
        key: String,
        order_key: Option<i64>,
        item: T,
    ) -> EnqueueDecision<T> {
        let token = self.next_token;
        self.next_token += 1;
        self.in_flight_count += 1;
        if let std::collections::hash_map::Entry::Vacant(slot) = self.active.entry(key.clone()) {
            slot.insert(token);
            EnqueueDecision::RunNow { token, key, item }
        } else {
            let queue = self.queues.entry(key).or_default();
            let pos = queue
                .iter()
                .position(|(existing_order, existing_token, _)| {
                    (order_key, token) > (*existing_order, *existing_token)
                })
                .unwrap_or(queue.len());
            queue.insert(pos, (order_key, token, item));
            EnqueueDecision::Queued { token }
        }
    }

    pub(super) fn complete(&mut self, key: &str, token: u64) -> Option<(u64, T)> {
        self.in_flight_count = self.in_flight_count.saturating_sub(1);
        if self.active.get(key) != Some(&token) {
            return None;
        }
        self.active.remove(key);
        let next = self.queues.get_mut(key).and_then(Vec::pop);
        if self.queues.get(key).is_some_and(Vec::is_empty) {
            self.queues.remove(key);
        }
        if let Some((_, next_token, next_item)) = next {
            self.active.insert(key.to_owned(), next_token);
            Some((next_token, next_item))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_keys_run_concurrently_while_same_key_queues_fifo() {
        let mut sched = KeyedScheduler::new(4);
        assert_eq!(sched.available_slots(), 4);

        let EnqueueDecision::RunNow { token: t1, .. } = sched.enqueue("k1".into(), None, "a1")
        else {
            panic!("first message for k1 must run immediately");
        };
        assert!(matches!(
            sched.enqueue("k2".into(), None, "b1"),
            EnqueueDecision::RunNow { item: "b1", .. }
        ));
        assert!(matches!(
            sched.enqueue("k1".into(), None, "a2"),
            EnqueueDecision::Queued { .. }
        ));
        assert!(matches!(
            sched.enqueue("k1".into(), None, "a3"),
            EnqueueDecision::Queued { .. }
        ));
        assert_eq!(sched.available_slots(), 0);

        let (t2, next) = sched.complete("k1", t1).expect("a2 promoted");
        assert_eq!(next, "a2");
        assert_eq!(sched.available_slots(), 1);

        let (t3, next) = sched.complete("k1", t2).expect("a3 promoted");
        assert_eq!(next, "a3");
        assert!(sched.complete("k1", t3).is_none());
        assert_eq!(sched.available_slots(), 3);
    }

    #[test]
    fn waiting_same_key_items_promote_by_order_key_with_fifo_tie_break() {
        let mut sched = KeyedScheduler::new(5);
        let EnqueueDecision::RunNow { token: t1, .. } =
            sched.enqueue("k1".into(), Some(50), "active")
        else {
            panic!("first message must run");
        };
        assert!(matches!(
            sched.enqueue("k1".into(), Some(200), "late"),
            EnqueueDecision::Queued { .. }
        ));
        assert!(matches!(
            sched.enqueue("k1".into(), Some(100), "early-first"),
            EnqueueDecision::Queued { .. }
        ));
        assert!(matches!(
            sched.enqueue("k1".into(), Some(100), "early-second"),
            EnqueueDecision::Queued { .. }
        ));

        let (t2, first) = sched.complete("k1", t1).expect("early-first promoted");
        assert_eq!(first, "early-first");
        let (t3, second) = sched.complete("k1", t2).expect("early-second promoted");
        assert_eq!(second, "early-second");
        let (t4, third) = sched.complete("k1", t3).expect("late promoted");
        assert_eq!(third, "late");
        assert!(sched.complete("k1", t4).is_none());
    }

    #[test]
    fn retry_after_completion_releases_key_slot_for_newer_ready_message() {
        let mut sched = KeyedScheduler::new(4);
        let EnqueueDecision::RunNow { token: t1, .. } =
            sched.enqueue("k1".into(), Some(100), "failing")
        else {
            panic!("first message must run");
        };
        assert!(matches!(
            sched.enqueue("k1".into(), Some(200), "newer"),
            EnqueueDecision::Queued { .. }
        ));
        let (t2, promoted) = sched.complete("k1", t1).expect("newer promoted");
        assert_eq!(promoted, "newer");
        assert!(sched.complete("k1", t2).is_none());
        assert_eq!(sched.available_slots(), 4);
    }
}
