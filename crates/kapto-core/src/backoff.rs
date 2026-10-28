// SPDX-License-Identifier: Apache-2.0

//! How long to wait before trying again: twice as long as the time before,
//! from a first wait up to a maximum, each wait random within its range so
//! robots that failed together (a lost link, a restarted server) don't all
//! try again at the same moment.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::time::Duration;

/// Where in its range a wait falls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jitter {
    /// Between half and all of the longest wait: never much shorter than
    /// the doubling asks for. Reconnecting to a robot waits so.
    UpperHalf,
    /// Anywhere from nothing up to the longest wait ("full jitter"),
    /// spreading tries the most. Uploads wait so.
    Full,
}

/// The waits before each new try.
#[derive(Clone, Debug)]
pub struct Backoff {
    initial: Duration,
    max: Duration,
    jitter: Jitter,
    /// The random sequence's state: the waits only need to differ between
    /// robots and tries, not to be unpredictable.
    state: u64,
}

impl Backoff {
    /// Waits from `initial` doubling up to `max` (never below `initial`),
    /// drawn from the operating system's randomness, so robots started
    /// together still draw different ones.
    #[must_use]
    pub fn new(initial: Duration, max: Duration, jitter: Jitter) -> Self {
        Self::seeded(initial, max, jitter, RandomState::new().hash_one(()))
    }

    /// The same, drawn from `seed`: the same seed draws the same waits, for
    /// tests.
    #[must_use]
    pub fn seeded(initial: Duration, max: Duration, jitter: Jitter, seed: u64) -> Self {
        Self {
            initial,
            max: max.max(initial),
            jitter,
            state: seed,
        }
    }

    /// The longest wait before try `retry` (0 for the first retry): the
    /// initial wait doubled `retry` times, at most the maximum.
    #[must_use]
    pub fn cap(&self, retry: u32) -> Duration {
        let doubled = self.initial.saturating_mul(1_u32 << retry.min(31));
        doubled.min(self.max)
    }

    /// The wait before try `retry`: a random time up to [`Backoff::cap`],
    /// from its upper half or all of it as the jitter says.
    pub fn wait(&mut self, retry: u32) -> Duration {
        let cap = self.cap(retry);
        let shortest = match self.jitter {
            Jitter::UpperHalf => cap / 2,
            Jitter::Full => Duration::ZERO,
        };
        let range = crate::nanos(cap.saturating_sub(shortest));
        shortest + Duration::from_nanos(self.next() % range.saturating_add(1))
    }

    /// `SplitMix64`: a fast generator with a full period, plenty for
    /// spreading waits.
    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn the_longest_wait_doubles_from_the_first_up_to_the_maximum() {
        let backoff = Backoff::seeded(500 * MS, 5000 * MS, Jitter::Full, 1);
        let caps: Vec<u128> = (0..6).map(|retry| backoff.cap(retry).as_millis()).collect();
        assert_eq!(caps, [500, 1000, 2000, 4000, 5000, 5000]);
        assert_eq!(backoff.cap(1000), 5000 * MS, "never overflows");
    }

    #[test]
    fn a_maximum_below_the_first_wait_is_the_first_wait() {
        let backoff = Backoff::seeded(500 * MS, 100 * MS, Jitter::Full, 1);
        assert_eq!(backoff.cap(3), 500 * MS);
    }

    #[test]
    fn upper_half_waits_are_never_shorter_than_half_their_longest() {
        let mut backoff = Backoff::new(100 * MS, 1000 * MS, Jitter::UpperHalf);
        for (retry, cap_ms) in [100, 200, 400, 800, 1000, 1000].into_iter().enumerate() {
            let cap = cap_ms * MS;
            for _ in 0..100 {
                let wait = backoff.wait(u32::try_from(retry).unwrap());
                assert!(wait >= cap / 2 && wait <= cap, "{wait:?} for {cap:?}");
            }
        }
    }

    #[test]
    fn full_waits_spread_over_their_whole_range() {
        let mut backoff = Backoff::seeded(100 * MS, 1000 * MS, Jitter::Full, 7);
        let waits: Vec<Duration> = (0..1000).map(|_| backoff.wait(3)).collect();
        assert!(waits.iter().all(|wait| *wait <= 800 * MS));
        let mean = waits.iter().sum::<Duration>() / 1000;
        assert!(
            (300..500).contains(&mean.as_millis()),
            "spread over the whole range: {mean:?}"
        );
    }

    #[test]
    fn the_same_seed_draws_the_same_waits_and_another_seed_others() {
        let draw = |seed| {
            let mut backoff = Backoff::seeded(1000 * MS, 60_000 * MS, Jitter::Full, seed);
            (0..5).map(|retry| backoff.wait(retry)).collect::<Vec<_>>()
        };
        assert_eq!(draw(1), draw(1));
        assert_ne!(draw(1), draw(2));
    }

    #[test]
    fn unseeded_backoffs_draw_differently_so_robots_dont_retry_in_lockstep() {
        let waits: std::collections::BTreeSet<Duration> = (0..20)
            .map(|_| Backoff::new(1000 * MS, 1000 * MS, Jitter::UpperHalf).wait(0))
            .collect();
        assert!(waits.len() > 1);
    }

    #[test]
    fn many_retries_never_overflow() {
        let mut backoff = Backoff::new(100 * MS, 5000 * MS, Jitter::UpperHalf);
        for retry in 0..1_000 {
            assert!(backoff.wait(retry) <= 5000 * MS);
        }
    }
}
