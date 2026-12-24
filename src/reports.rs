//! Limits the reports that anyone on the network can cause (ERR-5).

use crate::error::{Code, Failure};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Within this time a code is reported once, and further ones are only counted.
const PERIOD: Duration = Duration::from_secs(60);

/// What was reported lately.
#[derive(Debug, Default)]
pub struct Reports {
    periods: BTreeMap<Code, Period>,
}

#[derive(Debug)]
struct Period {
    ends: Instant,
    held_back: u32,
    /// The latest one that was held back.
    message: String,
}

impl Period {
    fn new(now: Instant) -> Self {
        Self {
            ends: now + PERIOD,
            held_back: 0,
            message: String::new(),
        }
    }
}

impl Reports {
    /// Notes that something was refused. Returns it if it is to be reported now. If not,
    /// it is part of a later count.
    pub fn add(&mut self, failure: Failure, now: Instant) -> Option<Failure> {
        if let Some(period) = self.periods.get_mut(&failure.code)
            && (now < period.ends || period.held_back > 0)
        {
            period.held_back = period.held_back.saturating_add(1);
            period.message = failure.message;
            return None;
        }
        self.periods.insert(failure.code, Period::new(now));
        Some(failure)
    }

    /// How often something was refused without a report, with the latest message. To be
    /// called until there is nothing.
    pub fn poll(&mut self, now: Instant) -> Option<Failure> {
        let is_due = |period: &Period| period.held_back > 0 && period.ends <= now;
        let (code, period) = self.periods.iter_mut().find(|(_, period)| is_due(period))?;
        let message = format!(
            "{} more within a minute, the last one: {}",
            period.held_back, period.message
        );
        // The count is a report too.
        *period = Period::new(now);
        Some(Failure::new(*code, message))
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

    fn add(reports: &mut Reports, code: Code, now: Instant) -> bool {
        let failure = Failure::new(code, "text");
        let reported = reports.add(failure.clone(), now);
        assert!(reported.is_none() || reported == Some(failure));
        reported.is_some()
    }

    fn poll(reports: &mut Reports, now: Instant) -> Option<(Code, u32)> {
        let Failure { code, message } = reports.poll(now)?;
        let (count, rest) = message.split_once(' ').unwrap();
        assert_eq!(rest, "more within a minute, the last one: text");
        Some((code, count.parse().unwrap()))
    }

    #[test]
    fn a_flood_gives_one_report_and_one_count_per_minute() {
        let (mut reports, start) = (Reports::default(), Instant::now());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        assert!(add(&mut reports, Code::BadFrame, start));
        for _ in 0..999 {
            assert!(!add(&mut reports, Code::BadFrame, at(30)));
        }
        assert_eq!(reports.deadline(), Some(at(60)));
        assert_eq!(poll(&mut reports, at(59)), None);
        // It is counted, even if it comes before the count was asked for.
        assert!(!add(&mut reports, Code::BadFrame, at(60)));
        assert_eq!(poll(&mut reports, at(60)), Some((Code::BadFrame, 1000)));
        assert_eq!(poll(&mut reports, at(60)), None);

        // The count is a report too, so the next minute starts with it.
        assert_eq!(reports.deadline(), None);
        assert!(!add(&mut reports, Code::BadFrame, at(119)));
        assert_eq!(reports.deadline(), Some(at(120)));
        assert_eq!(poll(&mut reports, at(120)), Some((Code::BadFrame, 1)));
        assert_eq!(poll(&mut reports, at(180)), None);
        assert!(add(&mut reports, Code::BadFrame, at(180)));
    }

    #[test]
    fn the_count_has_the_latest_message() {
        let (mut reports, now) = (Reports::default(), Instant::now());
        for text in ["first", "second", "third"] {
            reports.add(Failure::new(Code::RejectedMessage, text), now);
        }
        let count = reports.poll(now + PERIOD).unwrap();
        assert_eq!(count.message, "2 more within a minute, the last one: third");
    }

    #[test]
    fn each_code_has_its_own_limit() {
        let (mut reports, now) = (Reports::default(), Instant::now());
        let codes = [
            Code::BadFrame,
            Code::UnsupportedVersion,
            Code::UnknownSession,
            Code::RejectedMessage,
            Code::UnpinnedIdentity,
            Code::UnsupportedSuite,
            Code::PskMismatch,
        ];
        for code in codes {
            assert!(add(&mut reports, code, now));
            assert!(!add(&mut reports, code, now));
        }
        let later = now + PERIOD;
        let counts: Vec<_> = std::iter::from_fn(|| reports.poll(later)).collect();
        assert_eq!(counts.len(), codes.len());
    }

    #[test]
    fn the_earliest_count_comes_first() {
        let (mut reports, start) = (Reports::default(), Instant::now());
        let second = Duration::from_secs(1);
        for (code, now) in [
            (Code::UnknownSession, start),
            (Code::BadFrame, start + second),
        ] {
            assert!(add(&mut reports, code, now));
            assert!(!add(&mut reports, code, now));
        }
        for (code, ends) in [
            (Code::UnknownSession, start + PERIOD),
            (Code::BadFrame, start + PERIOD + second),
        ] {
            assert_eq!(reports.deadline(), Some(ends));
            assert_eq!(poll(&mut reports, ends), Some((code, 1)));
            assert_eq!(poll(&mut reports, ends), None);
        }
        assert_eq!(reports.deadline(), None);
    }
}
