// SPDX-License-Identifier: Apache-2.0

//! The robot an episode is recorded from: described by the command's
//! flags, or by a robot file, which is refused with what's wrong.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

use std::time::Duration;

use kapto_synthetic::robot::{Kind, Robot};

#[test]
fn a_robot_of_the_flags_is_the_sample_arms_streams_at_one_rate() {
    let config = kapto_synthetic::Config {
        target: "127.0.0.1:9000".parse().unwrap(),
        streams: 2,
        rate_hz: 2000,
        duration: None,
        spin: Duration::ZERO,
        transport: kapto_synthetic::Transport::Udp,
        wait_for_subscribers: None,
        camera: None,
        raw_camera: false,
    };
    let robot = Robot::of(&config);
    let ids: Vec<&str> = robot
        .streams
        .iter()
        .map(|stream| stream.id.as_str())
        .collect();
    assert_eq!(ids, ["arm_joints", "arm_joints_1"]);
    assert!(
        robot
            .streams
            .iter()
            .all(|stream| stream.rate_hz == 2000 && stream.kind == Kind::Arm)
    );
}

#[test]
fn a_wrong_robot_file_is_refused_saying_what_is_wrong() {
    for (file, said) in [
        ("", "[streams.<name>]"),
        ("[streams.arm]\nkind = \"arm\"\n", "needs `rate_hz`"),
        (
            "[streams.arm]\nkind = \"leg\"\nrate_hz = 100\n",
            "\"arm\" or \"camera\"",
        ),
        (
            "[streams.arm]\nkind = \"arm\"\nrate_hz = 0\n",
            "from 1 to 1000000",
        ),
        (
            "[streams.cam]\nkind = \"camera\"\nrate_hz = 30\n",
            "needs `size`",
        ),
        (
            "[streams.cam]\nkind = \"camera\"\nrate_hz = 30\nsize = \"640\"\n",
            "WIDTHxHEIGHT",
        ),
        (
            "[streams.arm]\nkind = \"arm\"\nrate_hz = 100\nrate = 3\n",
            "`streams.arm.rate` isn't a key",
        ),
        (
            "[streams.Arm]\nkind = \"arm\"\nrate_hz = 100\n",
            "isn't a stream name",
        ),
    ] {
        let problem = Robot::parse(file).unwrap_err();
        assert!(problem.contains(said), "{file:?}: {problem}");
    }
}

#[test]
fn the_sample_robot_file_is_one_kapto_synthetic_records() {
    let file = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("robots/arm_and_camera.toml"),
    )
    .unwrap();
    let robot = Robot::parse(&file).unwrap();
    assert_eq!(robot.streams.len(), 3);
}
