//! How much longer, from how long it has taken so far.
//!
//! Both bars need it and there is one way to be right about it, so it is one
//! function rather than a copy in each renderer.
//!
//! # When it appears, and how it moves
//!
//! Four rules, because an estimate that misbehaves is worse than none: people
//! stop reading a number that has lied to them once.
//!
//! 1. **Not before three seconds and three percent.** The first percent of a long
//!    encode arrives in a few seconds and implies a wildly wrong total, which
//!    then corrects itself by an order of magnitude while being watched.
//! 2. **Once shown, it stays.** Not enforced anywhere -- it falls out, because
//!    both halves of rule 1 only ever grow. A rule that cannot be violated
//!    needs no code, and this one would otherwise be a flicker on every stall.
//! 3. **Not for the last ten seconds.** A countdown from eight is gone before
//!    it is read, and a nearly full bar says the same thing without a number.
//! 4. **It moves in steps, not continuously.** The raw quotient wobbles by a
//!    few seconds between frames, so a plain mm:ss counts 5:35, 5:38, 5:33 --
//!    which reads as a broken clock. Rounded to five seconds under ten minutes
//!    and to thirty above, it ticks downwards like something being counted.
//!
//! Deliberately naive: elapsed time divided by the fraction done. Nothing here
//! models a mux slowing down over a large file or ffmpeg speeding up once its
//! buffers fill. A weighted estimate would be smoother and no more true, and the
//! honest reading of this number is "at this rate", which is what anyone reads
//! into a remaining time anyway.

use std::time::{Duration, Instant};

/// When a run started, kept with the run so it cannot outlive it.
///
/// A field on the running state rather than a separate one beside it: a start
/// time that can exist while nothing is running is a start time that will
/// eventually be read while nothing is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    since: Instant,
    /// Whether this run gets an estimate at all. `None` until three seconds
    /// have passed and the question has been answered.
    worth_it: Option<bool>,
}

/// How long to watch before deciding.
const DECIDE_AFTER_MS: u128 = 3_000;

/// Past this at the deciding moment, the run is short enough that an estimate
/// would be a flash. 40% in three seconds is a job of about seven.
const ALREADY_WELL_ALONG: u8 = 40;

impl Pace {
    pub fn started() -> Self {
        Self { since: Instant::now(), worth_it: None }
    }

    /// A pace that began some time ago.
    ///
    /// For tests, which otherwise cannot reach the three second mark without
    /// sleeping for it -- and a test that sleeps is a test that gets deleted.
    #[cfg(test)]
    pub(crate) fn began_ms_ago(ms: u64) -> Self {
        Self { since: Instant::now() - Duration::from_millis(ms), worth_it: None }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.since.elapsed().as_millis()
    }

    /// Takes a progress report, and makes the decision if it is time.
    ///
    /// Called on each report rather than each frame, which is what makes the
    /// decision reproducible: it is answered by the first report at or after
    /// three seconds, and the reports are the same whatever the terminal is
    /// doing.
    pub fn observe(&mut self, percent: Option<u8>) {
        if self.worth_it.is_some() || (self.elapsed_ms() < DECIDE_AFTER_MS) {
            return;
        }

        self.worth_it = Some(percent.unwrap_or(0) < ALREADY_WELL_ALONG);
    }

    /// How much longer, or nothing.
    ///
    /// Nothing when the run was judged too short to bother, when the decision
    /// has not been made yet, or when there is not enough progress to divide by.
    pub fn remaining(&self, percent: Option<u8>) -> Option<Duration> {
        if self.worth_it != Some(true) {
            return None;
        }

        remaining(self.elapsed_ms(), percent?)
    }
}

/// The arithmetic, split from `Pace` so it can be tested without a clock.
///
/// Whether the run *deserves* an estimate is decided elsewhere and once; this
/// only says whether a number can be computed yet. `None` when there is nothing
/// to divide by, or when the answer would not be a remaining time at all.
pub fn remaining(elapsed_ms: u128, percent: u8) -> Option<Duration> {
    // Below three percent the quotient is mostly noise: one percent of a long
    // job is a sample too short to extrapolate a total from.
    if !(3..100).contains(&percent) {
        return None;
    }

    let left = elapsed_ms * u128::from(100 - percent) / u128::from(percent);
    let left = Duration::from_millis(left.min(u128::from(u64::MAX)) as u64);

    Some(stepped(left))
}

/// Rounds so the number ticks rather than wobbles.
///
/// The quotient moves by a few seconds between frames as the rate varies, and
/// an estimate that counts 5:35, 5:38, 5:33 reads as a broken clock rather than
/// as an estimate. Coarser the further away it is, because nobody wants
/// second-accuracy on twenty minutes and everybody wants it on twenty seconds.
fn stepped(left: Duration) -> Duration {
    let seconds = left.as_secs();

    let step = match seconds {
        // Near the end the seconds are the point.
        0..=59 => 5,
        60..=599 => 5,
        _ => 30,
    };

    Duration::from_secs(seconds / step * step)
}

/// `5:35`, or `1:05:20` when it runs to hours.
///
/// Minutes and seconds without a leading zero on the minutes, which is how a
/// duration is written when it is being read rather than parsed.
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
        // A quarter done after a minute is three minutes left.
        assert_eq!(remaining(60_000, 25), Some(Duration::from_secs(180)));
        // Half after ten minutes is ten more.
        assert_eq!(remaining(600_000, 50), Some(Duration::from_secs(600)));
    }

    #[test]
    fn it_ticks_rather_than_wobbles() {
        // The rate varies between frames, so the raw quotient does too. An
        // estimate that counts 5:35, 5:38, 5:33 reads as a broken clock; the
        // same three samples must land on one number.
        // Frames, not seconds apart: the bar redraws about eight times a
        // second, and that is the interval over which the number must hold
        // still. A full second at 15% genuinely adds six seconds to the
        // estimate, and hiding *that* would be smoothing away the truth.
        let samples = [remaining(60_000, 15), remaining(60_120, 15), remaining(60_240, 15)];
        let written: Vec<String> = samples.into_iter().flatten().map(written).collect();

        assert_eq!(written.len(), 3, "the samples should all produce an estimate");
        assert!(written.windows(2).all(|pair| pair[0] == pair[1]), "the estimate wobbled: {written:?}");

        // Coarser further out, finer near the end -- nobody wants seconds on
        // twenty minutes and everybody wants them on twenty seconds.
        assert_eq!(stepped(Duration::from_secs(47)), Duration::from_secs(45));
        assert_eq!(stepped(Duration::from_secs(1_247)), Duration::from_secs(1_230));
    }

    #[test]
    fn it_says_nothing_until_there_is_something_to_divide_by() {
        // Whether the run deserves an estimate is decided elsewhere; this is
        // only about whether a number can be computed.
        assert_eq!(remaining(60_000, 0), None, "no progress is a division by zero");
        assert_eq!(remaining(60_000, 100), None, "finished is not a remaining time");
        assert_eq!(remaining(3_000, 1), None, "one percent is a sample too short to extrapolate from");
    }

    #[test]
    fn it_is_written_the_way_it_is_read() {
        assert_eq!(written(Duration::from_secs(335)), "5:35");
        assert_eq!(written(Duration::from_secs(59)), "0:59");
        assert_eq!(written(Duration::from_secs(60)), "1:00");
        // Past an hour the shape changes rather than the minutes running to
        // three digits: "65:20" is a number nobody converts in their head.
        assert_eq!(written(Duration::from_secs(3920)), "1:05:20");
        assert_eq!(written(Duration::from_secs(3600)), "1:00:00");
    }

    /// A pace that started long enough ago to have decided, without waiting.
    fn decided_at(percent: u8) -> Pace {
        let mut pace = Pace::began_ms_ago(4_000);
        pace.observe(Some(percent));
        pace
    }

    #[test]
    fn a_fast_run_never_gets_an_estimate() {
        // 40% in three seconds is a job of about seven, and a remaining time
        // that appears and vanishes inside that window is a flash rather than
        // information.
        let quick = decided_at(60);
        assert_eq!(quick.remaining(Some(60)), None, "a fast run was given an estimate");

        // And it does not change its mind later, however the rate varies. That
        // is the whole reason the decision is latched rather than re-asked: a
        // condition re-evaluated each frame is the flicker this avoids.
        assert_eq!(quick.remaining(Some(70)), None, "it reconsidered");
        assert_eq!(quick.remaining(Some(95)), None, "it reconsidered near the end");
    }

    #[test]
    fn a_slow_run_gets_one_and_keeps_it() {
        let slow = decided_at(5);
        assert!(slow.remaining(Some(5)).is_some(), "a slow run was given no estimate");
        assert!(slow.remaining(Some(50)).is_some(), "it stopped part-way");

        // Including the very end, which is what "keep showing" means. An
        // estimate that vanishes at 95% is one that disappeared while being
        // read.
        assert!(slow.remaining(Some(95)).is_some(), "it vanished near the end");
    }

    #[test]
    fn the_decision_waits_for_three_seconds_and_is_made_once() {
        let mut fresh = Pace::started();

        // Too early to judge: a run that is at 90% after 200ms has not been
        // watched long enough to say anything about.
        fresh.observe(Some(90));
        assert_eq!(fresh.remaining(Some(90)), None, "it decided before three seconds");
        assert_eq!(fresh.worth_it, None, "it decided before three seconds");

        // And once made, later reports do not remake it.
        let mut later = decided_at(5);
        later.observe(Some(90));
        assert_eq!(later.worth_it, Some(true), "a later report changed the decision");
    }

    #[test]
    fn a_pace_measures_from_when_it_started() {
        let pace = Pace::started();
        assert!(pace.elapsed_ms() < 1_000, "a fresh pace has barely elapsed");
        // And says nothing yet, because nothing has been decided: the guard
        // doing its job rather than an accident of the clock.
        assert_eq!(pace.remaining(Some(50)), None);
        assert_eq!(pace.remaining(None), None);
    }
}
