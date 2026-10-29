// SPDX-License-Identifier: Apache-2.0

//! `kapto serve`: runs Kapto as its processes. The capture process and the
//! viewer bridge are started from this same binary and restarted if they
//! exit, and the API is served on `server.bind:server.port`; SIGINT or
//! SIGTERM stops them, giving capture time to finalise an episode.
//!
//! Serve keeps a connection to capture open the whole time and sends a sign
//! of life on it four times a second, so capture can tell when serve is
//! gone or no longer answering (see `capture.control_timeout`).

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use clap::Args;
use kapto_capture::control::{ControlClient, Request};
use kapto_config::{DeploymentConfig, StreamDeclaration};
use kapto_core::{ClockSample, ErrorCode, KaptoError, say};
use kapto_robot::{Declared, Package, discover, load_package};
use kapto_server::api::ApiError;
use kapto_server::api::{self, ApiState, CaptureAnnouncements, StatusPoller};
use kapto_server::jobs::{Bin, Destination, JOB_SOCKET, JobServer, Uploads};
use kapto_server::layouts::Layouts;
use kapto_server::lock::DataDirLock;
use kapto_server::processes::sample_while;
use kapto_server::retention::Retention;
use kapto_server::robot::RobotOverview;
use kapto_server::scene::Scene;
use kapto_server::{ChildSpec, Event, Listener, Processes, RestartPolicy, Supervisor};
use kapto_server::{episode_bin, index};
use kapto_store::Writer;

use crate::SettingFlags;
use crate::capture::disk_limits;
use crate::overview::overview;
use crate::package::Description;
use crate::record::{RecordSettings, load_plan};
use crate::station::Outcome;
use crate::viz_bridge::prepare;

/// How long the capture process may take to answer its greeting, once it
/// listens.
const CAPTURE_HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the capture process may take to start answering orders.
const CAPTURE_START_TIMEOUT: Duration = Duration::from_secs(10);
/// The processes serve runs, by name.
const CAPTURE: &str = "capture";
const VIZ_BRIDGE: &str = "viz-bridge";
const WORKER: &str = "worker";
const CHILDREN: [&str; 3] = [CAPTURE, VIZ_BRIDGE, WORKER];
/// How long the worker may take to stop: it stops at once, leaving a job it
/// was doing to be done again, so it has nothing to finish.
const WORKER_STOP_GRACE: Duration = Duration::from_secs(5);
/// How often serve tells capture it is still there: well within the
/// shortest `capture.control_timeout`, a second.
const SIGN_OF_LIFE: Duration = Duration::from_millis(250);
/// How long capture may take to answer serve's connection and each sign.
const SIGN_TIMEOUT: Duration = Duration::from_secs(1);

/// Arguments of `kapto serve`: the robot, one way of three. Without any,
/// the packages folder's one package.
#[derive(Args)]
pub(crate) struct ServeArgs {
    /// The robot package to serve: its ID in the packages folder
    /// (`paths.packages`), or its folder.
    #[arg(long, value_name = "ID or FOLDER", env = "KAPTO_ROBOT")]
    package: Option<String>,
    /// The robot's URDF file, given with --streams and --mapping instead of
    /// a package.
    #[arg(long, value_name = "FILE", requires_all = ["streams", "mapping"])]
    robot: Option<PathBuf>,
    /// The streams.toml declaring each stream's input and rate.
    #[arg(long, value_name = "FILE", requires_all = ["robot", "mapping"])]
    streams: Option<PathBuf>,
    /// The mapping.toml saying which decoded value drives which joint.
    #[arg(long, value_name = "FILE", requires_all = ["robot", "streams"])]
    mapping: Option<PathBuf>,
    /// A robot's URDF alone, made into a package in the data directory
    /// that receives its ROS 2 joint states on `/joint_states`.
    #[arg(long, value_name = "FILE", env = "KAPTO_URDF")]
    urdf: Option<PathBuf>,
    /// Where the URDF's `package://` meshes are looked for besides the
    /// folders above it: folders separated by `:`.
    #[arg(
        long,
        value_name = "FOLDERS",
        env = "KAPTO_MESH_PATH",
        value_delimiter = ':'
    )]
    mesh_path: Vec<PathBuf>,
}

impl ServeArgs {
    /// The robot as the package `package` (an ID or a folder), as
    /// `--package` gives it.
    pub(crate) fn package(package: &str) -> Self {
        Self {
            package: Some(package.to_owned()),
            robot: None,
            streams: None,
            mapping: None,
            urdf: None,
            mesh_path: Vec::new(),
        }
    }
}

/// The robot's files serve runs with.
pub(crate) struct RobotFiles {
    /// Its URDF.
    pub(crate) robot: PathBuf,
    /// Its streams.toml.
    pub(crate) streams: PathBuf,
    /// Its mapping.toml.
    pub(crate) mapping: PathBuf,
}

impl RobotFiles {
    fn of(package: &Package) -> Self {
        Self {
            robot: package.urdf(),
            streams: package.streams(),
            mapping: package.mapping(),
        }
    }
}

pub(crate) fn serve(flags: &SettingFlags, args: &ServeArgs) -> ExitCode {
    let served = crate::config::load(flags).and_then(|(_, deployment)| {
        let given = chosen(
            args,
            &deployment.packages_dir.value,
            &deployment.data_dir.value,
        );
        run(flags, given)
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(errors) => {
            let reports: Vec<String> = errors.iter().map(KaptoError::report).collect();
            say!("{}", reports.join("\n\n"));
            ExitCode::FAILURE
        }
    }
}

/// The robot to serve, as it was given: a package by ID or folder, its
/// three files, a URDF made into a package in `data`, or else the one
/// package in `packages`.
pub(crate) fn chosen(args: &ServeArgs, packages: &Path, data: &Path) -> Outcome<RobotFiles> {
    let ways: Vec<&str> = [
        args.package
            .as_ref()
            .map(|_| "a package (`--package` or `KAPTO_ROBOT`)"),
        args.robot
            .as_ref()
            .map(|_| "its files (`--robot`, `--streams`, `--mapping`)"),
        args.urdf
            .as_ref()
            .map(|_| "a URDF (`--urdf` or `KAPTO_URDF`)"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if ways.len() > 1 {
        return Err(vec![
            KaptoError::new(ErrorCode::ConfigRobotAmbiguous)
                .detail(format!("the robot was given as {}", ways.join(" and as "))),
        ]);
    }
    if let Some(wanted) = &args.package {
        let folder = match Description::named(packages, wanted) {
            Some(description) => description.made(&args.mesh_path, data)?,
            None => crate::package::find_in(packages, wanted)?,
        };
        return Ok(RobotFiles::of(&load_package(&folder)?));
    }
    // The three files are given together or not at all, as the arguments
    // require.
    if let (Some(robot), Some(streams), Some(mapping)) = (&args.robot, &args.streams, &args.mapping)
    {
        return Ok(RobotFiles {
            robot: robot.clone(),
            streams: streams.clone(),
            mapping: mapping.clone(),
        });
    }
    if let Some(urdf) = &args.urdf {
        let folder = crate::package::made_from_urdf(urdf, &args.mesh_path, data)?;
        return Ok(RobotFiles::of(&load_package(&folder)?));
    }
    let (mut found, mut errors) = discover(packages);
    let mut descriptions = Description::all(packages);
    // A package made from a description is the description's, not one
    // more to choose from: the data directory may be the packages folder.
    if !descriptions.is_empty() {
        found.retain(|package| !made_by_kapto(package));
    }
    match (found.len(), descriptions.len()) {
        (1, 0) => Ok(RobotFiles::of(&found.remove(0))),
        (0, 1) => {
            let folder = descriptions.remove(0).made(&args.mesh_path, data)?;
            Ok(RobotFiles::of(&load_package(&folder)?))
        }
        (0, 0) => {
            errors.insert(
                0,
                KaptoError::new(ErrorCode::PackageNotFound).detail(format!(
                    "no robot was given (`--package` or `KAPTO_ROBOT`, `--urdf` or `KAPTO_URDF`, or `--robot`, `--streams` and `--mapping`), and there is no package or robot description in {} to serve",
                    packages.display()
                )),
            );
            Err(errors)
        }
        _ => {
            let ids: Vec<String> = found
                .iter()
                .map(|package| package.manifest.id.clone())
                .chain(descriptions.iter().map(|description| {
                    description
                        .folder
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }))
                .collect();
            Err(vec![
                KaptoError::new(ErrorCode::ConfigRobotAmbiguous).detail(format!(
                    "no robot was given, and {} holds {} packages: {}",
                    packages.display(),
                    ids.len(),
                    ids.join(", ")
                )),
            ])
        }
    }
}

/// Whether `package` is one Kapto made from a URDF, which keeps what it
/// was made from beside it.
fn made_by_kapto(package: &Package) -> bool {
    package.folder.file_name().is_some_and(|name| {
        package
            .folder
            .with_file_name(format!("{}.source", name.to_string_lossy()))
            .is_file()
    })
}

/// Whether this Kapto can receive every stream `declarations` declares: a
/// ROS 2 topic needs a Kapto built with ROS 2.
fn receivable(declarations: &[StreamDeclaration]) -> Outcome<()> {
    let topics = declarations
        .iter()
        .filter(|stream| stream.ros2.is_some())
        .count();
    if cfg!(feature = "ros2") || topics == 0 {
        return Ok(());
    }
    Err(vec![
        KaptoError::new(ErrorCode::TransportRos2NotBuilt).detail(format!(
            "{}; or have the robot send them over UDP or TCP, declared in its package's `streams.toml`",
            ros2_topics_said(topics)
        )),
    ])
}

/// How many of the streams are ROS 2 topics, which a Kapto built without
/// ROS 2 can't subscribe to, said.
pub(crate) fn ros2_topics_said(topics: usize) -> String {
    if topics == 1 {
        "1 of the streams is a ROS 2 topic, which this Kapto can't subscribe to".to_owned()
    } else {
        format!("{topics} of the streams are ROS 2 topics, which this Kapto can't subscribe to")
    }
}

/// The robot and its streams as the API shows them, and the robot as the
/// web UI draws it, from the files serve was given.
fn robot(
    args: &RobotFiles,
    packages: &Path,
    config_folder: &Path,
) -> Outcome<(Arc<RobotOverview>, Arc<Scene>, Layouts)> {
    let prepared = prepare(&args.robot, &args.streams, &args.mapping, packages)?;
    let package = crate::record::loaded_package(&args.streams);
    let mut overview = overview(
        &prepared,
        [&args.robot, &args.streams, &args.mapping],
        package.as_ref(),
    );
    // A default saved for the package comes before its own layout.
    let declared = Declared::new(Some(&prepared.robot), &prepared.streams, &prepared.mapping);
    let id = package.as_ref().map(|package| package.manifest.id.as_str());
    let (layouts, problems) = Layouts::load(config_folder, id, declared, overview.layout.clone());
    overview
        .warnings
        .extend(problems.iter().map(ApiError::from));
    if let Some(layout) = layouts.current() {
        overview.layout = layout;
    }
    Ok((
        Arc::new(overview),
        Arc::new(Scene::of(&prepared.robot)),
        layouts,
    ))
}

/// Lints the package `files` come from, if they come from one, saying its
/// report once as `kapto package lint` would when it found anything.
fn say_lint(files: &RobotFiles, packages: &Path) {
    let Some(package) = crate::record::loaded_package(&files.streams) else {
        return;
    };
    // `package://` paths are looked up among the packages, and next to
    // this one, as `kapto package lint` does.
    let mut search = vec![packages.to_path_buf()];
    search.extend(package.folder.parent().map(Path::to_path_buf));
    let report = kapto_robot::lint(&package.folder, &search);
    if !report.findings.is_empty() {
        say!(
            "The robot's package, checked as `kapto package lint` checks it:\n{}",
            report.to_text()
        );
    }
}

/// The robot serve runs with, and the robot as the API shows it and the
/// web UI draws it; or none, when it can't be served, and the reasons as
/// the API shows them, said once here. Checked here once, rather than by
/// children that would fail and be restarted over and over. `previewing`,
/// as `kapto package preview` does, its streams needn't be receivable here.
pub(crate) fn served(
    given: Outcome<RobotFiles>,
    deployment: &DeploymentConfig,
    config_folder: &Path,
    previewing: bool,
) -> (
    Option<RobotFiles>,
    (Arc<RobotOverview>, Arc<Scene>, Layouts),
) {
    if let Ok(files) = &given {
        say_lint(files, &deployment.packages_dir.value);
    }
    let served = given.and_then(|files| {
        let (declarations, _) = load_plan(&files.streams, &RecordSettings::of(deployment))?;
        if !previewing {
            receivable(&declarations)?;
        }
        let loaded = robot(&files, &deployment.packages_dir.value, config_folder)?;
        Ok((files, loaded))
    });
    match served {
        Ok((files, loaded)) => (Some(files), loaded),
        Err(errors) => {
            let reports: Vec<String> = errors.iter().map(KaptoError::report).collect();
            let said = if previewing {
                "The package can't be previewed: the page shows why, until this is fixed and the preview started again"
            } else {
                "The robot can't be served, so Kapto runs without it, receiving and recording nothing, until this is fixed and serve restarted"
            };
            say!("{said}:\n\n{}\n", reports.join("\n\n"));
            let overview = RobotOverview {
                errors: errors.iter().map(ApiError::from).collect(),
                ..RobotOverview::default()
            };
            let (layouts, _) = Layouts::load(
                config_folder,
                None,
                Declared::default(),
                overview.layout.clone(),
            );
            (
                None,
                (Arc::new(overview), Arc::new(Scene::default()), layouts),
            )
        }
    }
}

/// Runs Kapto until SIGINT or SIGTERM, with the robot `given`, or the
/// reasons it can't be served: then without one, saying why, until it is
/// fixed and serve restarted.
pub(crate) fn run(flags: &SettingFlags, given: Outcome<RobotFiles>) -> Outcome<()> {
    let (file, deployment) = crate::config::load(flags)?;
    // Before anything touches the data directory, held until serve returns.
    let _data_dir = DataDirLock::take(&deployment.data_dir.value).map_err(|error| vec![error])?;
    let settings = Arc::new(crate::config::overview(&file, &deployment));
    let config_folder = crate::config::config_folder(flags);
    let (args, (robot, scene, layouts)) = served(given, &deployment, &config_folder, false);
    let args = args.as_ref();
    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&shutdown)).map_err(|error| {
            vec![
                KaptoError::new(ErrorCode::CaptureThreadFailed)
                    .detail(format!("can't handle signal {signal}: {error}")),
            ]
        })?;
    }

    // The API's address is taken before anything starts, so a port in use
    // is reported at once.
    let address = SocketAddr::new(deployment.server_bind.value, deployment.server_port.value);
    let api_listener = TcpListener::bind(address).map_err(|error| {
        vec![
            KaptoError::new(ErrorCode::ServerListenFailed)
                .detail(error.to_string())
                .context("address", address.to_string()),
        ]
    })?;
    let program = std::env::current_exe().map_err(|error| {
        vec![
            KaptoError::new(ErrorCode::ServerChildFailed)
                .detail(format!("can't find the kapto binary to start: {error}")),
        ]
    })?;
    // The job socket listens until serve returns, when dropping it removes
    // the socket.
    let (store, _jobs) = open_state(&deployment)?;
    let started: &[&str] = if args.is_some() { &CHILDREN } else { &[WORKER] };
    let processes = Arc::new(Processes::new("serve", started));
    let announcements = CaptureAnnouncements::default();
    let running = start_children(
        &program,
        flags,
        args,
        &deployment,
        (&shutdown, &processes, &announcements, &store),
    )?;
    let state = ApiState {
        processes: Arc::clone(&processes),
        robot,
        scene,
        layouts,
        settings,
        config_folder,
        package: args
            .and_then(|args| crate::record::loaded_package(&args.streams))
            .map(|package| package.manifest.id),
        bind: deployment.server_bind.value,
        control_socket: deployment.control_socket.value.clone(),
        data_dir: deployment.data_dir.value.clone(),
        store,
        viewer_stream_port: deployment.viewer_stream_port.value,
        announcements,
        capture_status: StatusPoller::default(),
        disk_limits: disk_limits(&deployment),
        destinations: deployment.upload_destinations.clone(),
        preview: None,
    };
    let api_stop = Arc::new(AtomicBool::new(false));
    let api = thread::Builder::new().name("srv-api".into()).spawn({
        let api_stop = Arc::clone(&api_stop);
        move || api::run(api_listener, state, &api_stop)
    });
    let api = match api {
        Ok(api) => api,
        Err(error) => {
            running.stop();
            return Err(vec![
                KaptoError::new(ErrorCode::ServerListenFailed).detail(error.to_string()),
            ]);
        }
    };
    // Listening on every address (as in a container) is reached on this
    // machine as localhost.
    let host = if deployment.server_bind.value.is_unspecified() {
        "localhost".to_owned()
    } else {
        deployment.server_bind.value.to_string()
    };
    say!(
        "Kapto is running: http://{host}:{}  (API under /api). Ctrl-C stops.",
        deployment.server_port.value
    );
    while !shutdown.load(Ordering::Relaxed) && !api.is_finished() {
        thread::sleep(Duration::from_millis(100));
    }
    say!("Stopping…");
    // The processes first, so capture has its whole stop grace to finalise
    // an episode, whatever the API's clients do; the API then has a moment
    // to finish what is open (`api::DRAIN`).
    running.stop();
    api_stop.store(true, Ordering::Relaxed);
    let served = api.join();
    if let Ok(Err(error)) = served {
        return Err(vec![
            KaptoError::new(ErrorCode::ServerListenFailed)
                .detail(format!("the API stopped: {error}")),
        ]);
    }
    say!("Stopped.");
    Ok(())
}

/// Opens `kapto.db`, with its episode index rebuilt and the jobs left
/// running when serve or the worker last stopped queued again (up to the
/// attempts allowed), and listens for the worker.
fn open_state(deployment: &DeploymentConfig) -> Outcome<(Writer, JobServer)> {
    let data_dir = &deployment.data_dir.value;
    let max_attempts = deployment.worker_max_attempts.value;
    let store = index::open(data_dir).map_err(|error| vec![error])?;
    // Whatever a crash left in the bin unrecorded is recorded, so nothing
    // in it is ever forgotten.
    episode_bin::reconcile(data_dir, &store, ClockSample::now().utc_ns)
        .map_err(|error| vec![error])?;
    let requeued = store
        .requeue_interrupted(max_attempts)
        .map_err(|error| vec![error])?;
    if requeued.queued + requeued.failed > 0 {
        say!(
            "[serve] {} interrupted jobs queued again, {} failed after {max_attempts} attempts",
            requeued.queued,
            requeued.failed
        );
    }
    // Episodes are queued for upload only where there is somewhere to
    // upload them, each destination taking them as its own `when` says.
    let uploads = (!deployment.upload_destinations.is_empty()).then(|| Uploads {
        destinations: deployment
            .upload_destinations
            .iter()
            .map(|destination| Destination {
                name: destination.name.clone(),
                when: destination.settings.when.value,
                retry_failed_after: destination.settings.retry_failed_after.value,
            })
            .collect(),
        data_dir: data_dir.clone(),
        retention: Retention {
            delete_local: deployment.upload.delete_local.value,
            min_verified_destinations: deployment.upload.min_verified_destinations.value,
            free_below_bytes: deployment.disk_warn_below_mib.value.saturating_mul(1 << 20),
        },
    });
    let jobs = JobServer::listen_with_uploads(&data_dir.join(JOB_SOCKET), store.clone(), uploads)
        .map_err(|error| vec![error])?;
    jobs.empty_bin_by(Bin {
        data_dir: data_dir.clone(),
        keep: Duration::from_secs(u64::from(deployment.bin_keep_days.value) * 86_400),
        free_below_bytes: deployment.disk_warn_below_mib.value.saturating_mul(1 << 20),
    });
    Ok((store, jobs))
}

/// The supervised processes, the connection that tells capture serve is
/// there, and the sampling of what each process costs.
struct Running {
    supervisor: Supervisor,
    /// Set while the watch, the sampling and the relay run.
    watching: Arc<AtomicBool>,
    threads: [thread::JoinHandle<()>; 4],
}

impl Running {
    fn stop(self) {
        self.supervisor.stop();
        self.watching.store(false, Ordering::Relaxed);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

/// Starts capture and the viewer bridge, waits until capture answers, and
/// starts watching over it, sampling what each process costs, passing on
/// what capture announces and indexing the episodes it finalises.
fn start_children(
    program: &Path,
    flags: &SettingFlags,
    args: Option<&RobotFiles>,
    deployment: &DeploymentConfig,
    (shutdown, processes, announcements, store): (
        &AtomicBool,
        &Arc<Processes>,
        &CaptureAnnouncements,
        &Writer,
    ),
) -> Outcome<Running> {
    let children = children(
        program,
        flags,
        args,
        (
            deployment.capture_stop_grace.value,
            deployment.viewer_stop_grace.value,
        ),
    );
    let policy = RestartPolicy {
        initial_delay: deployment.restart_delay.value,
        max_delay: deployment.restart_max_delay.value,
        stable_after: deployment.stable_after.value,
    };
    let listener: Listener = Arc::new({
        let processes = Arc::clone(processes);
        move |event: Event| {
            processes.record(&event);
            report(event);
        }
    });
    let supervisor = Supervisor::start(children, policy, &listener).map_err(|error| {
        vec![KaptoError::new(ErrorCode::ServerChildFailed).detail(error.to_string())]
    })?;
    if args.is_some()
        && let Err(error) = greet_capture(&deployment.control_socket.value, shutdown)
    {
        supervisor.stop();
        return Err(vec![error]);
    }
    let watching = Arc::new(AtomicBool::new(true));
    let watch = thread::Builder::new().name("srv-watch".into()).spawn({
        let socket = deployment.control_socket.value.clone();
        let watching = Arc::clone(&watching);
        move || watch_over_capture(&socket, &watching)
    });
    let stats = thread::Builder::new().name("srv-stats".into()).spawn({
        let (processes, watching) = (Arc::clone(processes), Arc::clone(&watching));
        move || sample_while(&processes, &watching)
    });
    let relay = thread::Builder::new().name("srv-announce".into()).spawn({
        let socket = deployment.control_socket.value.clone();
        let (announcements, watching) = (announcements.clone(), Arc::clone(&watching));
        move || announcements.relay_while(&socket, &watching)
    });
    let indexing = thread::Builder::new().name("srv-index".into()).spawn({
        let (store, data_dir) = (store.clone(), deployment.data_dir.value.clone());
        let (announced, listening) = (announcements.subscribe(), announcements.listening());
        let watching = Arc::clone(&watching);
        move || index::keep_up_to_date(&store, &data_dir, announced, &listening, &watching)
    });
    match (watch, stats, relay, indexing) {
        (Ok(watch), Ok(stats), Ok(relay), Ok(indexing)) => Ok(Running {
            supervisor,
            watching,
            threads: [watch, stats, relay, indexing],
        }),
        (watch, stats, relay, indexing) => {
            watching.store(false, Ordering::Relaxed);
            supervisor.stop();
            let error = [watch.err(), stats.err(), relay.err(), indexing.err()]
                .into_iter()
                .flatten()
                .next();
            Err(vec![KaptoError::new(ErrorCode::ServerChildFailed).detail(
                error.map_or_else(
                    || "a thread didn't start".to_owned(),
                    |error| error.to_string(),
                ),
            )])
        }
    }
}

/// The capture process and the viewer bridge, each with the same settings
/// as this process, and how long each may take to stop.
fn children(
    program: &Path,
    flags: &SettingFlags,
    args: Option<&RobotFiles>,
    (capture_stop_grace, bridge_stop_grace): (Duration, Duration),
) -> Vec<ChildSpec> {
    let settings = flags.to_args();
    // Each ends with serve, even killed: capture once it records nothing
    // (see `parent`).
    let parent: Vec<std::ffi::OsString> =
        vec!["--parent".into(), std::process::id().to_string().into()];
    let child = |name: &str, own: Vec<std::ffi::OsString>, stop_grace| ChildSpec {
        name: name.into(),
        program: program.to_path_buf(),
        args: own.into_iter().chain(settings.iter().cloned()).collect(),
        stop_grace,
    };
    // Without a robot to serve, only the worker: capture and the bridge
    // would end at once, and be started again over and over.
    let robot = args.map(|args| {
        [
            child(
                CAPTURE,
                vec![
                    "capture".into(),
                    "--streams".into(),
                    args.streams.clone().into(),
                    "--mapping".into(),
                    args.mapping.clone().into(),
                ]
                .into_iter()
                .chain(parent.iter().cloned())
                .collect(),
                capture_stop_grace,
            ),
            child(
                VIZ_BRIDGE,
                vec![
                    "viz-bridge".into(),
                    "--robot".into(),
                    args.robot.clone().into(),
                    "--streams".into(),
                    args.streams.clone().into(),
                    "--mapping".into(),
                    args.mapping.clone().into(),
                ]
                .into_iter()
                .chain(parent.iter().cloned())
                .collect(),
                bridge_stop_grace,
            ),
        ]
    });
    robot
        .into_iter()
        .flatten()
        .chain(std::iter::once(child(
            WORKER,
            std::iter::once("worker".into())
                .chain(parent.iter().cloned())
                .collect(),
            WORKER_STOP_GRACE,
        )))
        .collect()
}

/// Waits until the capture process answers on its control socket, which
/// also checks that it speaks this binary's protocol version.
fn greet_capture(socket: &Path, shutdown: &AtomicBool) -> Result<(), KaptoError> {
    let deadline = Instant::now() + CAPTURE_START_TIMEOUT;
    loop {
        match ControlClient::connect(socket, CAPTURE_HELLO_TIMEOUT) {
            Ok(_) => return Ok(()),
            // Busy, it answers others: soon this one too.
            Err(error)
                if matches!(
                    error.code(),
                    ErrorCode::CaptureControlUnreachable | ErrorCode::CaptureControlBusy
                ) =>
            {
                if Instant::now() >= deadline || shutdown.load(Ordering::Relaxed) {
                    return Err(KaptoError::new(ErrorCode::ServerChildFailed)
                        .detail(format!(
                            "the capture process didn't answer within {} s",
                            CAPTURE_START_TIMEOUT.as_secs()
                        ))
                        .context("socket", socket.display().to_string()));
                }
                thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Keeps a supervising connection to capture until `watching` turns false,
/// connecting again whenever capture was restarted or didn't answer.
fn watch_over_capture(socket: &Path, watching: &AtomicBool) {
    let mut connection: Option<ControlClient> = None;
    while watching.load(Ordering::Relaxed) {
        let client = match connection.take() {
            Some(client) => Some(client),
            None => ControlClient::connect(socket, SIGN_TIMEOUT).ok(),
        };
        connection =
            client.and_then(|mut client| client.ask(&Request::Supervise).is_ok().then_some(client));
        let next = Instant::now() + SIGN_OF_LIFE;
        while watching.load(Ordering::Relaxed) && Instant::now() < next {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn report(event: Event) {
    match event {
        Event::Started { name, pid } => say!("[serve] started {name} (pid {pid})"),
        Event::Restarting {
            name,
            reason,
            delay,
        } => say!(
            "[serve] {name} ended ({reason}); starting it again in {} s",
            delay.as_secs_f32()
        ),
        Event::Stopped { name, killed: true } => {
            say!("[serve] {name} didn't stop in time and was killed");
        }
        Event::Stopped { name, .. } => say!("[serve] {name} stopped"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ros_2_topics_a_kapto_without_ros_2_cant_take_are_counted_in_words() {
        assert_eq!(
            ros2_topics_said(1),
            "1 of the streams is a ROS 2 topic, which this Kapto can't subscribe to"
        );
        assert_eq!(
            ros2_topics_said(3),
            "3 of the streams are ROS 2 topics, which this Kapto can't subscribe to"
        );
    }
}
