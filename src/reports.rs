//! Limits the reports that anyone on the network can cause (ERR-5).

use crate::error::Code;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Within this time a code is reported once, and further ones are only counted.
const PERIOD: Duration = Duration::from_secs(60);

/// What can be wrong with something that is not authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// A line is damaged, or not exactly a frame.
    BadFrame,
    /// A line is of another version.
    UnsupportedVersion,
    /// A message belongs to no session.
    UnknownSession,
}

impl Cause {
    /// Its error code.
    pub fn code(self) -> Code {
        match self {
            Self::BadFrame => Code::BadFrame,
            Self::UnsupportedVersion => Code::UnsupportedVersion,
            Self::UnknownSession => Code::UnknownSession,
        }
    }

    /// What the user is told.
    pub fn text(self) -> &'static str {
        match self {
            Self::BadFrame => "a damaged or invalid chut line arrived and was ignored",
            Self::UnsupportedVersion => {
                "a line of another chut version arrived and was ignored. You and your peer \
                 must use the same version"
            }
            Self::UnknownSession => {
                "a message arrived, but there is no session to read it with. You and your \
                 peer must both run start"
            }
        }
    }
}

/// What was reported lately.
#[derive(Debug, Default)]
pub struct Reports {
    periods: BTreeMap<Cause, Period>,
}

#[derive(Debug)]
struct Period {
    ends: Instant,
    held_back: u32,
}

impl Period {
    fn new(now: Instant) -> Self {
        Self {
            ends: now + PERIOD,
            held_back: 0,
        }
    }
}

impl Reports {
    /// Notes that something went wrong. Returns whether to report it now. If not, it is
    /// part of a later count.
    pub fn add(&mut self, cause: Cause, now: Instant) -> bool {
        if let Some(period) = self.periods.get_mut(&cause)
            && (now < period.ends || period.held_back > 0)
        {
            period.held_back = period.held_back.saturating_add(1);
            return false;
        }
        self.periods.insert(cause, Period::new(now));
        true
    }

    /// How often something went wrong without a report. To be called until there is
    /// nothing.
    pub fn poll(&mut self, now: Instant) -> Option<(Cause, u32)> {
        let is_due = |period: &Period| period.held_back > 0 && period.ends <= now;
        let (cause, period) = self.periods.iter_mut().find(|(_, period)| is_due(period))?;
        let count = period.held_back;
        // The count is a report too.
        *period = Period::new(now);
        Some((*cause, count))
    }

    /// When `poll` has a count.
    pub fn deadline(&self) -> Option<Instant> {
        let waiting = self.periods.values().filter(|period| period.held_back > 0);
        waiting.map(|period| period.ends).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flood_gives_one_report_and_one_count_per_minute() {
        let (mut reports, start) = (Reports::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        assert!(reports.add(Cause::BadFrame, start));
        for _ in 0..999 {
            assert!(!reports.add(Cause::BadFrame, at(30)));
        }
        assert_eq!(reports.deadline(), Some(at(60)));
        assert_eq!(reports.poll(at(59)), None);
        // It is counted, even if it comes before the count was asked for.
        assert!(!reports.add(Cause::BadFrame, at(60)));
        assert_eq!(reports.poll(at(60)), Some((Cause::BadFrame, 1000)));
        assert_eq!(reports.poll(at(60)), None);

        // The count is a report too, so the next minute starts with it.
        assert_eq!(reports.deadline(), None);
        assert!(!reports.add(Cause::BadFrame, at(119)));
        assert_eq!(reports.deadline(), Some(at(120)));
        assert_eq!(reports.poll(at(120)), Some((Cause::BadFrame, 1)));
        assert_eq!(reports.poll(at(180)), None);
        assert!(reports.add(Cause::BadFrame, at(180)));
    }

    #[test]
    fn each_code_has_its_own_limit() {
        let (mut reports, now) = (Reports::default(), Instant::now());
        for cause in [
            Cause::BadFrame,
            Cause::UnsupportedVersion,
            Cause::UnknownSession,
        ] {
            assert!(reports.add(cause, now));
            assert!(!reports.add(cause, now));
        }
        let later = now + PERIOD;
        let counts: Vec<_> = std::iter::from_fn(|| reports.poll(later)).collect();
        assert_eq!(counts.len(), 3);
    }

    #[test]
    fn the_earliest_count_comes_first() {
        let (mut reports, start) = (Reports::default(), Instant::now());
        let second = Duration::from_secs(1);
        for (cause, now) in [
            (Cause::UnknownSession, start),
            (Cause::BadFrame, start + second),
        ] {
            assert!(reports.add(cause, now));
            assert!(!reports.add(cause, now));
        }
        for (cause, ends) in [
            (Cause::UnknownSession, start + PERIOD),
            (Cause::BadFrame, start + PERIOD + second),
        ] {
            assert_eq!(reports.deadline(), Some(ends));
            assert_eq!(reports.poll(ends), Some((cause, 1)));
            assert_eq!(reports.poll(ends), None);
        }
        assert_eq!(reports.deadline(), None);
    }
}
