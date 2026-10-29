// SPDX-License-Identifier: Apache-2.0

//! `kapto serve`: the capture process and the viewer bridge started, kept
//! running and stopped by one command.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::root;
use common::serve::{Serve, arm7_package, streams};
use kapto_capture::control::{Request, Response};
use kapto_store::db::DATABASE_FILE;
use kapto_store::{Episode, JobState, Writer};
use kapto_testkit::scratch;

fn signal(signal: &str, pid: u32) {
    assert!(
        Command::new("kill")
            .args([signal, &pid.to_string()])
            .status()
            .unwrap()
            .success()
    );
}

fn alive(pid: u32) -> bool {
    // Ended but not yet reaped by whoever took it over from serve: gone.
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        return stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z'));
    }
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .success()
}

#[test]
fn serve_runs_capture_the_bridge_and_the_worker_and_stops_them_on_sigterm() {
    let folder = scratch("lifecycle");
    let mut serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);
    let (capture, bridge, worker) = (
        serve.child_pid("capture", 1),
        serve.child_pid("viz-bridge", 1),
        serve.child_pid("worker", 1),
    );

    let mut control = serve.control();
    assert!(matches!(
        control
            .ask(&Request::Start {
                duration_s: None,
                profile: None,
                task: None,
                waive: Vec::new(),
                run: std::collections::BTreeMap::default(),
            })
            .unwrap(),
        Response::Started { .. }
    ));
    let Response::Stopped { episode, .. } = control.ask(&Request::Stop).unwrap() else {
        panic!("not stopped");
    };
    // Once finalised, the worker checks it against its manifest.
    serve.wait_for(&format!("[worker] verify {episode}: done"), 1);
    // Its streams aren't in a package, so it carries the mapping serve was
    // given, for the checks to know the joints.
    let folder_of_episode = folder.join("data").join(&episode);
    let recording = folder_of_episode.join(Episode::read(&folder_of_episode).unwrap().recording);
    let bytes = std::fs::read(recording).unwrap();
    let summary = mcap::Summary::read(&bytes).unwrap().unwrap();
    assert!(
        summary
            .attachment_indexes
            .iter()
            .any(|index| index.name == "mapping.toml")
    );

    signal("-TERM", serve.pid());
    let status = serve.child.take().unwrap().wait().unwrap();
    assert!(status.success());
    for child in ["capture", "viz-bridge", "worker"] {
        serve.wait_for(&format!("[serve] {child} stopped"), 1);
    }
    assert!(!alive(capture) && !alive(bridge) && !alive(worker));
}

#[test]
fn the_api_reports_status_and_starts_and_stops_episodes_while_serve_runs() {
    let folder = scratch("api");
    let serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);

    let (code, body) = serve.http("GET", "/api/version", None);
    assert_eq!(code, 200);
    assert!(body.contains("\"api\":1"), "{body}");
    let (code, body) = serve.http("GET", "/api/status", None);
    assert_eq!(code, 200);
    assert!(body.contains("\"episode\":null"), "{body}");
    assert!(body.contains("\"stream\":\"arm_joints\""), "{body}");

    let (code, body) = serve.http("POST", "/api/episodes/start", Some("{}"));
    assert_eq!(code, 201, "{body}");
    let (code, body) = serve.http("POST", "/api/episodes/stop", Some("{}"));
    assert_eq!(code, 200, "{body}");
    let (code, body) = serve.http("POST", "/api/episodes/stop", Some("{}"));
    assert_eq!(code, 409, "{body}");
    assert!(body.contains("capture.not_recording"), "{body}");
    let (code, body) = serve.http("GET", "/api/episodes", None);
    assert_eq!(code, 200);
    assert_eq!(body.matches("\"id\":").count(), 1, "{body}");
}

#[test]
fn the_api_describes_the_robot_its_joints_and_streams_as_serve_loaded_them() {
    let folder = scratch("robot");
    let serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);

    let (code, body) = serve.http("GET", "/api/robot", None);
    assert_eq!(code, 200, "{body}");
    let robot: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(robot["name"], "arm7");
    assert_eq!(robot["links"], 11);
    let joints = robot["joints"].as_array().unwrap();
    assert_eq!(joints.len(), 10);
    let first = joints
        .iter()
        .find(|joint| joint["name"] == "joint_1")
        .unwrap();
    assert_eq!(first["kind"], "revolute");
    assert_eq!(first["position_from"], "arm_joints.joint_positions[0]");
    assert!(first["lower"].as_f64().unwrap() < first["upper"].as_f64().unwrap());
    let mirror = joints
        .iter()
        .find(|joint| joint["name"] == "gripper_mirror")
        .unwrap();
    assert_eq!(mirror["mimics"], "gripper");
    assert_eq!(mirror["position_from"], serde_json::Value::Null);

    let stream = &robot["streams"][0];
    assert_eq!(stream["name"], "arm_joints");
    assert!(
        stream["input"]
            .as_str()
            .unwrap()
            .starts_with("udp 127.0.0.1:"),
        "{stream}"
    );
    assert_eq!(stream["decoder"], "struct");
    assert_eq!(stream["sequence"], true);
    let positions = stream["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["name"] == "joint_positions")
        .unwrap();
    assert_eq!(positions["count"], 7);
    assert_eq!(positions["unit"], "rad");
    assert_eq!(robot["warnings"], serde_json::json!([]));

    let roles = robot["roles"].as_array().unwrap();
    assert_eq!(
        roles[0],
        serde_json::json!({ "role": "gripper.opening", "field": "arm_joints.gripper" })
    );
    assert!(roles.contains(&serde_json::json!({
        "role": "joints.joint_1.position",
        "field": "arm_joints.joint_positions[0]"
    })));

    // Not in a package, so arranged by the layout made from its files.
    let layout = &robot["layout"];
    assert_eq!(layout["source"], "made");
    assert_eq!(layout["columns"][0]["panels"][0]["kind"], "robot");
    let side = layout["columns"][1]["panels"].as_array().unwrap();
    assert_eq!(side[0]["fields"][0], "role:joints.joint_1.position");
    assert_eq!(side.last().unwrap()["fields"][0], "role:gripper.opening");
    assert!(
        side.iter()
            .all(|panel| panel["missing"] == serde_json::json!([]))
    );
}

/// The sample arm as a package of its own in `folder`, with `layout` as its
/// `layout.toml`, served: its files are what serve is given.
fn serve_package(folder: &std::path::Path, layout: &str) -> Serve {
    let arm7 = root().join("packages/arm7");
    let streams = streams(folder);
    for file in ["mapping.toml", "urdf/arm7.urdf"] {
        let to = folder.join(file);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(arm7.join(file), to).unwrap();
    }
    std::fs::write(
        folder.join("package.toml"),
        "id = \"arm7\"\nversion = \"0.1.0\"\nurdf = \"urdf/arm7.urdf\"\n",
    )
    .unwrap();
    std::fs::write(folder.join("layout.toml"), layout).unwrap();
    Serve::start_robot(
        folder,
        &folder.join("urdf/arm7.urdf"),
        &streams,
        &folder.join("mapping.toml"),
        &[],
    )
}

fn robot_of(serve: &Serve) -> serde_json::Value {
    serve.wait_for("Kapto is running: ", 1);
    let (code, body) = serve.http("GET", "/api/robot", None);
    assert_eq!(code, 200, "{body}");
    serde_json::from_str(&body).unwrap()
}

#[test]
fn the_live_view_is_arranged_by_the_packages_own_layout_saying_what_it_lacks() {
    let folder = scratch("own-layout");
    let serve = serve_package(
        &folder,
        "[[columns]]\nwidth = 2\npanels = [\n  { kind = \"camera\", stream = \"wrist_camera\" },\n  \
         { kind = \"plot\", fields = [\"role:gripper.opening\"], height = 2 },\n]\n",
    );
    let robot = robot_of(&serve);
    assert_eq!(robot["package"], "arm7");
    let layout = &robot["layout"];
    assert_eq!(layout["source"], "package");
    let panels = layout["columns"][0]["panels"].as_array().unwrap();
    assert_eq!(layout["columns"][0]["width"], 2);
    assert_eq!(panels[0]["stream"], "wrist_camera");
    assert_eq!(
        panels[0]["missing"],
        serde_json::json!(["no stream `wrist_camera`"])
    );
    assert_eq!(panels[1]["height"], 2);
    assert_eq!(panels[1]["missing"], serde_json::json!([]));
}

#[test]
fn a_layout_with_a_mistake_is_a_warning_and_the_made_layout_is_used() {
    let folder = scratch("broken-layout");
    let serve = serve_package(
        &folder,
        "[[columns]]\npanels = [{ kind = \"robot\", heigth = 2 }]\n",
    );
    let robot = robot_of(&serve);
    assert_eq!(robot["layout"]["source"], "made");
    let codes: Vec<&str> = robot["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|warning| warning["code"].as_str())
        .collect();
    assert_eq!(codes, ["layout.unknown_key"]);
    // Said once when serve starts, as `kapto package lint` says it.
    let lines = serve.lines.lock().unwrap().clone();
    let said = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
    assert_eq!(
        said("checked as `kapto package lint` checks it"),
        1,
        "{lines:#?}"
    );
    assert!(
        lines.iter().any(|line| line.contains("layout.unknown_key")),
        "{lines:#?}"
    );
}

#[test]
fn the_api_lists_the_settings_serve_runs_with_and_where_each_came_from() {
    let folder = scratch("settings");
    let serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);

    let (code, body) = serve.http("GET", "/api/settings", None);
    assert_eq!(code, 200, "{body}");
    let settings: serde_json::Value = serde_json::from_str(&body).unwrap();
    let setting = |key: &str| {
        settings["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|setting| setting["key"] == key)
            .unwrap()
            .clone()
    };
    // Given as flags by the test.
    assert_eq!(setting("server.port")["source"], "flag --server-port");
    assert_eq!(setting("server.port")["default"], false);
    assert_eq!(setting("viewer.display_rate")["source"], "default");
    assert_eq!(setting("viewer.display_rate")["default"], true);
    assert_ne!(setting("viewer.display_rate")["help"], "");
}

#[test]
fn jobs_left_running_are_queued_again_when_serve_starts_and_failed_once_started_too_often() {
    let folder = scratch("requeued");
    let data = folder.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let (twice, once) = (
        "20260310T120000.000Z-00000001",
        "20260310T120500.000Z-00000002",
    );
    {
        // A worker that was stopped while doing both, the first already
        // started a second time.
        let store = Writer::open(&data.join(DATABASE_FILE)).unwrap();
        store.enqueue("verify", twice).unwrap();
        store.enqueue("verify", once).unwrap();
        store.claim().unwrap();
        store.requeue_interrupted(10).unwrap();
        assert_eq!(store.claim().unwrap().unwrap().attempts, 2);
        assert_eq!(store.claim().unwrap().unwrap().attempts, 1);
    }
    let serve = Serve::start_with(
        &folder,
        &root().join("packages/arm7/mapping.toml"),
        &["--worker-max-attempts", "2"],
    );
    serve.wait_for(
        "[serve] 1 interrupted jobs queued again, 1 failed after 2 attempts",
        1,
    );
    let reader = kapto_store::Reader::open(&data.join(DATABASE_FILE)).unwrap();
    let states: Vec<_> = reader
        .jobs(10)
        .unwrap()
        .into_iter()
        .map(|job| (job.episode, job.state))
        .collect();
    assert_eq!(
        states,
        [
            (once.to_owned(), JobState::Queued),
            (twice.to_owned(), JobState::Failed)
        ]
    );
}

#[test]
fn an_api_port_in_use_is_reported_before_anything_starts() {
    let folder = scratch("busy");
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_kapto"))
        .arg("serve")
        .arg("--robot")
        .arg(root().join("packages/arm7/urdf/arm7.urdf"))
        .arg("--streams")
        .arg(streams(&folder))
        .arg("--mapping")
        .arg(root().join("packages/arm7/mapping.toml"))
        .args(["--port", &port])
        .arg("--data-dir")
        .arg(folder.join("data"))
        .env_clear()
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr.starts_with("error[server.listen_failed]"),
        "{stderr}"
    );
    assert!(!stderr.contains("[serve] started"), "{stderr}");
}

#[test]
fn a_child_that_dies_is_started_again() {
    let folder = scratch("restart");
    let serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);
    let bridge = serve.child_pid("viz-bridge", 1);
    signal("-KILL", bridge);
    serve.wait_for(
        "[serve] viz-bridge ended (signal: 9 (SIGKILL)); starting it again in 1 s",
        1,
    );
    let again = serve.child_pid("viz-bridge", 2);
    assert_ne!(again, bridge);
}

/// Waits up to `seconds` for process `pid` to end.
fn ends_within(pid: u32, seconds: u64, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while alive(pid) {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn capture_finishes_its_episode_when_serve_is_killed_then_ends_while_the_others_end_at_once() {
    let folder = scratch("orphan");
    let mut serve = Serve::start_with(
        &folder,
        &root().join("packages/arm7/mapping.toml"),
        &["--capture-control-timeout", "1"],
    );
    serve.wait_for("Kapto is running: ", 1);
    let (capture, bridge, worker) = (
        serve.child_pid("capture", 1),
        serve.child_pid("viz-bridge", 1),
        serve.child_pid("worker", 1),
    );
    let mut control = serve.control();
    let Response::Started { episode } = control
        .ask(&Request::Start {
            duration_s: None,
            profile: None,
            task: None,
            waive: Vec::new(),
            run: std::collections::BTreeMap::default(),
        })
        .unwrap()
    else {
        panic!("not started");
    };
    // Serve's sign of life has reached capture.
    std::thread::sleep(Duration::from_millis(1500));

    signal("-KILL", serve.pid());
    serve.child.take().unwrap().wait().unwrap();
    // Of no use without serve, and holding its ports and socket: they end.
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(bridge) || alive(worker) {
        assert!(
            Instant::now() < deadline,
            "the bridge or the worker outlived serve"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(alive(capture), "capture died with serve");
    let Response::Status(status) = control.ask(&Request::Status).unwrap() else {
        panic!("not a status");
    };
    assert_eq!(
        status.episode.as_ref(),
        Some(&episode),
        "the episode is still being recorded"
    );
    let finalised = folder.join("data").join(&episode).join("_FINALISED");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !finalised.exists() {
        assert!(Instant::now() < deadline, "never finalised");
        std::thread::sleep(Duration::from_millis(50));
    }
    // Holding the streams' inputs and the control socket from the next
    // serve, with nothing left to finish: it ends.
    ends_within(capture, 5, "capture outlived serve once idle");
}

#[test]
fn a_capture_left_idle_by_a_killed_serve_ends_and_the_next_serve_records() {
    let folder = scratch("orphan-idle");
    let mapping = root().join("packages/arm7/mapping.toml");
    let mut serve = Serve::start(&folder, &mapping);
    serve.wait_for("Kapto is running: ", 1);
    let capture = serve.child_pid("capture", 1);

    signal("-KILL", serve.pid());
    serve.child.take().unwrap().wait().unwrap();
    ends_within(capture, 5, "capture outlived serve");

    let next = Serve::start(&folder, &mapping);
    next.wait_for("Kapto is running: ", 1);
    let mut control = next.control();
    assert!(matches!(
        control
            .ask(&Request::Start {
                duration_s: None,
                profile: None,
                task: None,
                waive: Vec::new(),
                run: std::collections::BTreeMap::default(),
            })
            .unwrap(),
        Response::Started { .. }
    ));
    let Response::Stopped { episode, .. } = control.ask(&Request::Stop).unwrap() else {
        panic!("not stopped");
    };
    assert!(
        folder
            .join("data")
            .join(&episode)
            .join("_FINALISED")
            .exists()
    );
    // Its own capture, started once, recorded it.
    let lines = next.lines.lock().unwrap();
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("[serve] capture ended")),
        "{lines:#?}"
    );
}

#[test]
fn a_mistake_in_the_robots_files_is_reported_and_serve_runs_without_it() {
    let folder = scratch("mistake");
    let packages = folder.join("packages");
    let arm7 = arm7_package(&packages, "arm7");
    std::fs::write(
        arm7.join("mapping.toml"),
        "[joints]\njoint_9 = \"arm_joints.joint_positions[0]\"\n",
    )
    .unwrap();
    let said = without_robot(&folder, &packages, &[], &[]);
    assert!(said.starts_with("mapping.unknown_joint: "), "{said}");
}

#[test]
fn serve_stops_while_clients_hold_the_event_stream_and_a_request_open() {
    let folder = scratch("held");
    let mut serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);
    let capture = serve.child_pid("capture", 1);
    let address = serve
        .api()
        .trim_start_matches("http://")
        .trim_end_matches("/api")
        .to_owned();
    let mut stream = TcpStream::connect(&address).unwrap();
    write!(
        stream,
        "GET /api/events HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\n\
         Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
    )
    .unwrap();
    let mut answer = [0_u8; 12];
    stream.read_exact(&mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 101");
    // A request whose end never comes.
    let mut half = TcpStream::connect(&address).unwrap();
    write!(half, "GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\n").unwrap();

    signal("-TERM", serve.pid());
    let mut child = serve.child.take().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("serve waited on its clients");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success());
    assert!(!alive(capture));
    drop((stream, half));
}

#[test]
fn a_second_serve_on_the_same_data_directory_is_refused_naming_the_first() {
    let folder = scratch("two-serves");
    let mapping = root().join("packages/arm7/mapping.toml");
    let first = Serve::start(&folder, &mapping);
    first.wait_for("Kapto is running: ", 1);

    let mut second = Serve::start(&folder, &mapping);
    let status = second.child.take().unwrap().wait().unwrap();
    assert_eq!(status.code(), Some(1));
    let error = second.wait_for("error[", 1);
    assert!(
        error.starts_with("error[server.data_dir_in_use]"),
        "{error}"
    );
    let lines = second.lines.lock().unwrap().join("\n");
    assert!(
        lines.contains(&format!("process {} holds it", first.pid())),
        "{lines}"
    );
    assert!(!lines.contains("[serve] started"), "{lines}");
    // The first goes on as it was.
    assert_eq!(first.http("GET", "/api/version", None).0, 200);
}

#[test]
fn ctrl_c_at_the_terminal_stops_every_process_once_saying_so_truthfully() {
    let folder = scratch("ctrl-c");
    let mut serve = Serve::start(&folder, &root().join("packages/arm7/mapping.toml"));
    serve.wait_for("Kapto is running: ", 1);
    let capture = serve.child_pid("capture", 1);

    // What the terminal does: SIGINT to serve's whole process group.
    assert!(
        Command::new("kill")
            .args(["-INT", "--", &format!("-{}", serve.pid())])
            .status()
            .unwrap()
            .success()
    );
    let status = serve.child.take().unwrap().wait().unwrap();
    assert!(status.success());
    for child in ["capture", "viz-bridge", "worker"] {
        serve.wait_for(&format!("[serve] {child} stopped"), 1);
    }
    assert!(!alive(capture));
    let lines = serve.lines.lock().unwrap();
    assert!(
        !lines.iter().any(|line| line.contains("starting it again")),
        "{lines:#?}"
    );
    assert_eq!(
        lines.iter().filter(|line| *line == "Stopped.").count(),
        1,
        "{lines:#?}"
    );
}

/// Serve started with its robot given as `given` and `env`, the packages
/// folder being `packages`.
fn serve_given(
    folder: &std::path::Path,
    packages: &std::path::Path,
    given: &[&str],
    env: &[(&str, &str)],
) -> Serve {
    let given: Vec<&std::ffi::OsStr> = given.iter().map(std::ffi::OsStr::new).collect();
    Serve::start_given(
        folder,
        &given,
        &["--paths-packages", packages.to_str().unwrap()],
        env,
    )
}

#[test]
fn the_live_view_judges_a_simulations_pause_as_the_package_says() {
    let folder = scratch("robot-pause-silence");
    let packages = folder.join("packages");
    let arm7 = arm7_package(&packages, "arm7");
    let serve = serve_given(&folder, &packages, &[], &[]);
    assert_eq!(robot_of(&serve)["pause_silence"], 10, "qa.toml's default");
    drop(serve);
    let qa = std::fs::read_to_string(arm7.join("qa.toml")).unwrap();
    std::fs::write(
        arm7.join("qa.toml"),
        format!("{qa}\n[simulated]\npause_silence = 30\n"),
    )
    .unwrap();
    let serve = serve_given(&folder.join("again"), &packages, &[], &[]);
    assert_eq!(robot_of(&serve)["pause_silence"], 30);
}

#[test]
fn the_package_kapto_robot_names_is_served_from_the_packages_folder() {
    let folder = scratch("robot-by-id");
    let packages = folder.join("packages");
    arm7_package(&packages, "arm7");
    let left = arm7_package(&packages, "arm7_left");
    let serve = serve_given(&folder, &packages, &[], &[("KAPTO_ROBOT", "arm7_left")]);
    let robot = robot_of(&serve);
    assert_eq!(robot["package"], "arm7_left");
    assert_eq!(
        robot["files"]["streams"],
        left.join("streams.toml").to_str().unwrap()
    );
}

#[test]
fn a_package_given_by_its_folder_is_served_whatever_the_packages_folder_holds() {
    let folder = scratch("robot-by-folder");
    let elsewhere = arm7_package(&folder.join("elsewhere"), "arm7_right");
    let serve = serve_given(
        &folder,
        &folder.join("packages"),
        &["--package", elsewhere.to_str().unwrap()],
        &[],
    );
    assert_eq!(robot_of(&serve)["package"], "arm7_right");
}

#[test]
fn the_packages_folders_one_package_is_served_when_no_robot_is_given() {
    let folder = scratch("robot-the-one");
    let packages = folder.join("packages");
    arm7_package(&packages, "arm7");
    let serve = serve_given(&folder, &packages, &[], &[]);
    assert_eq!(robot_of(&serve)["package"], "arm7");
}

/// What serve says is wrong with its robot, given as `given` and `env`
/// with the packages folder `packages`, running without it: each problem
/// as `code: message`, once checked that serve started no capture and
/// refuses to record.
fn without_robot(
    folder: &std::path::Path,
    packages: &std::path::Path,
    given: &[&str],
    env: &[(&str, &str)],
) -> String {
    let serve = serve_given(folder, packages, given, env);
    let robot = robot_of(&serve);
    let (code, body) = serve.http("POST", "/api/episodes/start", Some("{}"));
    assert_eq!(code, 503, "{body}");
    assert!(
        body.contains("\"code\":\"capture.robot_invalid\""),
        "{body}"
    );
    let (code, body) = serve.http("GET", "/api/status", None);
    assert_eq!(code, 503, "{body}");
    let lines = serve.lines.lock().unwrap().clone();
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("The robot can't be served")),
        "{lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.starts_with("[serve] started capture")),
        "{lines:#?}"
    );
    robot["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| {
            format!(
                "{}: {}",
                error["code"].as_str().unwrap(),
                error["message"].as_str().unwrap()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_robot_given_two_ways_or_not_at_all_among_several_packages_is_reported_and_serve_runs_without_it()
 {
    let folder = scratch("robot-ambiguous");
    let packages = folder.join("packages");
    let arm7 = arm7_package(&packages, "arm7");
    let path = |file: &str| arm7.join(file).to_str().unwrap().to_owned();
    let (robot, streams, mapping) = (
        path("urdf/arm7.urdf"),
        path("streams.toml"),
        path("mapping.toml"),
    );
    let files = [
        "--robot",
        &robot,
        "--streams",
        &streams,
        "--mapping",
        &mapping,
    ];
    // A package and the three files.
    let both = without_robot(
        &folder.join("both"),
        &packages,
        &files,
        &[("KAPTO_ROBOT", "arm7")],
    );
    assert!(both.starts_with("config.robot_ambiguous: "), "{both}");
    assert!(
        both.contains("given as a package (`--package` or `KAPTO_ROBOT`) and as its files"),
        "{both}"
    );
    // Nothing given, and two packages to choose from.
    arm7_package(&packages, "arm7_left");
    let several = without_robot(&folder.join("several"), &packages, &[], &[]);
    assert!(several.starts_with("config.robot_ambiguous: "), "{several}");
    assert!(several.contains("2 packages: arm7, arm7_left"), "{several}");
    // The remedy names every way a robot can be given.
    let remedy = kapto_core::ErrorCode::ConfigRobotAmbiguous.remedy();
    for way in ["`--package`", "`--urdf`", "`--robot`"] {
        assert!(remedy.contains(way), "{way}: {remedy}");
    }
    // A package that isn't there, by ID.
    let unknown = without_robot(
        &folder.join("unknown"),
        &packages,
        &["--package", "arm9"],
        &[],
    );
    assert!(unknown.starts_with("package.not_found: "), "{unknown}");
    // Nothing given, and no package at all.
    let none = without_robot(&folder.join("none"), &folder.join("empty"), &[], &[]);
    assert!(none.starts_with("package.not_found: "), "{none}");
    assert!(none.contains("no robot was given"), "{none}");
}

/// A robot's description as found in a vendor's repository: a URDF naming
/// a mesh of its own description package, which is found elsewhere.
fn vendor_urdf(folder: &std::path::Path) -> std::path::PathBuf {
    let meshes = folder.join("vendor/test_arm_description/meshes");
    std::fs::create_dir_all(&meshes).unwrap();
    std::fs::write(meshes.join("base.stl"), b"solid base\nendsolid base\n").unwrap();
    let urdf = folder.join("robot/robot.urdf");
    std::fs::create_dir_all(urdf.parent().unwrap()).unwrap();
    std::fs::write(
        &urdf,
        r#"<robot name="Test-Arm">
  <link name="base"><visual><geometry><mesh filename="package://test_arm_description/meshes/base.stl"/></geometry></visual></link>
  <link name="upper"/>
  <joint name="Shoulder-Pan" type="revolute"><parent link="base"/><child link="upper"/>
    <limit lower="-1" upper="1" effort="1" velocity="1"/></joint>
</robot>"#,
    )
    .unwrap();
    urdf
}

/// Every file under `folder`, with its contents.
fn contents(folder: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
        } else {
            found.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
    found.sort();
    found
}

/// What serve says making the package from `urdf`, then ending as the
/// API's port is taken.
fn made_once(folder: &std::path::Path, urdf: &std::path::Path) -> String {
    let mut given = vec![std::ffi::OsString::from("--urdf"), urdf.into()];
    given.extend(["--mesh-path".into(), folder.join("vendor").into()]);
    served_once(folder, &given)
}

/// What serve, given `given` with its data in `folder`'s `data`, says
/// choosing its robot, then ending as the API's port is taken.
fn served_once(folder: &std::path::Path, given: &[std::ffi::OsString]) -> String {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_kapto"))
        .args(["serve", "--port", &port])
        .args(given)
        .arg("--data-dir")
        .arg(folder.join("data"))
        .env_clear()
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("error[server.listen_failed]"), "{stderr}");
    stderr
}

#[test]
fn a_ros_description_folder_among_the_packages_is_made_into_a_package_once() {
    let folder = scratch("robot-description");
    // The packages folder is the data directory's, where packages are made.
    let description = folder.join("data/packages/test_arm_description");
    std::fs::create_dir_all(description.join("urdf")).unwrap();
    std::fs::create_dir_all(description.join("meshes")).unwrap();
    std::fs::write(
        description.join("meshes/base.stl"),
        b"solid base\nendsolid base\n",
    )
    .unwrap();
    let urdf = std::fs::read_to_string(vendor_urdf(&folder)).unwrap();
    std::fs::write(description.join("urdf/test_arm.urdf"), urdf).unwrap();
    let before = contents(&description);

    // Nothing given: the one description is the robot, made into a package
    // and served, its mesh found among the packages beside it.
    let made = "Made the robot package test_arm";
    let said = served_once(&folder, &[]);
    assert!(said.contains(made), "{said}");
    assert!(
        folder
            .join("data/packages/test_arm/test_arm_description/meshes/base.stl")
            .is_file()
    );
    // Started again, the package made from it isn't one more to choose
    // from, and isn't made again.
    let said = served_once(&folder, &[]);
    assert!(!said.contains("config.robot_ambiguous"), "{said}");
    assert!(!said.contains(made), "{said}");
    // By its folder's name too: found, and the package already made used.
    let said = served_once(
        &folder,
        &["--package".into(), "test_arm_description".into()],
    );
    assert!(!said.contains("package.not_found"), "{said}");
    assert!(!said.contains(made), "{said}");
    assert_eq!(
        contents(&description),
        before,
        "the description is left as it is"
    );
}

#[test]
fn a_bare_urdf_is_made_into_a_package_in_the_data_directory_its_mount_left_untouched() {
    let folder = scratch("robot-from-urdf");
    let urdf = vendor_urdf(&folder);
    let before = contents(&folder.join("robot"));
    let said = made_once(&folder, &urdf);
    let made = folder.join("data/packages/test_arm");
    assert!(
        said.contains("receives the robot's ROS 2 joint states on /joint_states"),
        "{said}"
    );
    // The mesh found through the mesh path is in the package, and the
    // package is sound as it is made.
    assert!(made.join("test_arm_description/meshes/base.stl").is_file());
    let streams = std::fs::read_to_string(made.join("streams.toml")).unwrap();
    assert!(
        streams.contains("path = \"position[name=Shoulder-Pan]\""),
        "{streams}"
    );
    let lint = Command::new(env!("CARGO_BIN_EXE_kapto"))
        .args(["package", "lint"])
        .arg(&made)
        .env_clear()
        .output()
        .unwrap();
    assert!(
        lint.status.success(),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );
    assert_eq!(contents(&folder.join("robot")), before);
}

#[test]
fn a_package_made_from_a_urdf_is_made_again_only_when_the_urdf_or_a_mesh_changes() {
    let folder = scratch("robot-made-again");
    let urdf = vendor_urdf(&folder);
    let made = "Made the robot package test_arm";
    assert!(made_once(&folder, &urdf).contains(made));
    // Corrected by hand where it was made: kept while the URDF is the same.
    let mapping = folder.join("data/packages/test_arm/mapping.toml");
    std::fs::write(&mapping, "[joints]\n").unwrap();
    assert!(!made_once(&folder, &urdf).contains(made));
    assert_eq!(std::fs::read_to_string(&mapping).unwrap(), "[joints]\n");
    // A mesh changed: made again.
    std::fs::write(
        folder.join("vendor/test_arm_description/meshes/base.stl"),
        b"solid base\n",
    )
    .unwrap();
    assert!(made_once(&folder, &urdf).contains(made));
    assert_ne!(std::fs::read_to_string(&mapping).unwrap(), "[joints]\n");
}

#[test]
fn a_package_kapto_didnt_make_is_never_replaced_by_one_made_from_a_urdf() {
    let folder = scratch("robot-not-replaced");
    let urdf = vendor_urdf(&folder);
    let own = arm7_package(&folder.join("data/packages"), "test_arm");
    let before = contents(&own);
    let said = without_robot(
        &folder,
        &folder.join("packages"),
        &["--urdf", urdf.to_str().unwrap()],
        &[],
    );
    assert!(said.starts_with("package.import_exists: "), "{said}");
    assert_eq!(contents(&own), before);
}

/// Without ROS 2, a robot that sends ROS 2 topics can't be received: said
/// once, with the remedy, rather than capture failing again and again.
#[cfg(not(feature = "ros2"))]
#[test]
fn a_ros_2_robot_is_reported_as_needing_kapto_built_with_ros_2_where_this_one_isnt() {
    let folder = scratch("robot-needs-ros2");
    let urdf = vendor_urdf(&folder);
    let said = without_robot(
        &folder,
        &folder.join("packages"),
        &["--urdf", urdf.to_str().unwrap()],
        &[],
    );
    assert!(said.starts_with("transport.ros2.not_built: "), "{said}");
    assert!(
        said.contains("declared in its package's `streams.toml`"),
        "{said}"
    );
}
