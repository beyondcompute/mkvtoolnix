//! Remaining-time estimation for mux and encode progress bars.
//!
//! Extrapolates from elapsed time and fraction done:
//! 1. Waits until at least 1.5s (`DECIDE_AFTER_MS`) and 3% progress before showing;
//!    jobs already at ≥40% by then (`ALREADY_WELL_ALONG`) never show an estimate.
//! 2. Once latched on, the decision stays for the run.
//! 3. Recomputes only on progress reports so the estimate does not count upward
//!    between reports, stepping by 1s under 10 minutes (clamped to ≥1s while unfinished)
//!    and 10s above.

use std::time::{Duration, Instant};

/// Tracks when a run started and its latest remaining-time estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    since: Instant,
    /// Latched at `DECIDE_AFTER_MS`: whether this run is slow enough to show an estimate.
    worth_it: Option<bool>,
    /// Estimate computed at the last progress report.
    estimate: Option<Duration>,
}

const DECIDE_AFTER_MS: u128 = 1_500;
const ALREADY_WELL_ALONG: u8 = 40;

impl Pace {
    pub fn started() -> Self {
        Self {
            since: Instant::now(),
            worth_it: None,
            estimate: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn began_ms_ago(ms: u64) -> Self {
        Self {
            since: Instant::now() - Duration::from_millis(ms),
            worth_it: None,
            estimate: None,
        }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.since.elapsed().as_millis()
    }

    /// Records a progress report and latches `worth_it` once `DECIDE_AFTER_MS` has elapsed.
    pub fn observe(&mut self, percent: Option<u8>) {
        if self.worth_it.is_none() && (self.elapsed_ms() >= DECIDE_AFTER_MS) {
            self.worth_it = Some(percent.unwrap_or(0) < ALREADY_WELL_ALONG);
        }

        if let Some(percent) = percent {
            self.estimate = remaining(self.elapsed_ms(), percent);
        }
    }

    /// Remaining duration if the run is eligible and has a valid estimate.
    pub fn remaining(&self) -> Option<Duration> {
        match self.worth_it {
            Some(true) => self.estimate,
            _ => None,
        }
    }
}

/// Computes remaining time from `elapsed_ms` and `percent` (requires `3..100`).
pub fn remaining(elapsed_ms: u128, percent: u8) -> Option<Duration> {
    if !(3..100).contains(&percent) {
        return None;
    }

    let left = elapsed_ms * u128::from(100 - percent) / u128::from(percent);
    let left = Duration::from_millis(left.min(u128::from(u64::MAX)) as u64);

    Some(stepped(left))
}

/// Rounds estimates ≥10 minutes to 10-second steps, clamping unfinished runs to at least 1 second.
fn stepped(left: Duration) -> Duration {
    let seconds = left.as_secs().max(1);
    let step = if seconds < 600 { 1 } else { 10 };

    Duration::from_secs(seconds / step * step)
}

/// Formats a duration as `M:SS` or `H:MM:SS`.
pub fn written(left: Duration) -> String {
    let total = left.as_secs();
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);

    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_extrapolates_from_what_has_happened() {
        assert_eq!(remaining(60_000, 25), Some(Duration::from_secs(180)));
        assert_eq!(remaining(600_000, 50), Some(Duration::from_secs(600)));
    }

    #[test]
    fn the_estimate_belongs_to_the_last_report_not_to_the_clock() {
        let mut pace = Pace::began_ms_ago(4_000);
        pace.observe(Some(20));

        let first = pace.remaining().expect("an estimate");
        std::thread::sleep(Duration::from_millis(30));

        assert_eq!(
            pace.remaining(),
            Some(first),
            "the estimate moved without a report"
        );

        pace.observe(Some(40));
        assert_ne!(pace.remaining(), Some(first), "a report did not move it");
    }

    #[test]
    fn it_ticks_in_units_worth_reading() {
        assert_eq!(stepped(Duration::from_millis(50)), Duration::from_secs(1));
        assert_eq!(stepped(Duration::from_secs(47)), Duration::from_secs(47));
        assert_eq!(stepped(Duration::from_secs(335)), Duration::from_secs(335));

        assert_eq!(
            stepped(Duration::from_secs(1_247)),
            Duration::from_secs(1_240)
        );
    }

    #[test]
    fn it_clamps_unfinished_runs_at_ninety_nine_percent() {
        // 2000 ms elapsed, 99% done: left = 2000 * 1 / 99 = 20 ms.
        // Must clamp to 1s so it doesn't show "0:00 left" while still running.
        let left = remaining(2_000, 99);
        assert_eq!(left, Some(Duration::from_secs(1)));
        assert_eq!(written(left.unwrap()), "0:01");
    }

    #[test]
    fn it_says_nothing_until_there_is_something_to_divide_by() {
        assert_eq!(
            remaining(60_000, 0),
            None,
            "no progress is a division by zero"
        );
        assert_eq!(
            remaining(60_000, 100),
            None,
            "finished is not a remaining time"
        );
        assert_eq!(
            remaining(3_000, 1),
            None,
            "one percent is a sample too short to extrapolate from"
        );
    }

    #[test]
    fn it_is_written_the_way_it_is_read() {
        assert_eq!(written(Duration::from_secs(335)), "5:35");
        assert_eq!(written(Duration::from_secs(59)), "0:59");
        assert_eq!(written(Duration::from_secs(60)), "1:00");
        assert_eq!(written(Duration::from_secs(3920)), "1:05:20");
        assert_eq!(written(Duration::from_secs(3600)), "1:00:00");
    }

    fn decided_at(percent: u8) -> Pace {
        let mut pace = Pace::began_ms_ago(4_000);
        pace.observe(Some(percent));
        pace
    }

    #[test]
    fn a_fast_run_never_gets_an_estimate() {
        let quick = decided_at(60);
        assert_eq!(quick.remaining(), None, "a fast run was given an estimate");

        let mut quick = quick;
        quick.observe(Some(70));
        assert_eq!(quick.remaining(), None, "it reconsidered");
        quick.observe(Some(95));
        assert_eq!(quick.remaining(), None, "it reconsidered near the end");
    }

    #[test]
    fn a_slow_run_gets_one_and_keeps_it() {
        let mut slow = decided_at(5);
        assert!(
            slow.remaining().is_some(),
            "a slow run was given no estimate"
        );

        slow.observe(Some(50));
        assert!(slow.remaining().is_some(), "it stopped part-way");

        slow.observe(Some(95));
        assert!(slow.remaining().is_some(), "it vanished near the end");
    }

    #[test]
    fn the_decision_waits_for_the_deciding_moment_and_is_made_once() {
        let mut fresh = Pace::started();

        fresh.observe(Some(90));
        assert_eq!(fresh.remaining(), None, "it decided too early");
        assert_eq!(fresh.worth_it, None, "it decided too early");

        let mut later = decided_at(5);
        later.observe(Some(90));
        assert_eq!(
            later.worth_it,
            Some(true),
            "a later report changed the decision"
        );
    }

    #[test]
    fn a_pace_measures_from_when_it_started() {
        let pace = Pace::started();
        assert!(pace.elapsed_ms() < 1_000, "a fresh pace has barely elapsed");
        assert_eq!(pace.remaining(), None);
    }
}
