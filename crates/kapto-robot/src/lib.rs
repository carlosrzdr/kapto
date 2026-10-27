// SPDX-License-Identifier: Apache-2.0

//! Robot packages: URDF and mesh loading, field-to-joint mapping, the package linter and forward kinematics.
//!
//! A robot is loaded into a [`RobotModel`], Kapto's own description of its
//! links, joints and shapes; nothing else in Kapto depends on the file
//! format it came from.

pub mod import;
pub mod kinematics;
pub mod layout;
pub mod lint;
pub mod mapping;
pub mod mesh;
pub mod model;
pub mod package;
pub mod reach;
pub mod transform;
pub mod urdf;
pub mod xacro;

pub use import::{Imported, import_package, package_id, receive_joint_states, source_hash};
pub use kinematics::Kinematics;
pub use layout::{Declared, DeclaredStream, Missing, made_layout, missing};
pub use lint::{Finding, LintReport, RULES, Rule, Severity, lint};
pub use mapping::{JointMap, MappedJoint, ValueSource, role_source};
pub use mesh::{Mesh, MeshFile, load_mesh};
pub use model::{
    Geometry, Joint, JointKind, Limits, Link, Material, Mimic, Pose, Resource, RobotModel, Shape,
};
pub use package::{
    Listed, MESH_EXTENSIONS, Package, PackageFile, content_hash, discover, is_mesh_or_texture,
    list_packages, load_package,
};
pub use reach::{Bounds, Reach, reach};
pub use transform::Transform;
pub use urdf::{load_urdf, parse_urdf};
pub use xacro::expand_xacro;
