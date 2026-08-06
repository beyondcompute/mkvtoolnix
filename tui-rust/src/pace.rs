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
}

impl Pace {
    pub fn started() -> Self {
        Self { since: Instant::now() }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.since.elapsed().as_millis()
    }

    /// How much longer, or nothing when saying would be guessing.
    pub fn remaining(&self, percent: Option<u8>) -> Option<Duration> {
        remaining(self.elapsed_ms(), percent?)
    }
}

/// Split from `Pace` so it can be tested without waiting for a clock.
///
/// `None` in three cases, each of which is a thing not to say rather than a
/// thing to say badly:
///
/// * nothing has happened yet -- 0% gives a division by zero, and "infinite"
///   is not an estimate;
/// * it has barely started. The first percent of a two-hour encode arrives in a
///   few seconds and implies eight minutes; the number is wrong by an order of
///   magnitude and settles within seconds, so showing it means showing a
///   number that visibly lies before it stabilises;
/// * it is done, where the answer is not "remaining" at all.
pub fn remaining(elapsed_ms: u128, percent: u8) -> Option<Duration> {
    if (percent == 0) || (percent >= 100) {
        return None;
    }

    // Three seconds, and at least three percent. Either alone is not enough: a
    // fast encode reaches 40% in under a second, and a slow one takes a minute
    // to reach 1%.
    if (elapsed_ms < 3_000) || (percent < 3) {
        return None;
    }

    let left = elapsed_ms * u128::from(100 - percent) / u128::from(percent);
    let left = Duration::from_millis(left.min(u128::from(u64::MAX)) as u64);

    // Nothing worth saying about the last few seconds. A countdown from eight
    // is gone before it is read, and the bar itself already says the same thing
    // by being nearly full -- so this is where the estimate stops competing
    // with it.
    if left < Duration::from_secs(10) {
        return None;
    }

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
    fn it_says_nothing_rather_than_something_wrong() {
        // No progress: the arithmetic is a division by zero and the honest
        // answer is that nobody knows yet.
        assert_eq!(remaining(60_000, 0), None);

        // Finished: "remaining" is the wrong word for none.
        assert_eq!(remaining(60_000, 100), None);

        // Barely started. One percent after three seconds implies five minutes,
        // and the number would visibly change by an order of magnitude within
        // the next second -- an estimate that is seen to lie is worse than one
        // that has not appeared yet.
        assert_eq!(remaining(3_000, 1), None);
        assert_eq!(remaining(2_900, 50), None, "three seconds, whatever the percentage");

        // And a fast job that is already far along still waits the two seconds,
        // because the sample is too short to divide by.
        assert_eq!(remaining(500, 40), None);

        // And nothing about the last few seconds: 95% after a minute is three
        // seconds left, which is gone before it can be read.
        assert_eq!(remaining(60_000, 95), None);
        assert!(remaining(60_000, 80).is_some(), "fifteen seconds is still worth saying");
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

    #[test]
    fn a_pace_measures_from_when_it_started() {
        let pace = Pace::started();
        assert!(pace.elapsed_ms() < 1_000, "a fresh pace has barely elapsed");
        // And says nothing yet, which is the guard doing its job rather than an
        // accident of the clock.
        assert_eq!(pace.remaining(Some(50)), None);
        assert_eq!(pace.remaining(None), None);
    }
}
