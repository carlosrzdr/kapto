// SPDX-License-Identifier: Apache-2.0

//! A package previewed: its joints swept one by one, in place of the live
//! tap, so the robot can be checked by eye before it sends anything.
//!
//! Each moving joint in turn, in the order [`Kinematics::joint_names`]
//! gives, goes from rest through its lower limit to its upper and back
//! within [`PER_JOINT`], then the next, round and round. A continuous joint
//! turns once; a joint without limits, or whose limits give it no range (a
//! URDF's `<limit>` without `lower` and `upper` is 0 to 0), sweeps a quarter
//! turn, or a tenth of a metre, either way, so its axis can still be seen. Rest is 0, or the limit nearest it if 0 is outside
//! them. The positions are a function of the time since the sweep began,
//! so whoever asks at the same moment is told the same.

use std::f64::consts::{FRAC_PI_4, TAU};
use std::time::Duration;

use kapto_robot::{JointKind, Kinematics, RobotModel};

/// How long each joint takes to go through its range and back.
pub const PER_JOINT: Duration = Duration::from_secs(4);

/// How far a revolute joint without limits sweeps either way, in radians.
const UNLIMITED_TURN: f64 = FRAC_PI_4;

/// How far a prismatic joint without limits sweeps either way, in metres.
const UNLIMITED_SLIDE: f64 = 0.1;

/// The robot's joints, swept one by one.
#[derive(Debug)]
pub struct Sweep {
    joints: Vec<Swept>,
    values: Vec<f64>,
}

/// How one joint moves.
#[derive(Debug)]
struct Swept {
    name: String,
    rest: f64,
    path: Path,
}

#[derive(Debug, Clone, Copy)]
enum Path {
    /// From rest to `low`, to `high`, and back to rest.
    Between { low: f64, high: f64 },
    /// Once round, from rest.
    Turn,
}

impl Sweep {
    /// Every joint `kinematics` moves, as `robot` declares it.
    #[must_use]
    pub fn new(robot: &RobotModel, kinematics: &Kinematics) -> Self {
        let joints: Vec<Swept> = kinematics
            .joint_names()
            .iter()
            .map(|name| {
                let declared = robot.joints.iter().find(|joint| &joint.name == name);
                let kind = declared.map_or(JointKind::Revolute, |joint| joint.kind);
                let (lower, upper) = declared
                    .and_then(|joint| joint.limits.as_ref())
                    .map_or((f64::NEG_INFINITY, f64::INFINITY), |limits| {
                        (limits.lower, limits.upper)
                    });
                let reach = if kind == JointKind::Prismatic {
                    UNLIMITED_SLIDE
                } else {
                    UNLIMITED_TURN
                };
                // No range is no limits, for the preview: a joint that
                // can't move shows nothing of its axis.
                let limited = lower.is_finite() && upper.is_finite() && lower < upper;
                let (low, high) = if limited {
                    (lower, upper)
                } else {
                    (-reach, reach)
                };
                let rest = 0.0_f64.clamp(low.min(high), high.max(low));
                let path = if kind == JointKind::Continuous {
                    Path::Turn
                } else {
                    Path::Between { low, high }
                };
                Swept {
                    name: name.clone(),
                    rest,
                    path,
                }
            })
            .collect();
        let values = joints.iter().map(|joint| joint.rest).collect();
        Self { joints, values }
    }

    /// Every joint's position `elapsed` into the sweep, in
    /// [`Kinematics::joint_names`] order, and the name of the joint
    /// moving then; `None` for a robot with no moving joint.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a robot's joints, and a whole count of them in a round, are few"
    )]
    pub fn at(&mut self, elapsed: Duration) -> (Option<&str>, &[f64]) {
        if self.joints.is_empty() {
            return (None, &self.values);
        }
        let per_joint = PER_JOINT.as_secs_f64();
        let round = per_joint * self.joints.len() as f64;
        let into = elapsed.as_secs_f64() % round;
        // Within the joints, as `into` is less than a round.
        let moving = ((into / per_joint) as usize).min(self.joints.len() - 1);
        let phase = (into - moving as f64 * per_joint) / per_joint;
        for (place, joint) in self.joints.iter().enumerate() {
            self.values[place] = if place == moving {
                joint.position(phase)
            } else {
                joint.rest
            };
        }
        (Some(self.joints[moving].name.as_str()), &self.values)
    }
}

impl Swept {
    /// Where it is `phase` (0 to 1) through its sweep.
    fn position(&self, phase: f64) -> f64 {
        match self.path {
            Path::Turn => self.rest + TAU * phase,
            // A third of the time each: to the lower limit, across to the
            // upper, and back to rest.
            Path::Between { low, high } => {
                let leg = (phase * 3.0).min(3.0);
                let between = |from: f64, to: f64, along: f64| from + (to - from) * along;
                if leg < 1.0 {
                    between(self.rest, low, leg)
                } else if leg < 2.0 {
                    between(low, high, leg - 1.0)
                } else {
                    between(high, self.rest, leg - 2.0)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path as FilePath;

    use kapto_robot::parse_urdf;

    use super::*;

    /// A revolute joint with limits, one whose limits give it no range, a
    /// continuous one, a prismatic one with limits that leave out 0, one
    /// with no range, and a fixed one, which doesn't move.
    const URDF: &str = r#"<robot name="test">
        <link name="base"/><link name="a"/><link name="b"/><link name="c"/>
        <link name="d"/><link name="e"/><link name="f"/>
        <joint name="shoulder" type="revolute"><parent link="base"/><child link="a"/>
          <axis xyz="0 0 1"/><limit lower="-1" upper="2" effort="1" velocity="1"/></joint>
        <joint name="free_turn" type="revolute"><parent link="a"/><child link="b"/>
          <axis xyz="0 0 1"/><limit effort="1" velocity="1"/></joint>
        <joint name="wheel" type="continuous"><parent link="b"/><child link="c"/>
          <axis xyz="0 0 1"/></joint>
        <joint name="lift" type="prismatic"><parent link="c"/><child link="d"/>
          <axis xyz="0 0 1"/><limit lower="0.2" upper="0.5" effort="1" velocity="1"/></joint>
        <joint name="slide" type="prismatic"><parent link="d"/><child link="e"/>
          <axis xyz="1 0 0"/><limit effort="1" velocity="1"/></joint>
        <joint name="mount" type="fixed"><parent link="e"/><child link="f"/></joint>
      </robot>"#;

    fn sweep() -> Sweep {
        let robot = parse_urdf(URDF, FilePath::new("test.urdf"), &[]).unwrap();
        let kinematics = Kinematics::new(&robot).unwrap();
        Sweep::new(&robot, &kinematics)
    }

    /// `joint`'s position `phase` through its turn, the others at rest.
    fn at(sweep: &mut Sweep, joint: u32, phase: f64) -> (String, Vec<f64>) {
        let elapsed = PER_JOINT.mul_f64(f64::from(joint) + phase);
        let (moving, values) = sweep.at(elapsed);
        (moving.unwrap().to_owned(), values.to_vec())
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn each_moving_joint_in_turn_goes_through_its_limits_and_back_the_others_at_rest() {
        let mut sweep = sweep();
        // The fixed joint isn't swept; the others in the order declared.
        let order: Vec<String> = (0..5).map(|joint| at(&mut sweep, joint, 0.5).0).collect();
        assert_eq!(order, ["shoulder", "free_turn", "wheel", "lift", "slide"]);
        // The shoulder: rest, its lower limit a third in, its upper two
        // thirds in, rest at the end; nothing else moves meanwhile.
        for (phase, expected) in [(0.0, 0.0), (1.0 / 3.0, -1.0), (2.0 / 3.0, 2.0)] {
            let (name, values) = at(&mut sweep, 0, phase);
            assert_eq!(name, "shoulder");
            assert!(close(values[0], expected), "{phase}: {values:?}");
            let others = values[1..].iter().zip([0.0, 0.0, 0.2, 0.0]);
            assert!(
                others.into_iter().all(|(v, rest)| close(*v, rest)),
                "{values:?}"
            );
        }
        // Back at rest as the next joint starts.
        assert!(close(at(&mut sweep, 1, 0.0).1[0], 0.0));
    }

    #[test]
    fn a_joint_with_no_range_sweeps_a_quarter_turn_or_a_tenth_of_a_metre_and_a_continuous_one_turns_once()
     {
        let mut sweep = sweep();
        assert!(close(at(&mut sweep, 1, 1.0 / 3.0).1[1], -UNLIMITED_TURN));
        assert!(close(at(&mut sweep, 1, 2.0 / 3.0).1[1], UNLIMITED_TURN));
        assert!(close(at(&mut sweep, 2, 0.5).1[2], std::f64::consts::PI));
        assert!(close(at(&mut sweep, 4, 1.0 / 3.0).1[4], -0.1));
        assert!(close(at(&mut sweep, 4, 2.0 / 3.0).1[4], 0.1));
    }

    #[test]
    fn rest_outside_the_limits_is_the_nearest_limit_and_the_sweep_stays_within_them() {
        let mut sweep = sweep();
        for step in 0..=100 {
            let (_, values) = at(&mut sweep, 3, f64::from(step) / 101.0);
            assert!((0.2..=0.5).contains(&values[3]), "{values:?}");
        }
        assert!(
            close(at(&mut sweep, 0, 0.5).1[3], 0.2),
            "at rest, its lower limit"
        );
    }

    #[test]
    fn the_sweep_goes_round_and_round_and_a_robot_without_moving_joints_has_none_moving() {
        let mut sweep = sweep();
        let once = at(&mut sweep, 1, 0.25);
        assert_eq!(at(&mut sweep, 6, 0.25), once, "a round is five joints");
        let robot = parse_urdf(
            r#"<robot name="still"><link name="base"/></robot>"#,
            FilePath::new("still.urdf"),
            &[],
        )
        .unwrap();
        let kinematics = Kinematics::new(&robot).unwrap();
        let mut still = Sweep::new(&robot, &kinematics);
        assert_eq!(still.at(Duration::from_secs(3)), (None, &[][..]));
    }
}
