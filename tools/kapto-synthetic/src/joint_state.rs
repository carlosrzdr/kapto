// SPDX-License-Identifier: Apache-2.0

//! The sample arm as a ROS 2 robot publishes it: a
//! `sensor_msgs/msg/JointState` in CDR, little-endian, as ROS 2 serialises
//! one, so a recording holds a ROS 2 robot's messages without ROS 2 being
//! installed. Its joints are named as the sample arm's URDF names them,
//! the gripper's opening last, as `packages/arm7_ros2` maps them.

use crate::payload::JOINTS;

/// The arm's joints, as its URDF names them, and its gripper.
pub const JOINT_NAMES: [&str; JOINTS + 1] = [
    "joint_1", "joint_2", "joint_3", "joint_4", "joint_5", "joint_6", "joint_7", "gripper",
];

/// CDR, little-endian: the 4 bytes before every serialised ROS 2 message.
const ENCAPSULATION: [u8; 4] = [0x00, 0x01, 0x00, 0x00];

/// One `JointState`'s contents.
#[derive(Clone, Copy, Debug)]
pub struct JointState<'a> {
    /// The header's stamp: whole seconds and the nanoseconds past them.
    pub stamp: (i32, u32),
    /// The header's frame.
    pub frame_id: &'a str,
    /// Each joint's name.
    pub name: &'a [&'a str],
    /// Each joint's position.
    pub position: &'a [f64],
    /// Each joint's velocity; none for a robot that doesn't send them.
    pub velocity: &'a [f64],
    /// Each joint's effort; none for a robot that doesn't send them.
    pub effort: &'a [f64],
}

impl JointState<'_> {
    /// The message in CDR into `out`, cleared first: each value aligned to
    /// its size from the end of the encapsulation, padding zero.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.clear();
        out.extend_from_slice(&ENCAPSULATION);
        let mut cdr = Cdr { out };
        cdr.i32(self.stamp.0);
        cdr.u32(self.stamp.1);
        cdr.string(self.frame_id);
        cdr.u32(u32::try_from(self.name.len()).unwrap_or(u32::MAX));
        for name in self.name {
            cdr.string(name);
        }
        for values in [self.position, self.velocity, self.effort] {
            cdr.u32(u32::try_from(values.len()).unwrap_or(u32::MAX));
            if !values.is_empty() {
                cdr.align(8);
            }
            for value in values {
                cdr.out.extend_from_slice(&value.to_le_bytes());
            }
        }
    }
}

/// A CDR body being written after its encapsulation.
struct Cdr<'a> {
    out: &'a mut Vec<u8>,
}

impl Cdr<'_> {
    /// Pads with zeros to a multiple of `size` from the body's start.
    fn align(&mut self, size: usize) {
        let body = self.out.len() - ENCAPSULATION.len();
        let padding = (size - body % size) % size;
        self.out.resize(self.out.len() + padding, 0);
    }

    fn u32(&mut self, value: u32) {
        self.align(4);
        self.out.extend_from_slice(&value.to_le_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.align(4);
        self.out.extend_from_slice(&value.to_le_bytes());
    }

    /// Its length with the terminating zero, then its bytes and the zero.
    fn string(&mut self, value: &str) {
        self.u32(u32::try_from(value.len() + 1).unwrap_or(u32::MAX));
        self.out.extend_from_slice(value.as_bytes());
        self.out.push(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `JointState` ROS 2 itself serialised (`rclpy`, Jazzy), from
    /// `testdata/cdr/reference.json`: its bytes and the bytes that are
    /// padding, which CDR leaves undefined and ROS 2 leaves unwritten.
    fn reference() -> (Vec<u8>, Vec<std::ops::Range<usize>>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/cdr/reference.json");
        let text = std::fs::read_to_string(path).unwrap();
        let start = text.find("\"joint_state\"").unwrap();
        let cdr_at = start + text[start..].find("\"cdr\": \"").unwrap() + 8;
        let hex = &text[cdr_at..cdr_at + text[cdr_at..].find('"').unwrap()];
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        // After `frame_id` ("base_link" and its zero end at body byte 22),
        // and before the position array's doubles (body bytes 68 to 72),
        // counted from the encapsulation's end.
        (bytes, vec![4 + 22..4 + 24, 4 + 68..4 + 72])
    }

    #[test]
    fn a_joint_state_is_the_bytes_ros_2_serialises_but_its_padding() {
        let (expected, padding) = reference();
        let mut encoded = Vec::new();
        JointState {
            stamp: (1_773_066_812, 500),
            frame_id: "base_link",
            name: &["joint_1", "joint_2", "gripper"],
            position: &[0.5, -1.25, 0.04],
            velocity: &[],
            effort: &[1.5, 2.0, 0.25],
        }
        .encode(&mut encoded);
        assert_eq!(
            encoded.len(),
            4 + 128,
            "the message, without what ROS 2 leaves after it"
        );
        for (at, (ours, theirs)) in encoded.iter().zip(&expected).enumerate() {
            if padding.iter().any(|range| range.contains(&at)) {
                assert_eq!(*ours, 0, "padding at {at} is zero");
            } else {
                assert_eq!(ours, theirs, "byte {at}");
            }
        }
    }
}
