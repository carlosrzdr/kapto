// SPDX-License-Identifier: Apache-2.0

//! A robot Kapto has never seen, end to end: a vendor's URDF imported as a
//! package, its stream declared and its joints mapped, linted, served,
//! moved live by a robot sending over UDP, and an episode recorded.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

mod common;

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::serve::Serve;
use common::{free_udp_port, root};
use kapto_synthetic::{Config, Transport, run_until};
use kapto_testkit::scratch;
use serde_json::Value;

fn kapto(args: &[&std::ffi::OsStr]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kapto"))
        .args(args)
        .env_clear()
        .output()
        .unwrap()
}

fn json(serve: &Serve, path: &str) -> Value {
    let (code, body) = serve.http("GET", path, None);
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

/// The Franka arm's URDF as its vendor publishes it, meshes elsewhere,
/// imported as the package `panda` in `folder`, its stream declared as the
/// synthetic robot sends it on a free UDP port and its seven joints mapped
/// to the robot's seven joint positions, and linted: its folder and port.
fn panda_package(folder: &std::path::Path) -> (std::path::PathBuf, String) {
    let packages = folder.join("packages");
    // The Franka arm's URDF as its vendor publishes it, meshes elsewhere.
    let urdf = root().join("testdata/robots/panda/panda.urdf");
    let imported = kapto(&[
        "package".as_ref(),
        "import".as_ref(),
        urdf.as_os_str(),
        "--id".as_ref(),
        "panda".as_ref(),
        "--packages-dir".as_ref(),
        packages.as_os_str(),
    ]);
    let said =
        String::from_utf8(imported.stdout).unwrap() + &String::from_utf8(imported.stderr).unwrap();
    assert!(imported.status.success(), "{said}");
    assert!(
        said.contains("robot.mesh_unreadable"),
        "the meshes it lacks named: {said}"
    );

    // What the robot sends: the synthetic robot's joint states over UDP,
    // declared as the sample arm declares them, its seven joint positions
    // driving the Franka's seven joints.
    let package = packages.join("panda");
    let port = free_udp_port();
    let streams = std::fs::read_to_string(root().join("packages/arm7/streams.toml"))
        .unwrap()
        .replace("127.0.0.1:9000", &format!("127.0.0.1:{port}"));
    std::fs::write(package.join("streams.toml"), streams).unwrap();
    let mut mapping = String::from("[joints]\n");
    for i in 0..7 {
        let joint = i + 1;
        writeln!(
            mapping,
            "panda_joint{joint} = \"arm_joints.joint_positions[{i}]\""
        )
        .unwrap();
    }
    std::fs::write(package.join("mapping.toml"), mapping).unwrap();
    let linted = kapto(&["package".as_ref(), "lint".as_ref(), package.as_os_str()]);
    let report = String::from_utf8(linted.stdout).unwrap();
    assert!(linted.status.success(), "{report}");
    assert!(report.contains(": 0 errors"), "{report}");

    (package, port)
}

#[test]
fn a_vendors_urdf_imported_and_mapped_is_served_moved_over_udp_and_recorded() {
    let folder = scratch("third-party-robot");
    let (package, port) = panda_package(&folder);
    let serve = Serve::start_given(
        &folder,
        &["--package".as_ref(), package.as_os_str()],
        &[],
        &[],
    );
    serve.wait_for("Kapto is running: ", 1);
    let robot = json(&serve, "/api/robot");
    assert_eq!(robot["name"], "panda", "{robot}");
    assert!(
        robot["errors"].as_array().is_none_or(Vec::is_empty),
        "{robot}"
    );

    // The robot sends; the live view gets its joints, and an episode is
    // recorded with every stream's messages.
    let stop = Arc::new(AtomicBool::new(false));
    let sending = std::thread::spawn({
        let stop = Arc::clone(&stop);
        let target: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
        move || {
            let config = Config {
                target,
                streams: 1,
                rate_hz: 500,
                duration: None,
                spin: Duration::from_micros(100),
                transport: Transport::Udp,
                wait_for_subscribers: None,
                camera: None,
                raw_camera: false,
            };
            run_until(&config, &stop, |_, _| {}).unwrap()
        }
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let live = loop {
        let status = json(&serve, "/api/status");
        if let Some(values) = status["capture"]["values"]
            .as_array()
            .and_then(|values| values.iter().find(|each| each["stream"] == "arm_joints"))
        {
            break values.clone();
        }
        assert!(Instant::now() < deadline, "no live values: {status}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        live["values"]
            .as_array()
            .is_some_and(|values| values.len() > 7),
        "{live}"
    );
    let (code, body) = serve.http("POST", "/api/episodes/start", Some("{}"));
    assert_eq!(code, 201, "{body}");
    std::thread::sleep(Duration::from_secs(2));
    let (code, body) = serve.http("POST", "/api/episodes/stop", Some("{}"));
    assert_eq!(code, 200, "{body}");
    stop.store(true, Ordering::Relaxed);
    let (sent, _) = sending.join().unwrap();
    assert_eq!(sent.send_errors, 0);

    let episodes = json(&serve, "/api/episodes");
    let recorded = episodes.as_array().unwrap();
    assert_eq!(recorded.len(), 1, "{episodes}");
    let episode = &recorded[0];
    assert_eq!(episode["package"]["id"], "panda", "{episode}");
    let written = episode["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|stream| stream["stream"] == "arm_joints")
        .map(|stream| stream["written"].as_u64().unwrap())
        .unwrap();
    assert!(written > 500, "two seconds at 500 Hz: {episode}");
}
