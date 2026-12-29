//! How long the computer a todo runs on has been away
//! (`project/instrukt/spec/feature/runner/build-computers`, "When the
//! computer goes away").
//!
//! Only time this computer saw pass counts: one that was itself off, or
//! could reach nobody, learned nothing of the other.

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

/// The absence after which a todo goes on at its home computer.
pub(crate) const LIMIT: SignedDuration = SignedDuration::from_mins(90);
/// The longest time between two looks that both count as one absence. Looks
/// further apart say that nobody looked.
const LONGEST_GAP: SignedDuration = SignedDuration::from_mins(5);
/// How long a computer must stay reachable to be back: a sleeping laptop
/// surfaces for moments.
const BACK: SignedDuration = SignedDuration::from_mins(5);

/// What one look says of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    Away,
    Reachable,
    /// The todo has no work due, or this computer cannot tell.
    Uncounted,
}

/// The absence so far, kept with the watched execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Absence {
    pub(crate) seconds: i64,
    /// The last look, when it found the computer away.
    pub(crate) away_at: Option<Timestamp>,
    /// Since when it is reachable again.
    pub(crate) back_since: Option<Timestamp>,
}

impl Absence {
    pub(crate) fn after(self, seen: Seen, now: Timestamp) -> Self {
        match seen {
            Seen::Away => {
                let passed = self
                    .away_at
                    .map_or(SignedDuration::ZERO, |at| now.duration_since(at));
                let counts = !passed.is_negative() && passed <= LONGEST_GAP;
                Self {
                    seconds: self.seconds + if counts { passed.as_secs() } else { 0 },
                    away_at: Some(now),
                    back_since: None,
                }
            }
            Seen::Reachable => {
                let since = self.back_since.unwrap_or(now);
                if self.seconds == 0 || now.duration_since(since) >= BACK {
                    return Self::default();
                }
                Self {
                    away_at: None,
                    back_since: Some(since),
                    ..self
                }
            }
            Seen::Uncounted => Self {
                away_at: None,
                back_since: None,
                ..self
            },
        }
    }

    /// Whether the todo goes on without the computer, which is away now.
    pub(crate) fn is_over(self) -> bool {
        self.away_at.is_some() && self.seconds >= LIMIT.as_secs()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The absence after one look a minute, `minutes` long, from minute `from`.
    fn looks(start: Absence, seen: Seen, from: i64, minutes: i64) -> Absence {
        (from..from + minutes).fold(start, |absence, minute| absence.after(seen, at(minute)))
    }

    fn at(minute: i64) -> Timestamp {
        Timestamp::UNIX_EPOCH + SignedDuration::from_mins(minute)
    }

    #[test]
    fn a_computer_away_for_ninety_minutes_is_not_waited_for_any_longer() {
        let almost = looks(Absence::default(), Seen::Away, 0, 90);
        assert!(!almost.is_over());
        assert!(almost.after(Seen::Away, at(90)).is_over());
    }

    #[test]
    fn a_laptop_that_surfaces_for_a_moment_is_still_away() {
        let hour = looks(Absence::default(), Seen::Away, 0, 61);
        let surfaced = looks(hour, Seen::Reachable, 61, 2);
        assert!(!surfaced.is_over());
        assert!(looks(surfaced, Seen::Away, 63, 31).is_over());
    }

    #[test]
    fn a_computer_that_came_back_starts_a_new_absence() {
        let hour = looks(Absence::default(), Seen::Away, 0, 61);
        let back = looks(hour, Seen::Reachable, 61, 6);
        assert_eq!(back, Absence::default());
    }

    #[test]
    fn time_nobody_looked_or_nothing_was_due_does_not_count() {
        let hour = looks(Absence::default(), Seen::Away, 0, 61);
        let after_the_night = hour.after(Seen::Away, at(600));
        assert_eq!(after_the_night.seconds, hour.seconds);
        let waited = looks(hour, Seen::Uncounted, 61, 60);
        assert_eq!(waited.after(Seen::Away, at(121)).seconds, hour.seconds);
    }
}
