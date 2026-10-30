// SPDX-License-Identifier: Apache-2.0

//! An episode written straight to a recording, read back as Kapto replays
//! one: the declarations it carries parse, each stream's layout is stored
//! in its channel as well, every stream has its rate's
//! messages, each arm's values are where the arm was when they were due,
//! and a camera's frames are whole. What can't be recorded is refused
//! before anything is written, saying why.

#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    clippy::cast_precision_loss,
    clippy::cast_possible_wrap,
    reason = "test helpers fail the test loudly; the values are copied, not computed"
)]

use std::collections::BTreeMap;
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::Duration;

use kapto_capture::layout::stored_streams;
use kapto_capture::reader::{read_recording, read_start};
use kapto_config::carried::{carried_manifest, carried_streams};
use kapto_core::simulated::{ClockReading, SimulatedClock};
use kapto_decode::Value;
use kapto_decode::camera::{Frame, frame};
use kapto_synthetic::payload::{gripper_at, joints_at};
use kapto_synthetic::record::record;
use kapto_synthetic::robot::Robot;

const ROBOT: &str = r#"
[streams.arm_joints]
kind = "arm"
rate_hz = 500

[streams.arm_slow]
kind = "arm"
rate_hz = 100

[streams.camera]
kind = "camera"
rate_hz = 10
size = "64x48"

[streams.camera_raw]
kind = "camera"
rate_hz = 5
size = "32x24"
raw = true
"#;

fn scratch(name: &str) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("kapto-synthetic-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

#[test]
fn an_episode_reads_back_as_kapto_replays_it_each_stream_at_its_rate() {
    let folder = scratch("record");
    let robot = Robot::parse(ROBOT).unwrap();
    let recorded = record(&robot, &folder, Duration::from_secs(2)).unwrap();
    assert_eq!(recorded.messages, 2 * (500 + 100 + 10 + 5));

    let start = read_start(&recorded.path).unwrap();
    let manifest = carried_manifest(&start.attachments, &recorded.path).unwrap();
    assert_eq!(
        manifest.as_ref().map(|manifest| manifest.id.as_str()),
        Some("arm7"),
        "the sample arm's package"
    );
    let declared = carried_streams(&start.attachments, &recorded.path, manifest.as_ref()).unwrap();
    let ids: Vec<String> = declared
        .iter()
        .map(|stream| stream.id.to_string())
        .collect();
    assert_eq!(ids, ["arm_joints", "arm_slow", "camera", "camera_raw"]);
    // Each stream's layout is stored in its channel too, as Kapto's
    // recorder stores it: the same layout, for what reads stored ones.
    let stored = stored_streams(&recorded.path).unwrap();
    for (carried, stored) in declared.iter().zip(&stored) {
        assert_eq!(carried.id, stored.id);
        assert_eq!(carried.decoder, stored.decoder, "{}", carried.id);
    }
    let decoders: BTreeMap<String, _> = declared
        .iter()
        .filter_map(|stream| {
            let decoder = stream
                .decoder
                .as_ref()?
                .compile(stream.largest_message())
                .unwrap();
            Some((stream.id.to_string(), decoder))
        })
        .collect();
    assert_eq!(
        decoders.len(),
        2,
        "the arms decode; the cameras are pictures"
    );
    // A camera's frames read as Kapto's live view and replay read them.
    let cameras: BTreeMap<String, _> = declared
        .iter()
        .filter_map(|stream| Some((stream.id.to_string(), stream.camera_kind()?)))
        .collect();

    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    read_recording(&recorded.path, |channel, message| {
        *counts.entry(channel.topic.clone()).or_default() += 1;
        let into_s = (message.log_time as i64 - recorded.start_utc_ns) as f64 / 1e9;
        match channel.topic.as_str() {
            topic @ ("arm_joints" | "arm_slow") => {
                let nth = u16::from(topic == "arm_slow");
                let decoder = &decoders[topic];
                let mut values = vec![Value::default(); decoder.value_count()];
                decoder.decode(message.data, &mut values).unwrap();
                let joints = joints_at(nth, into_s);
                for (joint, expected) in joints.iter().enumerate() {
                    assert_eq!(
                        values[2 + joint],
                        Value::Float(*expected),
                        "{topic} joint {joint}"
                    );
                }
                assert_eq!(values[9], Value::Float(gripper_at(nth, into_s)));
            }
            "camera" => match frame(&cameras["camera"], message.data).unwrap() {
                Frame::Compressed { data, .. } => {
                    assert_eq!(&data[..2], [0xFF, 0xD8], "a whole JPEG picture");
                }
                Frame::Raw { .. } => panic!("JPEG declared, raw read"),
            },
            "camera_raw" => match frame(&cameras["camera_raw"], message.data).unwrap() {
                Frame::Raw { data, .. } => assert_eq!(data.len(), 32 * 24 * 3, "every rgb8 pixel"),
                Frame::Compressed { .. } => panic!("raw declared, JPEG read"),
            },
            other => panic!("a stream not asked for: {other}"),
        }
        ControlFlow::Continue(())
    })
    .unwrap();
    let expected = [
        ("arm_joints", 1000),
        ("arm_slow", 200),
        ("camera", 20),
        ("camera_raw", 10),
    ];
    assert_eq!(
        counts,
        expected
            .map(|(id, n)| (id.to_owned(), n))
            .into_iter()
            .collect()
    );
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_camera_kapto_would_refuse_is_refused_before_anything_is_written() {
    let folder = scratch("too-large");
    // 4000 x 4000 pixels in rgb8 is 48 MB, over the 32 MiB a message may be.
    let robot = Robot::parse(
        "[streams.cam]\nkind = \"camera\"\nrate_hz = 1\nsize = \"4000x4000\"\nraw = true\n",
    )
    .unwrap();
    let problem = record(&robot, &folder, Duration::from_secs(1)).unwrap_err();
    assert!(problem.contains("max_message_bytes"), "{problem}");
    assert!(!folder.exists(), "nothing written");
}

#[test]
fn a_recording_that_cant_be_written_says_why() {
    let folder = scratch("blocked");
    std::fs::write(&folder, b"a file where the folder would be").unwrap();
    let robot = Robot::parse("[streams.arm]\nkind = \"arm\"\nrate_hz = 10\n").unwrap();
    let problem = record(&robot, &folder, Duration::from_secs(1)).unwrap_err();
    assert!(problem.contains("can't make"), "{problem}");
    let _ = std::fs::remove_file(&folder);
}

#[test]
fn the_command_refuses_a_recording_without_its_length_or_with_flags_it_would_ignore() {
    let folder = scratch("command");
    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_kapto-synthetic"))
            .arg("--record")
            .arg(&folder)
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{args:?} was accepted");
        String::from_utf8(output.stderr).unwrap()
    };
    assert!(run(&[]).contains("--record needs --duration"));
    assert!(run(&["--duration", "1", "--raw"]).contains("--raw needs --camera"));
    assert!(
        run(&["--duration", "1", "--transport", "tcp-connect"]).contains("cannot be used with")
    );
    assert!(
        run(&["--duration", "1", "--robot", "robot.toml", "--streams", "2"])
            .contains("cannot be used with")
    );
    assert!(!folder.exists(), "nothing written");
}

#[test]
fn a_simulations_clock_is_recorded_with_its_role_and_reads_back_as_it_ran() {
    let folder = scratch("clock");
    // Half speed, paused the last second of every 4, reset every 10.
    let robot = Robot::parse(
        "[streams.arm_joints]\nkind = \"arm\"\nrate_hz = 100\n\n\
         [streams.clock]\nkind = \"clock\"\nrate_hz = 100\nspeed = 0.5\n\
         pause_every_s = 4\npause_for_s = 1\nreset_every_s = 10\n",
    )
    .unwrap();
    let recorded = record(&robot, &folder, Duration::from_secs(25)).unwrap();

    // The mapping gives the clock the role, beside the arm's joints.
    let start = read_start(&recorded.path).unwrap();
    let mapping = String::from_utf8(start.attachments["mapping.toml"].clone()).unwrap();
    assert!(
        mapping.contains("\"time.simulated\" = \"clock.time\""),
        "{mapping}"
    );
    assert!(
        mapping.contains("joint_1 = \"arm_joints.joint_positions[0]\""),
        "{mapping}"
    );

    // Its readings, decoded as Kapto decodes them, make the mapping Kapto
    // makes: a segment per reset, the pauses in them.
    let declared = stored_streams(&recorded.path).unwrap();
    let clock = declared
        .iter()
        .find(|stream| stream.id.as_str() == "clock")
        .unwrap();
    let decoder = clock.decoder.as_ref().unwrap().compile(8).unwrap();
    let mut readings = Vec::new();
    let mut values = vec![Value::default()];
    read_recording(&recorded.path, |channel, message| {
        if channel.topic == "clock" {
            decoder.decode(message.data, &mut values).unwrap();
            let Value::Time(simulated_ns) = values[0] else {
                panic!("not a time: {:?}", values[0]);
            };
            readings.push(ClockReading {
                receive_utc_ns: message.log_time as i64,
                simulated_ns,
            });
        }
        ControlFlow::Continue(())
    })
    .unwrap();
    let mapped = SimulatedClock::from_readings(readings, 10);
    assert_eq!(mapped.resets().len(), 2, "reset at 10 s and 20 s");
    assert_eq!(mapped.segments().len(), 3);
    // Within a run of 10 s: paused at 3-4 s and 7-8 s.
    assert_eq!(mapped.segments()[0].pauses().len(), 2);
    // Half speed, less the two paused seconds: 4 simulated seconds a run.
    let run = mapped.segments()[0].simulated_ns();
    assert!((run - 3_995_000_000).abs() <= 5_000_000, "{run}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_ros_2_robots_joint_states_are_recorded_as_cdr_and_decode_as_kapto_decodes_them() {
    let folder = scratch("joint-state");
    let robot = Robot::parse(
        "[streams.arm_joints]\nkind = \"joint_state\"\nrate_hz = 100\n\n\
         [streams.second_arm]\nkind = \"joint_state\"\nrate_hz = 50\n",
    )
    .unwrap();
    let recorded = record(&robot, &folder, Duration::from_secs(2)).unwrap();
    let start = read_start(&recorded.path).unwrap();
    let manifest = carried_manifest(&start.attachments, &recorded.path).unwrap();
    // The type is put together from the `.msg` files the recording carries.
    let declared = carried_streams(&start.attachments, &recorded.path, manifest.as_ref()).unwrap();
    let topics: Vec<_> = declared
        .iter()
        .map(|stream| stream.ros2.as_ref().unwrap().topic.clone())
        .collect();
    assert_eq!(topics, ["/joint_states", "/joint_states_1"]);
    let stored = stored_streams(&recorded.path).unwrap();
    assert_eq!(
        declared[0].decoder, stored[0].decoder,
        "the stored layout is the declared one"
    );
    let mapping = String::from_utf8(start.attachments["mapping.toml"].clone()).unwrap();
    assert!(
        mapping.contains("joint_1 = \"arm_joints.joint_positions[0]\""),
        "{mapping}"
    );

    let decoders: BTreeMap<String, _> = declared
        .iter()
        .map(|stream| {
            let decoder = stream
                .decoder
                .as_ref()
                .unwrap()
                .compile(stream.largest_message())
                .unwrap();
            (stream.id.to_string(), decoder)
        })
        .collect();
    let mut count = 0;
    read_recording(&recorded.path, |channel, message| {
        let decoder = &decoders[&channel.topic];
        let mut values = vec![Value::default(); decoder.value_count()];
        decoder.decode(message.data, &mut values).unwrap();
        let into_s = (message.log_time as i64 - recorded.start_utc_ns) as f64 / 1e9;
        let nth = u16::from(channel.topic == "second_arm");
        for (joint, expected) in joints_at(nth, into_s).iter().enumerate() {
            assert_eq!(
                values[joint],
                Value::Float(*expected),
                "{} joint {joint}",
                channel.topic
            );
        }
        assert_eq!(values[7], Value::Float(gripper_at(nth, into_s)));
        count += 1;
        ControlFlow::Continue(())
    })
    .unwrap();
    assert_eq!(count, 2 * (100 + 50));
    let _ = std::fs::remove_dir_all(&folder);
}
