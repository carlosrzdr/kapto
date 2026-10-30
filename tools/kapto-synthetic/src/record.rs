// SPDX-License-Identifier: Apache-2.0

//! A robot's episode ([`crate::robot`]) written straight to a recording,
//! by Kapto's own writer, as fast as the disk takes it rather than at the
//! robot's pace: an hour of a robot in seconds, for tests and benchmarks
//! of what reads recordings.
//!
//! Only the recording is written (`recording.mcap`), not the rest of an
//! episode's folder (`episode.json`, the manifest, `_FINALISED`). It
//! carries a robot package as a recording does, the sample arm's with the
//! streams' declarations (`streams.toml`) and a mapping of its own
//! (`package`), and each stream's layout is stored in its channel, as
//! Kapto's recorder stores them, so it can be read back, decoded and
//! replayed without anything else. Each message's receive
//! time is the moment it was due; its source time, the same moment. A
//! camera's frame is stored as Kapto stores one it received over TCP:
//! after its length, in 4 bytes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kapto_capture::layout::stored_schema;
use kapto_capture::{Batch, ChannelSpec, LossCounters, Recording, WriterConfig};
use kapto_config::carried::{carried_file, first};
use kapto_config::{PACKAGE_FILE, QA_FILE, parse_streams_with};
use kapto_core::{ClockMap, ClockSample, KaptoError, RecvTime};

use crate::camera::Frames;
use crate::clock;
use crate::joint_state::{JOINT_NAMES, JointState};
use crate::payload::{SIZE, Sample, gripper_at, joints_at};
use crate::robot::{Kind, Robot, RobotStream};

/// The file a recording is written to in its episode's folder, as Kapto
/// names it.
pub use kapto_capture::finalise::RECORDING_FILE;

/// The sample arm's stream declaration, whose message every arm stream
/// sends.
const ARM7_STREAMS: &str = include_str!("../../../packages/arm7/streams.toml");
/// The rest of the sample arm's package, which a recording carries.
const ARM7_PACKAGE: &str = include_str!("../../../packages/arm7/package.toml");
const ARM7_URDF: &str = include_str!("../../../packages/arm7/urdf/arm7.urdf");
const ARM7_MAPPING: &str = include_str!("../../../packages/arm7/mapping.toml");
const ARM7_QA: &str = include_str!("../../../packages/arm7/qa.toml");
/// The sample arm as a ROS 2 robot declares its stream, and the `.msg`
/// files its type is put together from, by where a package keeps them.
const ARM7_ROS2_STREAMS: &str = include_str!("../../../packages/arm7_ros2/streams.toml");
const MSG_FILES: [(&str, &str); 3] = [
    (
        "msg/sensor_msgs/msg/JointState.msg",
        include_str!("../../../packages/arm7_ros2/msg/sensor_msgs/msg/JointState.msg"),
    ),
    (
        "msg/std_msgs/msg/Header.msg",
        include_str!("../../../packages/arm7_ros2/msg/std_msgs/msg/Header.msg"),
    ),
    (
        "msg/builtin_interfaces/msg/Time.msg",
        include_str!("../../../packages/arm7_ros2/msg/builtin_interfaces/msg/Time.msg"),
    ),
];

/// What [`record`] wrote.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// The recording.
    pub path: PathBuf,
    /// Messages written, every stream's.
    pub messages: u64,
    /// When the first message was due, in UTC nanoseconds: each message's
    /// receive time is this plus how far into the episode it was sent.
    pub start_utc_ns: i64,
}

/// A stream being recorded: what it sends, and when it next sends.
struct Sending<'a> {
    stream: &'a RobotStream,
    /// Its place among the streams of its kind, which moves its arm or
    /// picks its frames.
    nth: u16,
    frames: Option<Frames>,
    sent: u64,
}

impl Sending<'_> {
    /// When its next message is due, in nanoseconds into the episode.
    fn next_ns(&self) -> u64 {
        let ns = u128::from(self.sent) * 1_000_000_000 / u128::from(self.stream.rate_hz);
        u64::try_from(ns).unwrap_or(u64::MAX)
    }

    /// Its largest message, in bytes: a camera's frame after its length.
    fn largest(&self) -> usize {
        match (&self.frames, self.stream.kind) {
            (Some(frames), _) => frames.largest() + 4,
            (None, Kind::Clock(_)) => clock::SIZE,
            (None, Kind::JointState) => joint_state_size(),
            (None, _) => SIZE,
        }
    }
}

/// Writes `robot`'s episode, `duration` long, into `folder` (made if
/// needed) as `recording.mcap`, with Kapto's writer.
///
/// # Errors
///
/// If the robot isn't valid, Kapto refuses the streams' declarations (a
/// camera's frames too large, say), a camera's frames can't be made, or the
/// recording can't be written.
pub fn record(robot: &Robot, folder: &Path, duration: Duration) -> Result<Recorded, String> {
    robot.validate()?;
    let mut sending = sending(robot)?;
    let path = folder.join(RECORDING_FILE);
    let declarations = streams_toml(&sending);
    let declared = parse_streams_with(
        &carried_file(&path, "streams.toml", declarations.as_bytes()),
        &mut |package, type_name| {
            let wanted = format!("msg/{package}/msg/{type_name}.msg");
            MSG_FILES
                .iter()
                .find(|(path, _)| *path == wanted)
                .map(|(_, text)| (*text).to_owned())
        },
    )
    .map_err(|errors| first(errors).to_string())?;
    std::fs::create_dir_all(folder)
        .map_err(|error| format!("can't make {}: {error}", folder.display()))?;
    let start_utc_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_nanos()).ok())
        .unwrap_or(0);
    let clock = ClockMap::new(ClockSample {
        mono: RecvTime::from_nanos(0),
        utc_ns: start_utc_ns,
        uncertainty: Duration::ZERO,
    });
    // Each stream's layout in its channel, as Kapto's recorder stores it.
    let channels: Vec<ChannelSpec> = declared
        .iter()
        .zip(0_u16..)
        .map(|(declaration, index)| ChannelSpec {
            stream: index,
            id: declaration.id.clone(),
            schema: stored_schema(declaration),
        })
        .collect();
    let failed = |error: KaptoError| error.to_string();
    let mut recording =
        Recording::create(&path, &channels, &clock, &WriterConfig::default()).map_err(failed)?;
    for (name, media_type, contents) in package(robot, &declarations) {
        recording
            .attach(name, media_type, start_utc_ns, contents.as_bytes())
            .map_err(failed)?;
    }
    let messages = written(&mut recording, &mut sending, start_utc_ns, duration)?;
    recording.finish(&clock).map_err(failed)?;
    Ok(Recorded {
        path,
        messages,
        start_utc_ns,
    })
}

/// Writes each stream's messages into `recording` as they fall due over
/// `duration`, those due at once in one batch: how many.
fn written(
    recording: &mut Recording,
    sending: &mut [Sending<'_>],
    start_utc_ns: i64,
    duration: Duration,
) -> Result<u64, String> {
    let largest = sending.iter().map(Sending::largest).max().unwrap_or(SIZE);
    let counters = LossCounters::new(sending.len());
    let mut batch = Batch::new(sending.len(), largest);
    let mut message = Vec::with_capacity(largest);
    let end_ns = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
    let mut messages = 0;
    while let Some(due) = sending
        .iter()
        .map(Sending::next_ns)
        .min()
        .filter(|&due| due < end_ns)
    {
        batch.clear();
        #[allow(
            clippy::cast_precision_loss,
            reason = "nanoseconds into an episode of hours at most"
        )]
        let seconds = due as f64 / 1e9;
        for (one, index) in sending.iter_mut().zip(0_u16..) {
            if one.next_ns() != due {
                continue;
            }
            message.clear();
            if let Some(frames) = &one.frames {
                let frame = frames.frame(one.nth, one.sent);
                let length = u32::try_from(frame.len()).unwrap_or(u32::MAX);
                message.extend_from_slice(&length.to_le_bytes());
                message.extend_from_slice(frame);
            } else if let Kind::Clock(clock) = one.stream.kind {
                message.extend_from_slice(&clock.message(seconds));
            } else if one.stream.kind == Kind::JointState {
                let source_ns = start_utc_ns.unsigned_abs() + due;
                joint_state(one.nth, seconds, source_ns, &mut message);
            } else {
                let mut arm = [0_u8; SIZE];
                Sample {
                    seq: u32::try_from(one.sent % (1 << 32)).unwrap_or(0),
                    source_time_ns: start_utc_ns.unsigned_abs() + due,
                    joints: joints_at(one.nth, seconds),
                    gripper: gripper_at(one.nth, seconds),
                }
                .encode(&mut arm);
                message.extend_from_slice(&arm);
            }
            batch.push(index, &message);
            one.sent += 1;
            messages += 1;
        }
        batch.set_recv_time(RecvTime::from_nanos(due));
        recording
            .write(&batch, &counters)
            .map_err(|error| error.to_string())?;
    }
    Ok(messages)
}

/// Each of `robot`'s streams, ready to send: a camera's frames made.
fn sending(robot: &Robot) -> Result<Vec<Sending<'_>>, String> {
    let (mut arms, mut cameras, mut clocks) = (0_u16, 0_u16, 0_u16);
    robot
        .streams
        .iter()
        .map(|stream| {
            let (nth, frames) = match stream.kind {
                Kind::Arm | Kind::JointState => (&mut arms, None),
                Kind::Clock(_) => (&mut clocks, None),
                Kind::Camera { width, height, raw } => {
                    let frames = if raw {
                        Frames::raw(width, height, stream.rate_hz)
                    } else {
                        Frames::new(width, height, stream.rate_hz).map_err(|error| {
                            format!("can't make `{}`'s frames: {error}", stream.id)
                        })?
                    };
                    (&mut cameras, Some(frames))
                }
            };
            let one = Sending {
                stream,
                nth: *nth,
                frames,
                sent: 0,
            };
            *nth += 1;
            Ok(one)
        })
        .collect()
}

/// The declarations of the streams being recorded, as a robot package's
/// `streams.toml`: an arm's as `packages/arm7` declares its stream, a
/// camera's as a TCP camera's, each message its largest frame after its
/// length. The addresses are never bound: they are where the robot would
/// send.
fn streams_toml(sending: &[Sending<'_>]) -> String {
    let arm = ARM7_STREAMS
        .find("[streams.arm_joints]")
        .map_or(ARM7_STREAMS, |at| &ARM7_STREAMS[at..]);
    let ros2_arm = ARM7_ROS2_STREAMS
        .find("[streams.arm_joints]")
        .map_or(ARM7_ROS2_STREAMS, |at| &ARM7_ROS2_STREAMS[at..]);
    let mut text =
        String::from("# Written by kapto-synthetic: the streams this recording holds.\n");
    for (one, port) in sending.iter().zip(9000_u32..) {
        let RobotStream { id, rate_hz, kind } = one.stream;
        match *kind {
            Kind::Arm => {
                text.push('\n');
                text.push_str(
                    &arm.replace("streams.arm_joints", &format!("streams.{id}"))
                        .replace("rate_hz = 2000", &format!("rate_hz = {rate_hz}"))
                        .replace("127.0.0.1:9000", &format!("127.0.0.1:{port}")),
                );
            }
            Kind::Camera { width, height, raw } => {
                let camera = if raw {
                    format!(
                        "{{ format = \"raw\", width = {width}, height = {height}, encoding = \"rgb8\" }}"
                    )
                } else {
                    "{ format = \"jpeg\" }".to_owned()
                };
                _ = write!(
                    text,
                    "\n[streams.{id}]\nrate_hz = {rate_hz}\nmax_message_bytes = {}\n\
                     tcp = {{ listen = \"127.0.0.1:{port}\", framing = {{ kind = \"length_prefix\", length_bytes = 4 }} }}\n\
                     camera = {camera}\n",
                    one.largest()
                );
            }
            Kind::JointState => {
                let topic = if one.nth == 0 {
                    "/joint_states".to_owned()
                } else {
                    format!("/joint_states_{}", one.nth)
                };
                text.push('\n');
                text.push_str(
                    &ros2_arm
                        .replace("streams.arm_joints", &format!("streams.{id}"))
                        .replace("rate_hz = 2000", &format!("rate_hz = {rate_hz}"))
                        .replace("\"/joint_states\"", &format!("\"{topic}\"")),
                );
            }
            Kind::Clock(_) => {
                _ = write!(
                    text,
                    "\n[streams.{id}]\nrate_hz = {rate_hz}\nmax_message_bytes = {}\n\
                     udp = {{ bind = \"127.0.0.1:{port}\" }}\n\
                     decoder = {{ kind = \"struct\", fields = [{{ name = \"time\", type = \"time\", offset = 0, unit = \"s\" }}] }}\n",
                    clock::SIZE
                );
            }
        }
    }
    text
}

/// The files of the robot package the recording carries, each with its
/// media type (a ROS 2 stream's `.msg` files among them), as a recording
/// carries its package's, but its meshes: the sample arm's description,
/// its quality checks, `declarations` as its streams, and a mapping that
/// drives the arm by a stream named `arm_joints` if the robot has one (the
/// arm's message or its ROS 2 `JointState`, whose fields are named alike), as
/// `packages/arm7` does, and gives a clock the role `time.simulated`, so
/// what reads the recording follows the simulation's time.
fn package(robot: &Robot, declarations: &str) -> Vec<(&'static str, &'static str, String)> {
    let mut mapping = String::new();
    if robot.streams.iter().any(|stream| {
        stream.id == "arm_joints" && matches!(stream.kind, Kind::Arm | Kind::JointState)
    }) {
        mapping.push_str(ARM7_MAPPING);
    }
    if let Some(clock) = robot
        .streams
        .iter()
        .find(|stream| matches!(stream.kind, Kind::Clock(_)))
    {
        if !mapping.contains("[roles]") {
            mapping.push_str("\n[roles]\n");
        }
        _ = writeln!(mapping, "\"time.simulated\" = \"{}.time\"", clock.id);
    }
    let toml = "application/toml";
    let mut files = vec![
        (PACKAGE_FILE, toml, ARM7_PACKAGE.to_owned()),
        ("urdf/arm7.urdf", "application/xml", ARM7_URDF.to_owned()),
        (QA_FILE, toml, ARM7_QA.to_owned()),
        ("streams.toml", toml, declarations.to_owned()),
        ("mapping.toml", toml, mapping),
    ];
    // A ROS 2 stream's type, put together from its `.msg` files.
    if robot
        .streams
        .iter()
        .any(|stream| stream.kind == Kind::JointState)
    {
        files.extend(
            MSG_FILES
                .iter()
                .map(|(path, text)| (*path, "text/plain", (*text).to_owned())),
        );
    }
    files
}

/// The ROS 2 `JointState` stream `nth` sends `seconds` into the episode,
/// stamped `source_ns` (UTC nanoseconds), into `out`: the arm's joints then
/// its gripper, as `packages/arm7_ros2` maps them.
fn joint_state(nth: u16, seconds: f64, source_ns: u64, out: &mut Vec<u8>) {
    let joints = joints_at(nth, seconds);
    let mut position = [0.0; JOINT_NAMES.len()];
    position[..joints.len()].copy_from_slice(&joints);
    position[joints.len()] = gripper_at(nth, seconds);
    let stamp = (
        i32::try_from(source_ns / 1_000_000_000).unwrap_or(i32::MAX),
        u32::try_from(source_ns % 1_000_000_000).unwrap_or(0),
    );
    JointState {
        stamp,
        frame_id: "",
        name: &JOINT_NAMES,
        position: &position,
        velocity: &[],
        effort: &[],
    }
    .encode(out);
}

/// A `JointState`'s size, the same for every one the arm sends.
fn joint_state_size() -> usize {
    let mut message = Vec::new();
    joint_state(0, 0.0, 0, &mut message);
    message.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arms_declaration_is_the_sample_arms_with_its_name_rate_and_port() {
        // What `streams_toml` replaces, so a change to the sample package
        // that moves them is caught here.
        for part in ["[streams.arm_joints]", "rate_hz = 2000", "127.0.0.1:9000"] {
            assert!(
                ARM7_STREAMS.contains(part),
                "packages/arm7/streams.toml lost `{part}`"
            );
        }
    }
}
