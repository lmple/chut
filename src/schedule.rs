//! When B replaces the keys without being asked (SES-14). It is given the time, and never reads
//! a clock.

use crate::session::Now;
use std::time::{Duration, Instant};

/// How long B's keys are used.
const PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

/// How long nobody must have written, because chat waits during an update.
const PAUSE: Duration = Duration::from_secs(5 * 60);

/// How long the peer counts as present after its last chat. If it is away, chat would have to
/// wait until it is back.
const PRESENCE: Duration = Duration::from_secs(60 * 60);

/// When there was chat. It is not saved, so a restart forgets it.
#[derive(Debug, Default)]
pub struct Schedule {
    sent: Option<Instant>,
    received: Option<Instant>,
}

impl Schedule {
    /// The last line of a chat message was sent.
    pub fn sent(&mut self, now: Instant) {
        self.sent = Some(now);
    }

    /// Chat of the peer arrived. Only what was decrypted counts, or anyone could start an update.
    pub fn received(&mut self, now: Instant) {
        self.received = Some(now);
    }

    /// When the keys have to be replaced, `now` at the earliest, if there is no more chat. None
    /// if chat of the peer has to arrive first. `rekeyed` is the date of the last time.
    pub fn due(&self, rekeyed: u64, now: Now) -> Option<Instant> {
        let received = self.received?;
        let last = self.sent.map_or(received, |sent| sent.max(received));
        // A date in the future comes from a wrong clock, and would put this off for as long.
        let used = now
            .date
            .checked_sub(rekeyed)
            .map_or(PERIOD, Duration::from_secs);
        let due = (now.instant + PERIOD.saturating_sub(used)).max(last + PAUSE);
        (due <= received + PRESENCE).then_some(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 2_000_000_000;
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;

    /// When the update is due if B's keys were replaced at 0 and chat was received and sent at
    /// these times, all in seconds.
    fn due(received: Option<u64>, sent: Option<u64>, now: u64) -> Option<u64> {
        due_since(T, received, sent, now)
    }

    fn due_since(rekeyed: u64, received: Option<u64>, sent: Option<u64>, now: u64) -> Option<u64> {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut schedule = Schedule::default();
        if let Some(time) = received {
            schedule.received(at(time));
        }
        if let Some(time) = sent {
            schedule.sent(at(time));
        }
        let now = Now {
            date: T + now,
            instant: at(now),
        };
        let due = schedule.due(rekeyed, now)?;
        assert!(due >= now.instant);
        Some((due - start).as_secs())
    }

    #[test]
    fn the_keys_are_used_for_a_day() {
        let heard = Some(DAY - 10 * MINUTE);
        for now in [DAY - 10 * MINUTE, DAY - 1, DAY] {
            assert_eq!(due(heard, None, now), Some(DAY), "{now}");
        }
        assert_eq!(due(heard, None, DAY + 1), Some(DAY + 1));
    }

    #[test]
    fn nobody_must_have_written_for_five_minutes() {
        let later = DAY + HOUR;
        for (received, sent) in [
            (later, None),
            (later, Some(later - 1)),
            (later - 1, Some(later)),
        ] {
            for now in [later, later + 5 * MINUTE - 1, later + 5 * MINUTE] {
                let expected = Some(later + 5 * MINUTE);
                assert_eq!(due(Some(received), sent, now), expected, "{now}");
            }
        }
    }

    #[test]
    fn the_peer_must_have_written_within_an_hour() {
        // Already too long ago, or by the time at which everything else is right.
        assert_eq!(due(Some(DAY), None, DAY + HOUR), Some(DAY + HOUR));
        assert_eq!(due(Some(DAY), None, DAY + HOUR + 1), None);
        assert_eq!(due(Some(DAY - HOUR), None, DAY - HOUR), Some(DAY));
        assert_eq!(due(Some(DAY - HOUR - 1), None, DAY - HOUR), None);
        let sent = |time| due(Some(DAY), Some(time), DAY + 56 * MINUTE);
        assert_eq!(sent(DAY + 55 * MINUTE), Some(DAY + HOUR));
        assert_eq!(sent(DAY + 55 * MINUTE + 1), None);
        // B's own chat shows nothing, nor does a new start of the helper.
        assert_eq!(due(None, Some(DAY), DAY + 10 * MINUTE), None);
        assert_eq!(due(None, None, 2 * DAY), None);
    }

    #[test]
    fn a_date_in_the_future_counts_as_a_day_ago() {
        for ahead in [1, 365 * DAY] {
            let due = due_since(T + 1000 + ahead, Some(1000), None, 1000);
            assert_eq!(due, Some(1000 + 5 * MINUTE), "{ahead}");
        }
        // It is not in the future.
        let due = due_since(T + 1000, Some(1000), None, 1000);
        assert_eq!(due, None);
    }
}
