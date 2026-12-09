use std::time::{Duration, Instant};

pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(10);

/// Polls an observable condition without using elapsed time to infer success.
pub fn wait_until(what: &str, bound: Duration, condition: impl FnMut() -> bool) {
    wait_until_with_interval(what, bound, DEFAULT_INTERVAL, condition);
}

pub fn wait_until_with_interval(
    what: &str,
    bound: Duration,
    interval: Duration,
    condition: impl FnMut() -> bool,
) {
    wait_until_with_context(what, bound, interval, condition, String::new);
}

/// Polls an observable condition and appends `on_timeout()` to the failure
/// message only when `bound` elapses.
pub fn wait_until_with_context(
    what: &str,
    bound: Duration,
    interval: Duration,
    mut condition: impl FnMut() -> bool,
    on_timeout: impl Fn() -> String,
) {
    let deadline = Instant::now() + bound;
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}{}",
            on_timeout()
        );
        std::thread::sleep(interval);
    }
}
