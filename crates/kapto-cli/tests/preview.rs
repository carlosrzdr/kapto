// SPDX-License-Identifier: Apache-2.0

//! `kapto package preview`: a package shown with its joints swept, nothing
//! received or recorded, nothing left behind.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

mod common;

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::{free_tcp_ports, http, root};
use kapto_testkit::scratch;
use serde_json::Value;

/// `kapto package preview <package>` from `packages`, on free ports;
/// answers with it and its API's port once it answers.
fn preview(packages: &std::path::Path, package: &str) -> (Child, String) {
    let [port, stream] = free_tcp_ports::<2>();
    let child = Command::new(env!("CARGO_BIN_EXE_kapto"))
        .args(["package", "preview", package])
        .arg("--packages-dir")
        .arg(packages)
        .args(["--port", &port, "--viewer-stream-port", &stream])
        .env_clear()
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while std::net::TcpStream::connect(format!("127.0.0.1:{port}")).is_err() {
        assert!(Instant::now() < deadline, "the preview didn't start");
        std::thread::sleep(Duration::from_millis(50));
    }
    (child, port)
}

/// Stops `child` as Ctrl-C does: whether it succeeded, and what it said.
fn stopped(child: Child) -> (bool, String) {
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn status(port: &str) -> Value {
    let (code, body) = http(port, "GET", "/api/status", "");
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

#[test]
fn a_package_is_previewed_its_joints_swept_in_turn_and_nothing_can_be_recorded() {
    let (child, port) = preview(&root().join("packages"), "arm7");
    let first = status(&port);
    assert_eq!(first["preview"]["package"], "arm7", "{first}");
    assert_eq!(first["capture"]["streams"], Value::Array(Vec::new()));
    // A joint moving, then the next: each takes a few seconds.
    let moving = |status: &Value| status["preview"]["moving"].as_str().unwrap().to_owned();
    let began = moving(&first);
    let deadline = Instant::now() + Duration::from_secs(15);
    while moving(&status(&port)) == began {
        assert!(Instant::now() < deadline, "only {began} moved");
        std::thread::sleep(Duration::from_millis(200));
    }
    // An order to capture is refused, saying it is a preview.
    let (code, body) = http(&port, "POST", "/api/episodes/start", "{}");
    assert!(code >= 400, "{code}: {body}");
    assert!(body.contains("server.preview_only"), "{body}");
    let (succeeded, said) = stopped(child);
    assert!(succeeded, "{said}");
    assert!(said.contains("Previewing arm7"), "{said}");
}

#[test]
fn a_package_that_cant_be_loaded_is_shown_with_its_report_and_fails_once_stopped() {
    let packages = scratch("preview-broken");
    let broken = packages.join("broken");
    std::fs::create_dir_all(broken.join("urdf")).unwrap();
    for file in ["package.toml", "streams.toml", "mapping.toml"] {
        std::fs::copy(root().join("packages/arm7").join(file), broken.join(file)).unwrap();
    }
    std::fs::write(
        broken.join("urdf/arm7.urdf"),
        "<robot name=\"arm\"><link></robot>",
    )
    .unwrap();
    let (child, port) = preview(&packages, broken.to_str().unwrap());
    let (code, body) = http(&port, "GET", "/api/robot", "");
    assert_eq!(code, 200, "{body}");
    let robot: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(robot["errors"][0]["code"], "robot.urdf_invalid", "{robot}");
    let (succeeded, said) = stopped(child);
    assert!(!succeeded, "{said}");
    assert!(said.contains("can't be previewed"), "{said}");
}

#[test]
fn a_robot_sending_ros_2_topics_is_previewed_by_a_kapto_without_ros_2() {
    // Nothing is received, so a stream this build couldn't receive is
    // no reason not to show the robot.
    let packages = scratch("preview-urdf-only");
    let description = packages.join("arm_description/urdf");
    std::fs::create_dir_all(&description).unwrap();
    std::fs::copy(
        root().join("packages/arm7/urdf/arm7.urdf"),
        description.join("arm.urdf"),
    )
    .unwrap();
    let (child, port) = preview(&packages, "arm_description");
    let (_, body) = http(&port, "GET", "/api/robot", "");
    let robot: Value = serde_json::from_str(&body).unwrap();
    assert!(
        robot["errors"].as_array().is_none_or(Vec::is_empty),
        "{robot}"
    );
    assert!(status(&port)["preview"]["moving"].is_string());
    let (succeeded, said) = stopped(child);
    assert!(succeeded, "{said}");
}
