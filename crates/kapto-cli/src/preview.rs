// SPDX-License-Identifier: Apache-2.0

//! `kapto package preview`: a package shown before its robot sends
//! anything. The API, the web UI and the viewer bridge run, the bridge
//! sweeping the robot's joints one by one; no capture and no worker, and
//! nothing written but to a temporary folder of its own
//! (`docs/design/previewing-a-package.md`).

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

use kapto_core::{ClockSample, ErrorCode, KaptoError, say};
use kapto_server::Processes;
use kapto_server::api::{self, ApiState, CaptureAnnouncements, Preview, StatusPoller};
use kapto_store::Writer;
use kapto_store::db::DATABASE_FILE;
use kapto_viz::sweep::Sweep;
use kapto_viz::{Bridge, LiveRobot, Plots, StreamFields};

use crate::SettingFlags;
use crate::capture::disk_limits;
use crate::serve::{RobotFiles, ServeArgs, chosen, served};

/// Previews `package` (an ID or a folder) until Ctrl-C. Fails if it can't
/// be loaded, once stopped, the page having shown why meanwhile.
pub(crate) fn preview(flags: &SettingFlags, package: &str) -> ExitCode {
    match run(flags, package) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(errors) => {
            let reports: Vec<String> = errors.iter().map(KaptoError::report).collect();
            say!("{}", reports.join("\n\n"));
            ExitCode::FAILURE
        }
    }
}

/// A folder of the preview's own, removed when it ends.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the preview; whether the package could be loaded.
fn run(flags: &SettingFlags, package: &str) -> Result<bool, Vec<KaptoError>> {
    let (file, deployment) = crate::config::load(flags)?;
    let scratch =
        Scratch(std::env::temp_dir().join(format!("kapto-preview-{}", std::process::id())));
    std::fs::create_dir_all(&scratch.0).map_err(|error| {
        vec![
            KaptoError::new(ErrorCode::StoreOpenFailed)
                .detail(format!("can't make a folder for the preview: {error}"))
                .context("folder", scratch.0.display().to_string()),
        ]
    })?;
    let config_folder = crate::config::config_folder(flags);
    let given = chosen(
        &ServeArgs::package(package),
        &deployment.packages_dir.value,
        &scratch.0,
    );
    let (files, (robot, scene, layouts)) = served(given, &deployment, &config_folder, true);
    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&shutdown)).map_err(|error| {
            vec![
                KaptoError::new(ErrorCode::CaptureThreadFailed)
                    .detail(format!("can't handle signal {signal}: {error}")),
            ]
        })?;
    }
    let address = SocketAddr::new(deployment.server_bind.value, deployment.server_port.value);
    let listener = TcpListener::bind(address).map_err(|error| {
        vec![
            KaptoError::new(ErrorCode::ServerListenFailed)
                .detail(error.to_string())
                .context("address", address.to_string()),
        ]
    })?;
    let moving = Arc::new(RwLock::new(None));
    let id = files
        .as_ref()
        .and_then(|files| crate::record::loaded_package(&files.streams))
        .map(|loaded| loaded.manifest.id);
    // Named by its ID once loaded, whether given by ID or by folder.
    let shown = id.clone().unwrap_or_else(|| package.to_owned());
    let state = ApiState {
        processes: Arc::new(Processes::new("preview", &[])),
        robot,
        scene,
        layouts,
        settings: Arc::new(crate::config::overview(&file, &deployment)),
        config_folder,
        package: id,
        bind: deployment.server_bind.value,
        control_socket: scratch.0.join("capture.sock"),
        data_dir: scratch.0.clone(),
        store: Writer::open(&scratch.0.join(DATABASE_FILE)).map_err(|error| vec![error])?,
        viewer_stream_port: deployment.viewer_stream_port.value,
        announcements: CaptureAnnouncements::default(),
        capture_status: StatusPoller::default(),
        disk_limits: disk_limits(&deployment),
        destinations: Vec::new(),
        preview: Some(Preview {
            package: shown.clone(),
            moving: Arc::clone(&moving),
        }),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let sweeping = match &files {
        Some(files) => Some(sweep(files, &deployment, &scratch.0, (&stop, &moving))?),
        None => None,
    };
    let api_stop = Arc::new(AtomicBool::new(false));
    let api = thread::Builder::new()
        .name("srv-api".into())
        .spawn({
            let api_stop = Arc::clone(&api_stop);
            move || api::run(listener, state, &api_stop)
        })
        .map_err(|error| {
            vec![KaptoError::new(ErrorCode::ServerListenFailed).detail(error.to_string())]
        })?;
    let host = if deployment.server_bind.value.is_unspecified() {
        "localhost".to_owned()
    } else {
        deployment.server_bind.value.to_string()
    };
    say!(
        "Previewing {shown}: http://{host}:{}  Ctrl-C stops.",
        deployment.server_port.value
    );
    while !shutdown.load(Ordering::Relaxed) && !api.is_finished() {
        thread::sleep(Duration::from_millis(100));
    }
    stop.store(true, Ordering::Relaxed);
    if let Some(sweeping) = sweeping {
        let _ = sweeping.join();
    }
    api_stop.store(true, Ordering::Relaxed);
    let _ = api.join();
    Ok(files.is_some())
}

/// Starts the viewer bridge sweeping the robot of `files`, its tap socket
/// in `scratch` (nothing sends to it), until `stop` is set, telling
/// `moving` which joint moves.
fn sweep(
    files: &RobotFiles,
    deployment: &kapto_config::DeploymentConfig,
    scratch: &std::path::Path,
    (stop, moving): (&Arc<AtomicBool>, &Arc<RwLock<Option<String>>>),
) -> Result<thread::JoinHandle<()>, Vec<KaptoError>> {
    let prepared = crate::viz_bridge::prepare(
        &files.robot,
        &files.streams,
        &files.mapping,
        &deployment.packages_dir.value,
    )?;
    let mut sweep = Sweep::new(&prepared.robot, &prepared.kinematics);
    let cameras = (0..=u16::MAX)
        .zip(&prepared.streams)
        .filter_map(|(stream, declaration)| Some((stream, declaration.camera_kind()?)))
        .collect();
    // The cameras are shown waiting: nothing sends their frames, so no
    // frame socket is listened on, nor any capture watched.
    let mut settings = crate::live_view::bridge_settings(deployment, cameras);
    settings.tap_socket = scratch.join("tap.sock");
    settings.frame_socket = None;
    settings.control_socket = None;
    let plots = Plots::new(&StreamFields::of(&prepared.streams));
    let streams = prepared.streams.len();
    let live = LiveRobot::new(
        &prepared.robot,
        prepared.kinematics,
        &prepared.map,
        streams,
        ClockSample::now(),
    );
    let mut bridge =
        Bridge::start(&settings, &prepared.robot, live, &plots).map_err(|error| vec![error])?;
    let (stop, moving) = (Arc::clone(stop), Arc::clone(moving));
    thread::Builder::new()
        .name("viz-preview".into())
        .spawn(move || {
            bridge.sweep(&mut sweep, &stop, |joint| {
                if let Ok(mut now) = moving.write()
                    && now.as_deref() != joint
                {
                    *now = joint.map(str::to_owned);
                }
            });
        })
        .map_err(|error| {
            vec![KaptoError::new(ErrorCode::CaptureThreadFailed).detail(error.to_string())]
        })
}
