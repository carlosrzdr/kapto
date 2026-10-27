// SPDX-License-Identifier: Apache-2.0

//! `cargo xtask storage`: the tests that upload to S3-compatible storage,
//! against the RustFS server of `compose.yaml`'s `storage` profile, the one
//! the guide to trying uploads starts, with its bucket `kapto`, and to Azure
//! Blob Storage, against the Azurite emulator beside it, with its container
//! `kapto`. They run as a Compose project of their own, each on a free port
//! of this machine only, keep nothing once stopped, and are stopped however
//! the tests end. The tests are ignored by the other checks and find the
//! servers, and their credentials, in their environment.
//!
//! Google Cloud Storage has no such test: `object_store` talks to it through
//! its XML API, which neither of its emulators serves as it needs (no
//! `ETag` on a put, no uploads in parts).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

/// The server's credentials, as `compose.yaml` gives them; they guard
/// nothing but the test server.
const ACCESS_KEY: &str = "kapto";
const SECRET_KEY: &str = "kapto-storage";

/// The server's access and secret keys.
pub(crate) const CREDENTIALS: (&str, &str) = (ACCESS_KEY, SECRET_KEY);

/// Azurite's well-known account and key, as Microsoft documents them; they
/// guard nothing but the emulator.
const AZURE_ACCOUNT: &str = "devstoreaccount1";
const AZURE_KEY: &str =
    "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==";

/// Every test that needs a server: each has `s3` or `azure` in its name.
const TESTS: [&str; 9] = [
    "nextest",
    "run",
    "-p",
    "kapto-upload",
    "-p",
    "kapto-cli",
    "--run-ignored",
    "only",
    "-E",
];

pub(crate) fn run(root: &Path) -> ExitCode {
    match with_servers(root, true, |s3, azure| test(root, s3, azure)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("error: {problem}");
            ExitCode::FAILURE
        }
    }
}

/// Starts the server, runs `using` with its address once it answers, and
/// stops it, removing what it kept, however `using` ends.
pub(crate) fn with_server<T>(
    root: &Path,
    using: impl FnOnce(&str) -> Result<T, String>,
) -> Result<T, String> {
    with_servers(root, false, |s3, _| using(s3))
}

/// Starts RustFS and, if `azure`, Azurite, runs `using` with their addresses
/// once they answer (Azurite's `None` if not started), and stops them,
/// removing what they kept, however `using` ends.
fn with_servers<T>(
    root: &Path,
    azure: bool,
    using: impl FnOnce(&str, Option<&str>) -> Result<T, String>,
) -> Result<T, String> {
    let project = format!("kapto-storage-{}", std::process::id());
    let used = free_port().and_then(|s3_port| {
        let azure_port = if azure { Some(free_port()?) } else { None };
        let ports = (s3_port.as_str(), azure_port.as_deref().unwrap_or("0"));
        eprintln!("Starting RustFS from compose.yaml on port {s3_port}");
        compose(root, &project, ports, &["run", "--rm", "rustfs-bucket"])?;
        let s3 = format!("127.0.0.1:{s3_port}");
        ready(&s3)?;
        let azure = match &azure_port {
            Some(port) => {
                eprintln!("Starting Azurite from compose.yaml on port {port}");
                compose(root, &project, ports, &["run", "--rm", "azurite-container"])?;
                Some(format!("127.0.0.1:{port}"))
            }
            None => None,
        };
        using(&s3, azure.as_deref())
    });
    let stopped = compose(
        root,
        &project,
        ("0", "0"),
        &["--profile", "storage", "down", "--volumes"],
    );
    let used = used?;
    stopped.map(|()| used)
}

/// Points `command` at the server on `address`, with its credentials, and
/// away from any the machine has of its own.
pub(crate) fn reach(command: &mut Command, address: &str) {
    command
        .env("KAPTO_TEST_S3_ENDPOINT", format!("http://{address}"))
        .env("AWS_ACCESS_KEY_ID", ACCESS_KEY)
        .env("AWS_SECRET_ACCESS_KEY", SECRET_KEY)
        .env("AWS_REGION", "us-east-1")
        // The machine's own provider settings would point the tests
        // elsewhere.
        .env_remove("AWS_ENDPOINT")
        .env_remove("AWS_SESSION_TOKEN")
        .env_remove("AWS_PROFILE");
}

/// Runs `docker compose` with `args` as the project `project`, RustFS and
/// Azurite published on `(s3, azure)`.
fn compose(
    root: &Path,
    project: &str,
    (s3, azure): (&str, &str),
    args: &[&str],
) -> Result<(), String> {
    let status = Command::new("docker")
        .args(["compose", "--project-name", project])
        .args(args)
        .current_dir(root)
        .env("KAPTO_STORAGE_PORT", s3)
        .env("KAPTO_AZURITE_PORT", azure)
        .status()
        .map_err(|error| format!("can't run docker: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "`docker compose {}` failed ({status}); is Docker running?",
            args.join(" ")
        ))
    }
}

fn free_port() -> Result<String, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port().to_string())
        .map_err(|error| format!("no free port: {error}"))
}

/// Waits for the server to answer its health check.
fn ready(address: &str) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        if healthy(address) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!("RustFS didn't answer on {address} within a minute"))
}

fn healthy(address: &str) -> bool {
    let Ok(mut stream) = TcpStream::connect(address) else {
        return false;
    };
    let request = format!("GET /health HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    let mut answer = String::new();
    stream.write_all(request.as_bytes()).is_ok()
        && stream.read_to_string(&mut answer).is_ok()
        && answer.starts_with("HTTP/1.1 200")
}

fn test(root: &Path, s3: &str, azure: Option<&str>) -> Result<(), String> {
    eprintln!("Testing uploads to S3-compatible storage on {s3} and to Azure on {azure:?}");
    let mut command = Command::new("cargo");
    command
        .args(TESTS)
        .arg("test(s3) | test(azure)")
        .current_dir(root);
    reach(&mut command, s3);
    if let Some(azure) = azure {
        command
            .env(
                "KAPTO_TEST_AZURE_ENDPOINT",
                format!("http://{azure}/{AZURE_ACCOUNT}"),
            )
            .env("KAPTO_TEST_AZURE_ACCOUNT", AZURE_ACCOUNT)
            .env("KAPTO_TEST_AZURE_ACCESS_KEY", AZURE_KEY);
    }
    let status = command
        .status()
        .map_err(|error| format!("can't run cargo: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the storage tests failed ({status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_credentials_are_the_ones_the_compose_file_gives_the_server() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let compose = std::fs::read_to_string(root.join("compose.yaml")).unwrap();
        assert!(compose.contains(&format!("RUSTFS_ACCESS_KEY: {ACCESS_KEY}\n")));
        assert!(compose.contains(&format!("RUSTFS_SECRET_KEY: {SECRET_KEY}\n")));
        assert!(compose.contains(&format!("--user {ACCESS_KEY}:{SECRET_KEY}")));
    }

    #[test]
    fn azurites_account_and_key_are_the_ones_its_container_is_made_with() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let script =
            std::fs::read_to_string(root.join("docker/storage/azure-container.js")).unwrap();
        assert!(script.contains(&format!("const account = \"{AZURE_ACCOUNT}\";")));
        assert!(script.contains(&format!("const key = \"{AZURE_KEY}\";")));
    }
}
