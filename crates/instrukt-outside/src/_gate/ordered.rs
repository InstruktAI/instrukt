//! Ordered multi-destination coordination under [`Gate`]
//! (`project/instrukt/design/architecture/outside-gate`, An ordered call).

use std::collections::HashMap;
use std::future::Future;
use std::time::{Duration, Instant};

use jiff::Timestamp;

use super::{CallerWait, Gate, PAUSE_SLICE, Settings, Wait};
use crate::_judgment::{Attempted, Extent, Tried};
use crate::_key::Key;

/// Wait budget for [`Gate::call_ordered_async`].
///
/// Distinguishes unbounded waiting, a non-pausing single pass over ready
/// destinations, and an absolute monotonic deadline shared across passes,
/// pauses, and in-flight tries. `Until(None)` represents an overflowed
/// positive budget that cannot open another pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderedBudget {
    /// Wait across passes until one destination is accepted, all retire, or
    /// `stop` is requested.
    UntilReturns,
    /// Visit each ready destination at most once without pausing between
    /// passes.
    SinglePass,
    /// Absolute monotonic deadline (`None` when a positive duration could not
    /// be represented on the monotonic clock).
    Until(Option<Instant>),
}

impl OrderedBudget {
    /// Captures an ordered wait budget from a [`CallerWait`] against `gate`'s
    /// monotonic source.
    pub fn from_caller_wait(gate: &Gate, caller_wait: CallerWait) -> Self {
        match caller_wait {
            CallerWait::UntilReturns => Self::UntilReturns,
            CallerWait::Within(duration) if duration.is_zero() => Self::SinglePass,
            CallerWait::Within(duration) => Self::Until(gate.monotonic().checked_add(duration)),
        }
    }
}

/// Domain decision on a completed try (`Tried::Done`) during an ordered call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderedDecision<A, R> {
    /// The result satisfies the operation; end immediately.
    Accept(A),
    /// Completed non-answer; retire this destination for the current call and
    /// continue to the next remaining destination.
    Continue(R),
}

/// Terminal failure evidence recorded for a destination retired during an
/// ordered call. Temporary unavailability never enters this list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderedFailure<R, E> {
    /// The destination completed a try that the caller declined via
    /// [`OrderedDecision::Continue`].
    Completed { index: usize, value: R },
    /// The destination failed with a non-temporary defect (`Tried::Defect`).
    Defect { index: usize, error: E },
}

/// Outcome of [`Gate::call_ordered_async`].
#[derive(Debug)]
pub enum Ordered<A, R, E> {
    /// First accepted completed result.
    Accepted(A),
    /// Every destination retired without acceptance and no temporary wait
    /// remains.
    Exhausted(Vec<OrderedFailure<R, E>>),
    /// At least one destination still has temporary unfinished work beyond the
    /// caller's budget.
    Wait(Wait),
    /// Cancelled via `stop` before completing.
    Stopped,
}

enum Eligibility {
    /// At least one remaining position's hold has elapsed.
    Ready,
    /// All remaining positions are held; carries the earliest hold.
    Held(Wait),
}

impl Gate {
    /// Coordinates a repeatable async operation across ordered destination
    /// `keys` under one retry authority and one shared `budget`.
    ///
    /// Each pass visits remaining keys at most once in declared order via
    /// `call_async(..., CallerWait::Within(Duration::ZERO), ...)`. Accepted
    /// completions end immediately; declined completions and defects retire
    /// their position for this call; only temporarily unavailable positions
    /// remain eligible for later passes.
    pub async fn call_ordered_async<T, A, R, E, Fut>(
        &self,
        keys: &[Key],
        settings: &Settings<'_>,
        budget: OrderedBudget,
        stop: &(dyn Fn() -> bool + Sync),
        mut try_one: impl FnMut(usize) -> Fut,
        mut decide: impl FnMut(usize, T) -> OrderedDecision<A, R>,
    ) -> Ordered<A, R, E>
    where
        Fut: Future<Output = Tried<T, E>>,
    {
        if stop() {
            return Ordered::Stopped;
        }
        if keys.is_empty() {
            return Ordered::Exhausted(Vec::new());
        }

        let mut remaining: Vec<usize> = (0..keys.len()).collect();
        let mut terminal: Vec<OrderedFailure<R, E>> = Vec::new();
        // `Extent::Call` waits hold back no other call in `entries`, so track
        // them per position for this operation's own pass and pause decisions.
        let mut call_waits: HashMap<usize, Wait> = HashMap::new();

        loop {
            if stop() {
                return Ordered::Stopped;
            }
            if remaining.is_empty() {
                return Ordered::Exhausted(terminal);
            }

            if let OrderedBudget::Until(deadline) = budget {
                let elapsed = deadline.is_none_or(|bound| self.monotonic() >= bound);
                if elapsed {
                    return Ordered::Wait(self.wait_on_expiry(keys, &remaining, &call_waits));
                }
            }

            let mut next_remaining = Vec::with_capacity(remaining.len());
            let mut pass_waits: HashMap<usize, Wait> = HashMap::new();

            for pos in 0..remaining.len() {
                let idx = remaining[pos];
                if stop() {
                    return Ordered::Stopped;
                }

                let now = self.now();
                let mono = self.monotonic();
                if let Some(local) = call_waits.get(&idx) {
                    if local.holds_at(now, mono) {
                        pass_waits.insert(idx, local.clone());
                        next_remaining.push(idx);
                        continue;
                    }
                    call_waits.remove(&idx);
                }

                let attempted = match budget {
                    OrderedBudget::Until(deadline) => {
                        if let Some(held) = self.waiting_at(&keys[idx], now, mono) {
                            pass_waits.insert(idx, held);
                            next_remaining.push(idx);
                            continue;
                        }
                        let remaining_time = deadline
                            .map(|bound| bound.saturating_duration_since(self.monotonic()))
                            .unwrap_or(Duration::ZERO);
                        if remaining_time.is_zero() {
                            next_remaining.extend_from_slice(&remaining[pos..]);
                            return Ordered::Wait(self.wait_on_expiry(
                                keys,
                                &next_remaining,
                                &call_waits,
                            ));
                        }
                        let fut = self.call_async(
                            &keys[idx],
                            settings,
                            CallerWait::Within(Duration::ZERO),
                            stop,
                            || try_one(idx),
                        );
                        match tokio::time::timeout(remaining_time, fut).await {
                            Ok(attempted) => attempted,
                            Err(_) => {
                                if stop() {
                                    return Ordered::Stopped;
                                }
                                next_remaining.extend_from_slice(&remaining[pos..]);
                                return Ordered::Wait(self.wait_on_expiry(
                                    keys,
                                    &next_remaining,
                                    &call_waits,
                                ));
                            }
                        }
                    }
                    OrderedBudget::UntilReturns | OrderedBudget::SinglePass => {
                        self.call_async(
                            &keys[idx],
                            settings,
                            CallerWait::Within(Duration::ZERO),
                            stop,
                            || try_one(idx),
                        )
                        .await
                    }
                };

                if stop() {
                    return Ordered::Stopped;
                }

                match attempted {
                    Attempted::Done(value) => match decide(idx, value) {
                        OrderedDecision::Accept(accepted) => {
                            if stop() {
                                return Ordered::Stopped;
                            }
                            return Ordered::Accepted(accepted);
                        }
                        OrderedDecision::Continue(refusal) => {
                            terminal.push(OrderedFailure::Completed {
                                index: idx,
                                value: refusal,
                            });
                        }
                    },
                    Attempted::Defect(error) => {
                        terminal.push(OrderedFailure::Defect { index: idx, error });
                    }
                    Attempted::Wait { wait, .. } => {
                        if wait.extent() == Extent::Call {
                            call_waits.insert(idx, wait.clone());
                        }
                        pass_waits.insert(idx, wait);
                        next_remaining.push(idx);
                    }
                }
            }

            remaining = next_remaining;
            if remaining.is_empty() {
                return Ordered::Exhausted(terminal);
            }

            match budget {
                OrderedBudget::SinglePass => {
                    return Ordered::Wait(self.earliest_after_single_pass(
                        keys,
                        &remaining,
                        &call_waits,
                        &pass_waits,
                    ));
                }
                OrderedBudget::Until(deadline) => {
                    if stop() {
                        return Ordered::Stopped;
                    }
                    match self.earliest_eligibility(keys, &remaining, &call_waits) {
                        Eligibility::Ready => continue,
                        Eligibility::Held(wait) => {
                            let now = self.now();
                            let mono = self.monotonic();
                            let target = wait.effective_until(now, mono);
                            let beyond =
                                deadline.is_none_or(|bound| target > bound || mono >= bound);
                            if beyond {
                                return Ordered::Wait(wait);
                            }
                            if !self.pause_until_due(&wait, deadline, stop).await {
                                return Ordered::Stopped;
                            }
                        }
                    }
                }
                OrderedBudget::UntilReturns => {
                    if stop() {
                        return Ordered::Stopped;
                    }
                    match self.earliest_eligibility(keys, &remaining, &call_waits) {
                        Eligibility::Ready => continue,
                        Eligibility::Held(wait) => {
                            if !self.pause_until_due(&wait, None, stop).await {
                                return Ordered::Stopped;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Later active hold for one destination across scope, key, and call-local
    /// waits at a single `(now, mono)` instant.
    fn destination_hold(
        &self,
        key: &Key,
        idx: usize,
        call_waits: &HashMap<usize, Wait>,
        now: Timestamp,
        mono: Instant,
    ) -> Option<Wait> {
        let gate_hold = self.waiting_at(key, now, mono);
        let local_hold = call_waits
            .get(&idx)
            .filter(|wait| wait.holds_at(now, mono))
            .cloned();
        match (gate_hold, local_hold) {
            (Some(a), Some(b)) => {
                if b.effective_until(now, mono) > a.effective_until(now, mono) {
                    Some(b)
                } else {
                    Some(a)
                }
            }
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    /// Resamples holds across `remaining` positions: returns the first ready
    /// position in declared order, or the earliest active hold across all
    /// positions (supplied order breaks ties).
    fn earliest_eligibility(
        &self,
        keys: &[Key],
        remaining: &[usize],
        call_waits: &HashMap<usize, Wait>,
    ) -> Eligibility {
        let now = self.now();
        let mono = self.monotonic();
        let mut best: Option<(Wait, Instant)> = None;
        for &idx in remaining {
            let Some(hold) = self.destination_hold(&keys[idx], idx, call_waits, now, mono) else {
                return Eligibility::Ready;
            };
            let until = hold.effective_until(now, mono);
            if best
                .as_ref()
                .is_none_or(|(_, best_until)| until < *best_until)
            {
                best = Some((hold, until));
            }
        }
        match best {
            Some((wait, _)) => Eligibility::Held(wait),
            None => Eligibility::Ready,
        }
    }

    /// Resolves the wait returned when a positive deadline expires: returns an
    /// immediately due detached call-only timeout if any remaining destination
    /// is ready, otherwise the earliest active hold across remaining positions.
    fn wait_on_expiry(
        &self,
        keys: &[Key],
        remaining: &[usize],
        call_waits: &HashMap<usize, Wait>,
    ) -> Wait {
        let now = self.now();
        let mono = self.monotonic();
        let mut best: Option<(Wait, Instant)> = None;
        for &idx in remaining {
            let Some(hold) = self.destination_hold(&keys[idx], idx, call_waits, now, mono) else {
                return Wait::detached_timeout(&keys[idx], now, mono);
            };
            let until = hold.effective_until(now, mono);
            if best
                .as_ref()
                .is_none_or(|(_, best_until)| until < *best_until)
            {
                best = Some((hold, until));
            }
        }
        match best {
            Some((wait, _)) => wait,
            None => Wait::detached_timeout(&keys[remaining[0]], now, mono),
        }
    }

    /// Resolves the earliest wait after a zero-budget single pass, preferring
    /// resampled active holds and falling back to the pass's recorded wait when
    /// an earlier hold elapsed during a later attempt.
    fn earliest_after_single_pass(
        &self,
        keys: &[Key],
        remaining: &[usize],
        call_waits: &HashMap<usize, Wait>,
        pass_waits: &HashMap<usize, Wait>,
    ) -> Wait {
        let now = self.now();
        let mono = self.monotonic();
        let mut best: Option<(Wait, Instant)> = None;
        for &idx in remaining {
            let candidate = self
                .destination_hold(&keys[idx], idx, call_waits, now, mono)
                .or_else(|| pass_waits.get(&idx).cloned())
                .unwrap_or_else(|| Wait::detached_timeout(&keys[idx], now, mono));
            let until = candidate.effective_until(now, mono);
            if best
                .as_ref()
                .is_none_or(|(_, best_until)| until < *best_until)
            {
                best = Some((candidate, until));
            }
        }
        match best {
            Some((wait, _)) => wait,
            None => Wait::detached_timeout(&keys[remaining[0]], now, mono),
        }
    }

    /// Pauses in bounded [`PAUSE_SLICE`] increments until `wait` no longer
    /// holds, `deadline` is reached, or `stop()` returns true. Returns `false`
    /// if cancelled via `stop()`.
    async fn pause_until_due(
        &self,
        wait: &Wait,
        deadline: Option<Instant>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> bool {
        while wait.holds_at(self.now(), self.monotonic()) {
            if stop() {
                return false;
            }
            let now = self.now();
            let mono = self.monotonic();
            if !wait.holds_at(now, mono) {
                break;
            }
            if let Some(bound) = deadline
                && mono >= bound
            {
                break;
            }
            let left = wait
                .effective_until(now, mono)
                .saturating_duration_since(mono);
            let capped = match deadline {
                Some(bound) => left.min(bound.saturating_duration_since(mono)),
                None => left,
            };
            tokio::time::sleep(capped.min(PAUSE_SLICE)).await;
        }
        !stop()
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};
    use std::time::{Duration, Instant};

    use jiff::Timestamp;

    use super::{Ordered, OrderedBudget, OrderedDecision, OrderedFailure};
    use crate::_gate::{Backoff, CallerWait, Gate, Settings};
    use crate::_judgment::{Attempted, Extent, Named, Reason, Tried, Unavailable};
    use crate::_key::Key;
    use crate::_report::{Episode, Record, Report};

    struct Fixture {
        gate: Gate,
        now: Arc<Mutex<Timestamp>>,
        mono: Arc<Mutex<Instant>>,
        records: Arc<Mutex<Vec<Record>>>,
    }

    impl Fixture {
        fn new() -> Self {
            let now = Arc::new(Mutex::new(
                "2026-11-20T10:00:00Z".parse::<Timestamp>().unwrap(),
            ));
            let mono = Arc::new(Mutex::new(Instant::now()));
            let records = Arc::new(Mutex::new(Vec::new()));
            let (clock, monotonic, sink) = (now.clone(), mono.clone(), records.clone());
            let gate = Gate::new(
                Arc::new(move || *clock.lock().unwrap()),
                Arc::new(move || *monotonic.lock().unwrap()),
                Report::to(move |record| sink.lock().unwrap().push(record.clone())),
            );
            Self {
                gate,
                now,
                mono,
                records,
            }
        }

        fn wall(&self) -> Timestamp {
            *self.now.lock().unwrap()
        }

        fn mono(&self) -> Instant {
            *self.mono.lock().unwrap()
        }

        fn advance_mono(&self, by: Duration) {
            *self.mono.lock().unwrap() += by;
        }

        fn advance_wall(&self, seconds: i64) {
            *self.now.lock().unwrap() += jiff::SignedDuration::from_secs(seconds);
        }
    }

    fn key(slot: &str) -> Key {
        Key::new("svc", [slot]).item("m")
    }

    fn down(extent: Extent, named: Option<Named>) -> Tried<&'static str, &'static str> {
        Tried::Unavailable(
            Unavailable {
                reason: Reason::Unavailable { status: Some(503) },
                extent,
                named,
            },
            "transient-diagnostic",
        )
    }

    #[test]
    fn skips_held_key_in_favor_of_ready_alternative_and_resumes_after_expiry() {
        let f = Fixture::new();
        let keys = [key("first"), key("second")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(10), Duration::from_secs(60)).unwrap(),
            ..Settings::default()
        };
        // Pre-cool `first`.
        let pre = f
            .gate
            .attempt(&keys[0], &settings, || down(Extent::Scope, None));
        assert!(matches!(pre, Attempted::Wait { .. }));

        let visited = Arc::new(Mutex::new(Vec::new()));
        let visited_c = visited.clone();
        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |idx| {
                visited_c.lock().unwrap().push(idx);
                async move { Tried::<&'static str, &'static str>::Done("from-second") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert!(matches!(outcome, Ordered::Accepted("from-second")));
        assert_eq!(*visited.lock().unwrap(), vec![1]);

        // Advance past cooldown: `first` is tried again first.
        f.advance_mono(Duration::from_secs(10));
        visited.lock().unwrap().clear();
        let visited_c = visited.clone();
        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |idx| {
                visited_c.lock().unwrap().push(idx);
                async move { Tried::<&'static str, &'static str>::Done("from-first") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert!(matches!(outcome, Ordered::Accepted("from-first")));
        assert_eq!(*visited.lock().unwrap(), vec![0]);
    }

    #[test]
    fn earlier_hold_elapsing_during_later_attempt_finishes_pass_before_resubmitting() {
        let f = Fixture::new();
        let keys = [key("a"), key("b"), key("c")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(2), Duration::from_secs(10)).unwrap(),
            ..Settings::default()
        };
        let visited = Arc::new(Mutex::new(Vec::new()));
        let visited_c = visited.clone();
        let calls_a = Arc::new(AtomicUsize::new(0));
        let calls_a_c = calls_a.clone();
        let mono = f.mono.clone();

        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::UntilReturns,
            &|| false,
            |idx| {
                visited_c.lock().unwrap().push(idx);
                let calls_a = calls_a_c.clone();
                let mono = mono.clone();
                async move {
                    match idx {
                        0 => {
                            if calls_a.fetch_add(1, Ordering::SeqCst) == 0 {
                                down(Extent::Key, None) // 2s backoff
                            } else {
                                Tried::Done("a-recovered")
                            }
                        }
                        1 => {
                            // During `b`, monotonic advances 3s so `a`'s 2s hold
                            // has already elapsed before `c` is visited!
                            *mono.lock().unwrap() += Duration::from_secs(3);
                            down(Extent::Key, None)
                        }
                        _ => down(Extent::Key, None),
                    }
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(matches!(outcome, Ordered::Accepted("a-recovered")));
        // Pass 1 MUST visit a, b, c in order without resubmitting `a` before `c`,
        // then start pass 2 immediately on due `a`.
        assert_eq!(*visited.lock().unwrap(), vec![0, 1, 2, 0]);
    }

    #[test]
    fn per_destination_later_scope_vs_key_and_across_destinations_earliest_with_declared_tie_break()
    {
        let f = Fixture::new();
        let keys = [key("first"), key("second"), key("third")];
        let settings = Settings::default();
        let now = f.wall();

        // Destination 0: key holds 3s, sibling in same scope puts scope hold of 15s ->
        // later hold on Destination 0 is 15s (scope). A max/min reversal here would
        // mistakenly pick 3s instead of 15s!
        let _ = f.gate.attempt(&keys[0], &settings, || {
            down(
                Extent::Key,
                Some(Named::After {
                    delay: Duration::from_secs(3),
                    received_at: now,
                }),
            )
        });
        let sibling = Key::new("svc", ["first"]).item("other");
        let _ = f.gate.attempt(&sibling, &settings, || {
            down(
                Extent::Scope,
                Some(Named::After {
                    delay: Duration::from_secs(15),
                    received_at: now,
                }),
            )
        });

        // Destination 1 and Destination 2 tie at 10s -> declared order picks `second` (index 1).
        for k in [&keys[1], &keys[2]] {
            let _ = f.gate.attempt(k, &settings, || {
                down(
                    Extent::Key,
                    Some(Named::After {
                        delay: Duration::from_secs(10),
                        received_at: now,
                    }),
                )
            });
        }

        // Budget of 5s is shorter than earliest hold (10s) -> returns `second`'s 10s wait immediately.
        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::from_caller_wait(&f.gate, CallerWait::Within(Duration::from_secs(5))),
            &|| false,
            |_| async { Tried::<&'static str, &'static str>::Done("unreachable") },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        let Ordered::Wait(wait) = outcome else {
            panic!("expected wait, got {outcome:?}");
        };
        assert_eq!(wait.at(), now + jiff::SignedDuration::from_secs(10));
        // Ties break by declared order: `second` precedes `third`, and `first` is held until 15s.
        assert!(wait.to_string().contains("second"), "wait={wait}");
    }

    #[test]
    fn concurrent_extension_during_earlier_attempt_is_rechecked_before_dispatch() {
        let f = Fixture::new();
        let keys = [key("first"), key("second")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(20), Duration::from_secs(20)).unwrap(),
            ..Settings::default()
        };
        let gate_clone = f.gate.clone();
        let second_key = keys[1].clone();
        let visited = Arc::new(Mutex::new(Vec::new()));
        let visited_c = visited.clone();

        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |idx| {
                visited_c.lock().unwrap().push(idx);
                let gate_clone = gate_clone.clone();
                let second_key = second_key.clone();
                async move {
                    if idx == 0 {
                        // A concurrent caller places `second` into cooldown while `first` runs.
                        let _ = gate_clone
                            .attempt(&second_key, &settings, || down(Extent::Scope, None));
                        down(Extent::Key, None)
                    } else {
                        Tried::Done("should-have-been-skipped")
                    }
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(matches!(outcome, Ordered::Wait(_)));
        assert_eq!(*visited.lock().unwrap(), vec![0]);
    }

    #[test]
    fn stop_prevents_second_dispatch_and_returns_stopped() {
        let f = Fixture::new();
        let keys = [key("first"), key("second")];
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_c = stop_flag.clone();
        let visited = Arc::new(Mutex::new(Vec::new()));
        let visited_c = visited.clone();

        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &Settings::default(),
            OrderedBudget::UntilReturns,
            &|| stop_flag.load(Ordering::SeqCst),
            |idx| {
                visited_c.lock().unwrap().push(idx);
                let stop_flag_c = stop_flag_c.clone();
                async move {
                    stop_flag_c.store(true, Ordering::SeqCst);
                    down(Extent::Key, None)
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(matches!(outcome, Ordered::Stopped));
        assert_eq!(*visited.lock().unwrap(), vec![0]);
    }

    #[test]
    fn zero_pass_runs_ready_keys_once_without_pausing() {
        let f = Fixture::new();
        let keys = [key("first"), key("second")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(5), Duration::from_secs(5)).unwrap(),
            ..Settings::default()
        };
        let visited = Arc::new(Mutex::new(Vec::new()));
        let visited_c = visited.clone();

        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::from_caller_wait(&f.gate, CallerWait::Within(Duration::ZERO)),
            &|| false,
            |idx| {
                visited_c.lock().unwrap().push(idx);
                async move { down(Extent::Key, None) }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(matches!(outcome, Ordered::Wait(_)));
        assert_eq!(*visited.lock().unwrap(), vec![0, 1]);
    }

    #[test]
    fn elapsed_and_unrepresentable_budgets_cannot_open_pass_and_return_detached_or_actual_wait() {
        let f = Fixture::new();
        let keys = [key("ready"), key("held")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(30), Duration::from_secs(30)).unwrap(),
            ..Settings::default()
        };
        let _ = f
            .gate
            .attempt(&keys[1], &settings, || down(Extent::Scope, None));
        let tries = Arc::new(AtomicUsize::new(0));

        // 1) Unrepresentable positive budget (`Until(None)`) with one ready key ->
        //    detached call-only timeout on `ready`, zero tries, entries table untouched.
        let tries_c = tries.clone();
        let out = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::Until(None),
            &|| false,
            |_| {
                tries_c.fetch_add(1, Ordering::SeqCst);
                async { Tried::<&'static str, &'static str>::Done("never") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert_eq!(tries.load(Ordering::SeqCst), 0);
        let Ordered::Wait(wait) = out else {
            panic!("expected wait, got {out:?}");
        };
        assert_eq!(wait.reason(), Reason::TimedOut);
        assert_eq!(wait.extent(), Extent::Call);
        assert_eq!(wait.until(), f.mono());
        assert!(f.gate.waiting(&keys[0]).is_none());

        // 2) Elapsed budget when ALL remaining keys are held -> actual earliest wait.
        let _ = f
            .gate
            .attempt(&keys[0], &settings, || down(Extent::Key, None));
        let elapsed_deadline = f.mono();
        let tries_c = tries.clone();
        let out = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::Until(Some(elapsed_deadline)),
            &|| false,
            |_| {
                tries_c.fetch_add(1, Ordering::SeqCst);
                async { Tried::<&'static str, &'static str>::Done("never") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert_eq!(tries.load(Ordering::SeqCst), 0);
        let Ordered::Wait(wait) = out else {
            panic!("expected wait, got {out:?}");
        };
        assert_eq!(wait.reason(), Reason::Unavailable { status: Some(503) });
        assert_eq!(wait.extent(), Extent::Key);
    }

    struct ObservablePending {
        started: Arc<AtomicBool>,
        dropped: Arc<AtomicBool>,
    }

    impl Future for ObservablePending {
        type Output = Tried<&'static str, &'static str>;

        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
            self.started.store(true, Ordering::SeqCst);
            Poll::Pending
        }
    }

    impl Drop for ObservablePending {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn caller_expiry_cancels_in_flight_future_without_overwriting_concurrent_cooldown() {
        let f = Fixture::new();
        let keys = [key("only")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_secs(60), Duration::from_secs(60)).unwrap(),
            ..Settings::default()
        };
        let started = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let started_c = started.clone();
        let dropped_c = dropped.clone();
        let gate_clone = f.gate.clone();
        let key_clone = keys[0].clone();
        let now = f.wall();

        let deadline = f.mono() + Duration::from_millis(10);
        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::Until(Some(deadline)),
            &|| false,
            |_| {
                // Simulate a concurrent caller recording a 45s rate-limit cooldown
                // while this in-flight attempt is pending and about to hit caller expiry.
                let _ = gate_clone.attempt(&key_clone, &settings, || {
                    Tried::<(), ()>::Unavailable(
                        Unavailable {
                            reason: Reason::RateLimited,
                            extent: Extent::Key,
                            named: Some(Named::After {
                                delay: Duration::from_secs(45),
                                received_at: now,
                            }),
                        },
                        (),
                    )
                });
                ObservablePending {
                    started: started_c.clone(),
                    dropped: dropped_c.clone(),
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(started.load(Ordering::SeqCst));
        assert!(dropped.load(Ordering::SeqCst));
        // The concurrent 45s rate-limit cooldown stays intact and is surfaced rather
        // than overwritten with a synthetic TimedOut failure.
        let Ordered::Wait(wait) = outcome else {
            panic!("expected wait, got {outcome:?}");
        };
        assert_eq!(wait.reason(), Reason::RateLimited);
        assert_eq!(wait.at(), now + jiff::SignedDuration::from_secs(45));
        let held = f.gate.waiting(&keys[0]).expect("concurrent cooldown kept");
        assert_eq!(held.reason(), Reason::RateLimited);
    }

    #[test]
    fn caller_expiry_on_unheld_ready_future_returns_detached_timeout_and_leaves_entries_empty() {
        let f = Fixture::new();
        let keys = [key("slow")];
        let started = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let started_c = started.clone();
        let dropped_c = dropped.clone();

        let deadline = f.mono() + Duration::from_millis(10);
        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &Settings::default(),
            OrderedBudget::Until(Some(deadline)),
            &|| false,
            |_| ObservablePending {
                started: started_c.clone(),
                dropped: dropped_c.clone(),
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();

        assert!(started.load(Ordering::SeqCst));
        assert!(dropped.load(Ordering::SeqCst));
        let Ordered::Wait(wait) = outcome else {
            panic!("expected wait, got {outcome:?}");
        };
        assert_eq!(wait.reason(), Reason::TimedOut);
        assert_eq!(wait.extent(), Extent::Call);
        assert_eq!(wait.until(), f.mono());
        assert!(f.gate.waiting(&keys[0]).is_none());
        assert!(f.records.lock().unwrap().is_empty());
    }

    #[test]
    fn terminal_evidence_retires_completed_and_defects_without_counting_transient_errors() {
        let f = Fixture::new();
        let keys = [key("temp-then-refuse"), key("defect"), key("refuse")];
        let settings = Settings {
            backoff: Backoff::new(Duration::from_millis(1), Duration::from_millis(4)).unwrap(),
            ..Settings::default()
        };
        let first_tries = Arc::new(AtomicUsize::new(0));
        let first_tries_c = first_tries.clone();
        let mono = f.mono.clone();

        let outcome = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::UntilReturns,
            &|| {
                *mono.lock().unwrap() += Duration::from_millis(5);
                false
            },
            |idx| {
                let first_tries = first_tries_c.clone();
                async move {
                    match idx {
                        0 => {
                            if first_tries.fetch_add(1, Ordering::SeqCst) == 0 {
                                down(Extent::Call, None)
                            } else {
                                Tried::Done("refused-on-retry")
                            }
                        }
                        1 => Tried::Defect("auth-failed"),
                        _ => Tried::Done("refused-immediately"),
                    }
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Continue(v),
        ))
        .unwrap();

        let Ordered::Exhausted(evidence) = outcome else {
            panic!("expected exhaustion, got {outcome:?}");
        };
        // Transient diagnostic from pass 1 of index 0 MUST NOT appear in terminal evidence!
        assert_eq!(
            evidence,
            vec![
                OrderedFailure::Defect {
                    index: 1,
                    error: "auth-failed",
                },
                OrderedFailure::Completed {
                    index: 2,
                    value: "refused-immediately",
                },
                OrderedFailure::Completed {
                    index: 0,
                    value: "refused-on-retry",
                },
            ]
        );
        // Index 0's call-only episode started on pass 1 and ended on pass 2 completion.
        let records = f.records.lock().unwrap();
        assert_eq!(records.len(), 2);
        assert!(matches!(records[0].episode, Episode::Started));
        assert!(matches!(records[1].episode, Episode::Ended { .. }));
    }

    #[test]
    fn named_wall_clock_waits_hold_until_wall_clock_advances_independent_of_monotonic() {
        let f = Fixture::new();
        let keys = [key("named")];
        let settings = Settings::default();
        let now = f.wall();
        let tries = Arc::new(AtomicUsize::new(0));

        // First call records a 5s wall-clock named wait.
        let tries_c = tries.clone();
        let first = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |_| {
                tries_c.fetch_add(1, Ordering::SeqCst);
                async move {
                    down(
                        Extent::Key,
                        Some(Named::After {
                            delay: Duration::from_secs(5),
                            received_at: now,
                        }),
                    )
                }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert!(matches!(first, Ordered::Wait(_)));
        assert_eq!(tries.load(Ordering::SeqCst), 1);

        // Advancing monotonic far ahead MUST NOT release a named wall-clock wait.
        f.advance_mono(Duration::from_secs(3600));
        let tries_c = tries.clone();
        let still_held = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |_| {
                tries_c.fetch_add(1, Ordering::SeqCst);
                async { Tried::<&'static str, &'static str>::Done("should-not-run") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert!(matches!(still_held, Ordered::Wait(_)));
        assert_eq!(tries.load(Ordering::SeqCst), 1);

        // Advancing host wall clock to the named moment releases the wait.
        f.advance_wall(5);
        let tries_c = tries.clone();
        let after_wall = crate::runtime::block_on(f.gate.call_ordered_async(
            &keys,
            &settings,
            OrderedBudget::SinglePass,
            &|| false,
            |_| {
                tries_c.fetch_add(1, Ordering::SeqCst);
                async { Tried::<&'static str, &'static str>::Done("after-wall-clock") }
            },
            |_, v| OrderedDecision::<&'static str, &'static str>::Accept(v),
        ))
        .unwrap();
        assert!(matches!(after_wall, Ordered::Accepted("after-wall-clock")));
        assert_eq!(tries.load(Ordering::SeqCst), 2);
    }
}
