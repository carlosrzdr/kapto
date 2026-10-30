// SPDX-License-Identifier: Apache-2.0

//! A simulation's clock, as a simulator publishes its time: running at a
//! speed of its own, holding still while paused, and going back to zero on
//! a reset. Its message is the simulated time in seconds, an `f64`, which
//! Kapto reads as a `time` field; given the role `time.simulated`, Kapto
//! maps the episode's receive time to it.

/// The message's size in bytes.
pub const SIZE: usize = 8;

/// How a simulation's time runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    /// Simulated seconds a real second: 0.5 for a simulation at half
    /// speed.
    pub speed: f64,
    /// Every this many real seconds the simulation pauses for
    /// `pause_for_s`, at the end of the window, its clock holding still.
    pub pause_every_s: Option<f64>,
    /// How long each pause lasts, in real seconds.
    pub pause_for_s: f64,
    /// Every this many real seconds the simulation is reset, its time back
    /// to zero.
    pub reset_every_s: Option<f64>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            speed: 1.0,
            pause_every_s: None,
            pause_for_s: 0.0,
            reset_every_s: None,
        }
    }
}

impl Clock {
    /// Checks the clock, explaining the first problem found.
    ///
    /// # Errors
    ///
    /// What is wrong, naming the key.
    pub fn validate(&self) -> Result<(), String> {
        if !(self.speed.is_finite() && self.speed > 0.0) {
            return Err(
                "`speed` must be a number of simulated seconds a second, over 0".to_owned(),
            );
        }
        if let Some(every) = self.pause_every_s
            && !(every.is_finite() && self.pause_for_s > 0.0 && self.pause_for_s < every)
        {
            return Err("`pause_for_s` must be over 0 and under `pause_every_s`".to_owned());
        }
        if self
            .reset_every_s
            .is_some_and(|every| !(every.is_finite() && every > 0.0))
        {
            return Err("`reset_every_s` must be a number of seconds over 0".to_owned());
        }
        Ok(())
    }

    /// The simulated time, in seconds, `real_s` seconds into the episode.
    #[must_use]
    pub fn simulated_s(&self, real_s: f64) -> f64 {
        let since_reset = self
            .reset_every_s
            .map_or(real_s, |every| real_s.rem_euclid(every));
        let paused = self.pause_every_s.map_or(0.0, |every| {
            let windows = (since_reset / every).floor();
            let into = since_reset - windows * every;
            windows * self.pause_for_s + (into - (every - self.pause_for_s)).max(0.0)
        });
        self.speed * (since_reset - paused)
    }

    /// The message sent `real_s` seconds into the episode.
    #[must_use]
    pub fn message(&self, real_s: f64) -> [u8; SIZE] {
        self.simulated_s(real_s).to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_half_speed_simulation_counts_half_a_second_a_second() {
        let clock = Clock {
            speed: 0.5,
            ..Clock::default()
        };
        assert!(close(clock.simulated_s(4.0), 2.0));
    }

    #[test]
    fn a_pause_holds_the_clock_still_at_the_end_of_each_window() {
        // Every 10 s, paused for the last 2.
        let clock = Clock {
            pause_every_s: Some(10.0),
            pause_for_s: 2.0,
            ..Clock::default()
        };
        assert!(close(clock.simulated_s(8.0), 8.0));
        assert!(close(clock.simulated_s(9.5), 8.0), "paused");
        assert!(
            close(clock.simulated_s(12.0), 10.0),
            "two paused seconds behind"
        );
    }

    #[test]
    fn a_reset_takes_the_clock_back_to_zero() {
        let clock = Clock {
            reset_every_s: Some(5.0),
            ..Clock::default()
        };
        assert!(close(clock.simulated_s(4.0), 4.0));
        assert!(close(clock.simulated_s(6.0), 1.0));
    }

    #[test]
    fn a_clock_that_cant_run_is_refused_saying_why() {
        for (clock, said) in [
            (
                Clock {
                    speed: 0.0,
                    ..Clock::default()
                },
                "speed",
            ),
            (
                Clock {
                    pause_every_s: Some(1.0),
                    pause_for_s: 1.0,
                    ..Clock::default()
                },
                "pause_for_s",
            ),
            (
                Clock {
                    reset_every_s: Some(0.0),
                    ..Clock::default()
                },
                "reset_every_s",
            ),
        ] {
            assert!(clock.validate().unwrap_err().contains(said));
        }
    }
}
