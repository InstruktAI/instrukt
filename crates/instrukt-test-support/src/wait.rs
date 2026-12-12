use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
#[error("timed out waiting for {0}")]
pub struct Timeout(String);

pub const DEFAULT_INTERVAL: Duration = Duration::from_millis(10);

/// Polls an observable condition without using elapsed time to infer success.
pub fn wait_until(
    what: &str,
    bound: Duration,
    condition: impl FnMut() -> bool,
) -> Result<(), Timeout> {
    wait_until_with_context(what, bound, DEFAULT_INTERVAL, condition, String::new)
}

/// Polls an observable condition and appends `on_timeout()` to the failure
/// message only when `bound` elapses.
pub fn wait_until_with_context(
    what: &str,
    bound: Duration,
    interval: Duration,
    mut condition: impl FnMut() -> bool,
    on_timeout: impl Fn() -> String,
) -> Result<(), Timeout> {
    let deadline = Instant::now() + bound;
    while !condition() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Timeout(format!("{what}{}", on_timeout())));
        }
        std::thread::sleep(interval.min(remaining));
    }
    Ok(())
}
