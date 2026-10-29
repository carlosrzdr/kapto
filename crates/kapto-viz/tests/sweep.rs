// SPDX-License-Identifier: Apache-2.0

//! A package previewed: the sweep's joint positions move the robot through
//! the same forward kinematics as a live robot's samples.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

use std::path::Path;

use kapto_config::{ConfigFile, parse_mapping, parse_streams};
use kapto_core::ClockSample;
use kapto_robot::{JointMap, Kinematics, Transform, load_urdf};
use kapto_viz::LiveRobot;
use kapto_viz::sweep::{PER_JOINT, Sweep};

#[test]
fn the_swept_joints_move_the_robot_as_samples_with_those_positions_would() {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/arm7");
    let robot = load_urdf(&package.join("urdf/arm7.urdf"), &[]).unwrap();
    let kinematics = Kinematics::new(&robot).unwrap();
    let read = |name: &str| ConfigFile {
        contents: std::fs::read_to_string(package.join(name)).unwrap(),
        path: package.join(name),
    };
    let streams = parse_streams(&read("streams.toml")).unwrap();
    let mapping = parse_mapping(&read("mapping.toml")).unwrap();
    let map = JointMap::new(&robot, &kinematics, &streams, &mapping, Path::new("m")).unwrap();
    let mut sweep = Sweep::new(&robot, &kinematics);
    let mut live = LiveRobot::new(
        &robot,
        Kinematics::new(&robot).unwrap(),
        &map,
        streams.len(),
        ClockSample::now(),
    );
    live.advance();
    let at_rest = live.poses().to_vec();

    // A third of the way through the second joint: at its lower limit.
    let (moving, values) = sweep.at(PER_JOINT.mul_f64(1.0 + 1.0 / 3.0));
    assert_eq!(moving, Some(kinematics.joint_names()[1].as_str()));
    let values = values.to_vec();
    live.set(&values, 7);
    assert_eq!(live.advance(), Some(7), "moved, as of when it was set");
    let mut expected = vec![Transform::IDENTITY; robot.links.len()];
    kinematics
        .poses(&values, &[], &Transform::IDENTITY, &mut expected)
        .unwrap();
    assert_eq!(live.poses(), expected.as_slice());
    assert_ne!(live.poses(), at_rest.as_slice(), "the robot moved");
    // Nothing set since: nothing to work out again.
    assert_eq!(live.advance(), None);
}
