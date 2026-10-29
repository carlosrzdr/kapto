// SPDX-License-Identifier: Apache-2.0

//! `cargo xtask robot-image`: a robot Kapto has never seen, in the plain
//! image, as someone brings their own. A vendor's URDF (the Franka arm in
//! `testdata/robots/panda`) imported by the image's `kapto package import`,
//! its UDP stream declared and its joints mapped, linted by the image, then
//! served by it with the package mounted read-only and `KAPTO_ROBOT`, the
//! synthetic robot sending from this machine, and an episode recorded
//! through the API: found finalised in the data folder, the package's mount
//! untouched. `crates/kapto-cli/tests/third_party_robot.rs` runs the same
//! flow on the host.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode};
use std::time::{Duration, Instant};

use serde_json::Value;

/// The image `docker compose build kapto` makes.
const IMAGE: &str = "kapto:dev";

pub(crate) fn run(root: &Path) -> ExitCode {
    let folder = std::env::temp_dir().join(format!("kapto-robot-image-{}", std::process::id()));
    let container = format!("kapto-robot-image-{}", std::process::id());
    let result = check(root, &folder, &container);
    let _ = Command::new("docker")
        .args(["rm", "--force", &container])
        .output();
    let _ = std::fs::remove_dir_all(&folder);
    match result {
        Ok(()) => {
            eprintln!(
                "The image imported, linted and served a vendor's robot, and recorded it over UDP."
            );
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("error: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn check(root: &Path, folder: &Path, container: &str) -> Result<(), String> {
    eprintln!("Building the image (`docker compose build kapto`)");
    docker(
        Command::new("docker")
            .args(["compose", "build", "kapto"])
            .current_dir(root),
    )?;
    let (packages, data) = (folder.join("packages"), folder.join("data"));
    for made in [&packages, &data] {
        std::fs::create_dir_all(made)
            .map_err(|error| format!("can't make {}: {error}", made.display()))?;
    }
    // The container writes as this user, so what it makes is ours.
    let owner = std::fs::metadata(folder).map_err(|error| error.to_string())?;
    let user = format!("{}:{}", owner.uid(), owner.gid());
    let mount = |from: &Path, to: &str, mode: &str| format!("{}:{to}:{mode}", from.display());

    eprintln!("Importing the vendor's URDF with the image");
    docker(Command::new("docker").args([
        "run",
        "--rm",
        "--user",
        &user,
        "-v",
        &mount(&root.join("testdata/robots/panda"), "/robot", "ro"),
        "-v",
        &mount(&packages, "/packages", "rw"),
        IMAGE,
        "package",
        "import",
        "/robot/panda.urdf",
        "--id",
        "panda",
    ]))?;
    let port = free_udp_port()?;
    declare(root, &packages.join("panda"), &port)?;
    eprintln!("Linting it with the image");
    docker(Command::new("docker").args([
        "run",
        "--rm",
        "-v",
        &mount(&packages, "/packages", "ro"),
        IMAGE,
        "package",
        "lint",
        "/packages/panda",
    ]))?;
    let before = digest(&packages)?;

    let (api, stream) = (free_tcp_port()?, free_tcp_port()?);
    eprintln!("Serving it from the image, the package mounted read-only");
    docker(Command::new("docker").args([
        "run",
        "--detach",
        "--name",
        container,
        "--network",
        "host",
        "--user",
        &user,
        "-v",
        &mount(&packages, "/packages", "ro"),
        "-v",
        &mount(&data, "/data", "rw"),
        "-e",
        "KAPTO_ROBOT=panda",
        IMAGE,
        "serve",
        "--port",
        &api,
        "--viewer-stream-port",
        &stream,
        "--capture-preflight",
        "warn",
    ]))?;
    answers(&api)?;
    let served = get(&api, "/api/robot")?;
    if served["name"] != "panda"
        || served["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
    {
        return Err(format!("the image didn't serve the robot: {served}"));
    }

    eprintln!("The synthetic robot sending over UDP; recording an episode");
    let mut sending = send(root, &port)?;
    std::thread::sleep(Duration::from_secs(1));
    let recorded = record(&api);
    let _ = sending.kill();
    let _ = sending.wait();
    recorded?;

    finalised(&api, &data)?;
    if digest(&packages)? != before {
        return Err("the package's read-only mount was written to".to_owned());
    }
    Ok(())
}

/// The one episode listed by the API on `api`: the robot's, with its two
/// seconds of messages, finalised in `data`.
fn finalised(api: &str, data: &Path) -> Result<(), String> {
    let episodes = get(api, "/api/episodes")?;
    let episode = episodes
        .as_array()
        .and_then(|listed| (listed.len() == 1).then(|| listed[0].clone()))
        .ok_or_else(|| format!("not one episode listed: {episodes}"))?;
    let written = episode["streams"]
        .as_array()
        .and_then(|streams| streams.iter().find(|each| each["stream"] == "arm_joints"))
        .and_then(|stream| stream["written"].as_u64())
        .unwrap_or(0);
    if episode["package"]["id"] != "panda" || written < 500 {
        return Err(format!(
            "the episode isn't the robot's two seconds: {episode}"
        ));
    }
    let id = episode["id"].as_str().unwrap_or_default();
    if !data.join(id).join("_FINALISED").is_file() {
        return Err(format!("episode {id} isn't finalised in the data folder"));
    }
    Ok(())
}

/// Declares the robot's stream in the package at `package`, as the
/// synthetic robot sends it on UDP `port`, and maps its seven joint
/// positions to the Franka's seven joints.
fn declare(root: &Path, package: &Path, port: &str) -> Result<(), String> {
    let streams = std::fs::read_to_string(root.join("packages/arm7/streams.toml"))
        .map_err(|error| error.to_string())?
        .replace("127.0.0.1:9000", &format!("127.0.0.1:{port}"));
    let mapping: String = std::iter::once("[joints]\n".to_owned())
        .chain((0..7).map(|i| {
            let joint = i + 1;
            format!("panda_joint{joint} = \"arm_joints.joint_positions[{i}]\"\n")
        }))
        .collect();
    std::fs::write(package.join("streams.toml"), streams)
        .and_then(|()| std::fs::write(package.join("mapping.toml"), mapping))
        .map_err(|error| format!("can't declare the robot's stream: {error}"))
}

/// The synthetic robot sending to UDP `port` at 500 Hz.
fn send(root: &Path, port: &str) -> Result<Child, String> {
    Command::new(env!("CARGO"))
        .args(["run", "--quiet", "--release", "-p", "kapto-synthetic", "--"])
        .args(["--target", &format!("127.0.0.1:{port}"), "--rate", "500"])
        .current_dir(root)
        .spawn()
        .map_err(|error| format!("can't run the synthetic robot: {error}"))
}

/// Starts an episode through the API on `api`, and stops it two seconds on.
fn record(api: &str) -> Result<(), String> {
    for (path, wait) in [("/api/episodes/start", 2), ("/api/episodes/stop", 0)] {
        let (code, body) = http(api, "POST", path, "{}")?;
        if !(200..300).contains(&code) {
            return Err(format!("{path}: {code} {body}"));
        }
        std::thread::sleep(Duration::from_secs(wait));
    }
    Ok(())
}

/// A digest of every file under `folder`, by path and contents.
fn digest(folder: &Path) -> Result<u64, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(next) = folders.pop() {
        for entry in std::fs::read_dir(&next).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut hasher = DefaultHasher::new();
    for file in files {
        file.hash(&mut hasher);
        std::fs::read(&file)
            .map_err(|error| error.to_string())?
            .hash(&mut hasher);
    }
    Ok(hasher.finish())
}

fn docker(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("can't run docker: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} failed ({status}); is Docker running?"))
    }
}

/// Waits for the API on `port` to take connections, up to two minutes.
fn answers(port: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        if TcpStream::connect(format!("127.0.0.1:{port}")).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(format!("the image's serve didn't answer on port {port}"))
}

fn get(port: &str, path: &str) -> Result<Value, String> {
    let (code, body) = http(port, "GET", path, "")?;
    if code != 200 {
        return Err(format!("{path}: {code} {body}"));
    }
    serde_json::from_str(&body).map_err(|error| format!("{path}: {error}: {body}"))
}

/// One HTTP request to the API on `port`: the status code and the body.
fn http(port: &str, method: &str, path: &str, body: &str) -> Result<(u16, String), String> {
    let failed = |error: std::io::Error| format!("{method} {path}: {error}");
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).map_err(failed)?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .map_err(failed)?;
    let mut response = String::new();
    stream.read_to_string(&mut response).map_err(failed)?;
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("{method} {path}: no HTTP answer"))?;
    let code = head
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("{method} {path}: no status in {head}"))?;
    Ok((code, body.to_owned()))
}

fn free_tcp_port() -> Result<String, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port().to_string())
        .map_err(|error| format!("no free port: {error}"))
}

fn free_udp_port() -> Result<String, String> {
    UdpSocket::bind("127.0.0.1:0")
        .and_then(|socket| socket.local_addr())
        .map(|address| address.port().to_string())
        .map_err(|error| format!("no free port: {error}"))
}
