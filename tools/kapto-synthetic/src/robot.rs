// SPDX-License-Identifier: Apache-2.0

//! The robot an episode is recorded from ([`crate::record`]): its streams,
//! each the sample arm's message ([`crate::payload`]) or the same as a ROS
//! 2 robot's `JointState` ([`crate::joint_state`]), a camera's frames
//! ([`crate::camera`]) or a simulation's clock ([`crate::clock`]), each at
//! its own rate. Described by the command's flags ([`Robot::of`]) or by a
//! robot file ([`Robot::parse`]):
//!
//! ```toml
//! [streams.arm_joints]
//! kind = "arm"
//! rate_hz = 500
//!
//! [streams.joint_states]
//! kind = "joint_state"
//! rate_hz = 500
//!
//! [streams.camera]
//! kind = "camera"
//! rate_hz = 30
//! size = "640x480"
//! raw = false        # true: pixels in rgb8 instead of JPEG
//!
//! [streams.clock]
//! kind = "clock"
//! rate_hz = 100
//! speed = 0.5          # simulated seconds a second; 1 if left out
//! pause_every_s = 20   # with pause_for_s: paused at the end of each window
//! pause_for_s = 3
//! reset_every_s = 60   # its time back to zero
//! ```

use kapto_core::StreamId;
use toml_edit::{Item, TableLike};

use crate::Config;
use crate::clock::Clock;

/// The most streams a robot may have: each is given a port from 9000 in
/// the declarations its recording carries.
pub const MOST_STREAMS: usize = 512;

/// What one of the robot's streams sends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// The sample arm's message: 7 joints and the gripper.
    Arm,
    /// A camera's frames of this size: JPEG, or pixels in `rgb8` if `raw`.
    Camera {
        /// Pixels across.
        width: u16,
        /// Pixels down.
        height: u16,
        /// Pixels in `rgb8` instead of JPEG.
        raw: bool,
    },
    /// A simulation's clock.
    Clock(Clock),
    /// The sample arm as a ROS 2 robot publishes it: a
    /// `sensor_msgs/msg/JointState` in CDR.
    JointState,
}

/// One of the robot's streams.
#[derive(Clone, Debug, PartialEq)]
pub struct RobotStream {
    /// Its name, as a stream's.
    pub id: String,
    /// Messages a second.
    pub rate_hz: u32,
    /// What it sends.
    pub kind: Kind,
}

/// The streams of a robot to record.
#[derive(Clone, Debug, PartialEq)]
pub struct Robot {
    /// Its streams, in the order they are recorded.
    pub streams: Vec<RobotStream>,
}

impl Robot {
    /// The robot `text`, a robot file, describes.
    ///
    /// # Errors
    ///
    /// The first problem found, naming the stream and the key.
    pub fn parse(text: &str) -> Result<Self, String> {
        let document = toml_edit::Document::parse(text).map_err(|error| error.to_string())?;
        let streams = document
            .get("streams")
            .and_then(Item::as_table_like)
            .ok_or("a robot file needs a [streams.<name>] table for each stream")?;
        let robot = Self {
            streams: streams
                .iter()
                .map(|(id, table)| {
                    let table = table
                        .as_table_like()
                        .ok_or_else(|| format!("`streams.{id}` must be a table"))?;
                    stream(id, table)
                })
                .collect::<Result<_, String>>()?,
        };
        robot.validate()?;
        Ok(robot)
    }

    /// The robot `config`'s flags describe: its streams, all at its rate,
    /// named as the sample arm's package names its stream (`arm_joints`,
    /// then `arm_joints_1` and on), or `camera`, `camera_1` and on.
    #[must_use]
    pub fn of(config: &Config) -> Self {
        let (name, kind) = match config.camera {
            Some((width, height)) => (
                "camera",
                Kind::Camera {
                    width,
                    height,
                    raw: config.raw_camera,
                },
            ),
            None => ("arm_joints", Kind::Arm),
        };
        let streams = (0..config.streams)
            .map(|stream| RobotStream {
                id: if stream == 0 {
                    name.to_owned()
                } else {
                    format!("{name}_{stream}")
                },
                rate_hz: config.rate_hz,
                kind,
            })
            .collect();
        Self { streams }
    }

    /// Checks the robot, explaining the first problem found.
    ///
    /// # Errors
    ///
    /// A message saying which stream is wrong and why.
    pub fn validate(&self) -> Result<(), String> {
        if self.streams.is_empty() {
            return Err("a robot needs at least one stream".to_owned());
        }
        if self.streams.len() > MOST_STREAMS {
            return Err(format!("a robot has at most {MOST_STREAMS} streams"));
        }
        for stream in &self.streams {
            if stream.id.parse::<StreamId>().is_err() {
                return Err(format!(
                    "`{}` isn't a stream name: lowercase letters, digits and underscores",
                    stream.id
                ));
            }
            if !(1..=1_000_000).contains(&stream.rate_hz) {
                return Err(format!(
                    "`streams.{}.rate_hz` must be a whole number from 1 to 1000000",
                    stream.id
                ));
            }
            if let Kind::Camera { width, height, .. } = stream.kind
                && (width < 8 || height < 8)
            {
                return Err(format!(
                    "`streams.{}` needs frames of at least 8x8",
                    stream.id
                ));
            }
        }
        Ok(())
    }
}

/// Stream `id` of a robot file, from its `table`.
#[allow(
    clippy::cast_precision_loss,
    reason = "a clock's seconds, written as a whole number"
)]
fn stream(id: &str, table: &dyn TableLike) -> Result<RobotStream, String> {
    let rate_hz = match table.get("rate_hz") {
        None => return Err(format!("`streams.{id}` needs `rate_hz`, messages a second")),
        Some(rate) => rate
            .as_integer()
            .and_then(|rate| u32::try_from(rate).ok())
            .ok_or_else(|| {
                format!("`streams.{id}.rate_hz` must be a whole number from 1 to 1000000")
            })?,
    };
    let (kind, keys): (Kind, &[&str]) = match table.get("kind").and_then(Item::as_str) {
        Some("arm") => (Kind::Arm, &["kind", "rate_hz"]),
        Some("joint_state") => (Kind::JointState, &["kind", "rate_hz"]),
        Some("camera") => {
            let size = table
                .get("size")
                .ok_or_else(|| {
                    format!("`streams.{id}` is a camera: it needs `size`, e.g. \"640x480\"")
                })?
                .as_str()
                .ok_or_else(|| format!("`streams.{id}.size` must be a string, e.g. \"640x480\""))?;
            let (width, height) =
                frame_size(size).map_err(|problem| format!("`streams.{id}.size`: {problem}"))?;
            let raw = match table.get("raw") {
                None => false,
                Some(raw) => raw
                    .as_bool()
                    .ok_or_else(|| format!("`streams.{id}.raw` must be true or false"))?,
            };
            (
                Kind::Camera { width, height, raw },
                &["kind", "rate_hz", "size", "raw"],
            )
        }
        Some("clock") => {
            let seconds = |key: &str| -> Result<Option<f64>, String> {
                table
                    .get(key)
                    .map(|value| {
                        value
                            .as_float()
                            .or_else(|| value.as_integer().map(|n| n as f64))
                            .ok_or_else(|| format!("`streams.{id}.{key}` must be a number"))
                    })
                    .transpose()
            };
            let clock = Clock {
                speed: seconds("speed")?.unwrap_or(1.0),
                pause_every_s: seconds("pause_every_s")?,
                pause_for_s: seconds("pause_for_s")?.unwrap_or(0.0),
                reset_every_s: seconds("reset_every_s")?,
            };
            if table.contains_key("pause_for_s") != table.contains_key("pause_every_s") {
                return Err(format!(
                    "`streams.{id}` needs `pause_every_s` and `pause_for_s` together"
                ));
            }
            clock
                .validate()
                .map_err(|problem| format!("`streams.{id}`: {problem}"))?;
            (
                Kind::Clock(clock),
                &[
                    "kind",
                    "rate_hz",
                    "speed",
                    "pause_every_s",
                    "pause_for_s",
                    "reset_every_s",
                ],
            )
        }
        _ => {
            return Err(format!(
                "`streams.{id}` needs `kind`, \"arm\", \"joint_state\", \"camera\" or \"clock\""
            ));
        }
    };
    if let Some((key, _)) = table.iter().find(|(key, _)| !keys.contains(key)) {
        return Err(format!(
            "`streams.{id}.{key}` isn't a key of this kind of stream; it takes {}",
            keys.join(", ")
        ));
    }
    Ok(RobotStream {
        id: id.to_owned(),
        rate_hz,
        kind,
    })
}

/// A frame size written `WIDTHxHEIGHT`.
///
/// # Errors
///
/// What isn't a size.
pub fn frame_size(text: &str) -> Result<(u16, u16), String> {
    let (width, height) = text
        .split_once('x')
        .ok_or_else(|| format!("`{text}` isn't WIDTHxHEIGHT, e.g. 640x480"))?;
    let side = |side: &str| {
        side.parse::<u16>()
            .ok()
            .filter(|&pixels| pixels > 0)
            .ok_or_else(|| format!("`{side}` isn't a number of pixels from 1 to 65535"))
    };
    Ok((side(width)?, side(height)?))
}
