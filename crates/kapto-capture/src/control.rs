// SPDX-License-Identifier: Apache-2.0

//! Controlling a running capture process: start, stop and abort episodes,
//! ask what it is doing.
//!
//! The capture process listens on a Unix stream socket. Each request and
//! each response is one line of JSON. A connection begins with `hello`,
//! carrying the protocol version; a different version is refused, so a
//! server and a capture process from different releases never misread each
//! other. Then any number of `status`, `start`, `stop` and `abort` requests
//! follow, each answered in turn.
//!
//! A connection that sends `watch` is told, as it happens, each time an
//! episode starts and ends ([`Announcement`]), so a watcher never misses an
//! episode shorter than it would poll. It receives only that from then on.
//! The capture process hands each announcement to a thread of its own,
//! which writes it to every watcher: recording never waits on a slow one.
//! Each episode recovered when the capture process started is also told to
//! every watcher that connects later, first, so one that connects after it
//! was recovered still hears of it.
//!
//! `kapto serve` keeps one connection open on which it sends `supervise`
//! several times a second as a sign of life. The capture process knows how
//! long ago a supervisor last gave one ([`ControlServer::unsupervised_for`])
//! and finalises an episode that has gone unsupervised too long: a serve
//! that crashed closes its connection, one that hangs or is stopped falls
//! silent, and both are missed alike.
//!
//! Each connection is answered on a thread of its own, at most
//! `capture.control_max_connections` at once: only the server and the
//! command line connect, and the bound keeps capture's declared memory
//! finite. One more is answered with `capture.control_busy` and closed.
//!
//! ```text
//! → {"command":"hello","version":1}
//! ← {"hello":{"version":1,"kapto":"0.1.0"}}
//! → {"command":"start"}
//! ← {"started":{"episode":"20260310T120000.000Z-1a2b3c4d"}}
//! ```

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kapto_core::sync::lock;
use kapto_core::{ErrorCode, KaptoError};
use kapto_store::{Event, Phase, Preflight, SessionProfile, SessionTask};
use serde::{Deserialize, Serialize};

use crate::tap::prepare_socket_path;

/// The protocol version this code speaks.
pub const PROTOCOL_VERSION: u32 = 1;

/// How long a client waits for the capture process's answer to an order:
/// a stop answers once the episode is finalised, after the longest
/// post-roll (a minute at most) and the writing and syncing of its files
/// (up to a minute more on a slow disk).
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(120);

/// The longest request line accepted, so a stuck or hostile client can't
/// make the capture process buffer without end.
const MAX_LINE_BYTES: usize = 4096;

/// What a client asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    /// The first request on every connection.
    Hello {
        /// The client's protocol version.
        version: u32,
    },
    /// What the capture process is doing.
    Status,
    /// Start recording an episode.
    Start {
        /// Stop by itself after this many seconds; without it, records until
        /// asked to stop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_s: Option<u32>,
        /// The session profile to record it with, as read when asked, and
        /// the robot package it records: it is refused unless that is the
        /// package capture records.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<Box<ChosenProfile>>,
        /// The task to record it for, as read when asked.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<Box<SessionTask>>,
        /// The cause codes of failed pre-flight checks to record despite:
        /// without them, a failed check refuses the start. The episode says
        /// which checks were waived.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        waive: Vec<String>,
        /// What whoever starts it runs it with, e.g. a simulation's scene
        /// and seed: kept in the episode, names and texts as given.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        run: BTreeMap<String, String>,
    },
    /// Stop recording and finalise the episode.
    Stop,
    /// Stop recording and discard the episode: nothing of it is kept.
    Abort,
    /// The supervisor watches over the capture process for as long as this
    /// connection stays open. Sent again as a sign of life.
    Supervise,
    /// Tell this connection each time an episode starts and ends, as it
    /// happens. It receives only announcements from then on.
    Watch,
    /// Check again whether this machine can record what the robot sends:
    /// watch the streams for `capture.preflight_window` and test the disk.
    /// Answered once done; refused while an episode is recorded.
    Preflight,
    /// Something happened: during an episode it is written into the
    /// recording, and every watcher is told either way.
    Event(Box<NewEvent>),
}

/// An event as a client sends it: everything but its moment, which is now
/// unless given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewEvent {
    /// What happened: dotted lowercase words, not beginning `kapto.`.
    pub kind: String,
    /// When, in UTC nanoseconds; when the capture process takes it if not
    /// given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_utc_ns: Option<i64>,
    /// When a whole stretch ended; only for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_utc_ns: Option<i64>,
    /// A moment, the beginning or end of a stretch, or a whole stretch.
    #[serde(default)]
    pub phase: Phase,
    /// Pairs a beginning with its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Where it comes from: `page`, `api`, `cli` or `robot:<stream>`.
    pub source: String,
    /// What someone said about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// More about it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, String>,
}

impl NewEvent {
    /// The event, at its moment or at `now_utc_ns`.
    #[must_use]
    pub fn at(self, now_utc_ns: i64) -> Event {
        Event {
            kind: self.kind,
            at_utc_ns: self.at_utc_ns.unwrap_or(now_utc_ns),
            until_utc_ns: self.until_utc_ns,
            phase: self.phase,
            id: self.id,
            source: self.source,
            text: self.text,
            attributes: self.attributes,
        }
    }
}

/// What the capture process answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Response {
    /// The answer to `hello`.
    Hello {
        /// The capture process's protocol version.
        version: u32,
        /// Its Kapto version.
        kapto: String,
    },
    /// The answer to `status`.
    Status(Status),
    /// An episode has started.
    Started {
        /// Its ID.
        episode: String,
    },
    /// The episode has been finalised.
    Stopped {
        /// Its ID.
        episode: String,
        /// Its folder.
        folder: String,
    },
    /// The episode has been discarded.
    Aborted {
        /// Its ID.
        episode: String,
    },
    /// The answer to `supervise`.
    Supervised,
    /// The answer to `watch`; announcements follow.
    Watching,
    /// Something that happened, sent to every connection that asked to
    /// `watch`.
    Announced(Announcement),
    /// The answer to `preflight`: each check's result.
    Preflight(Preflight),
    /// The answer to `event`: the event as kept, and whether it was written
    /// into an episode's recording (only while one is recorded).
    Noted {
        /// The event, with its moment.
        event: Box<Event>,
        /// The episode it was recorded in, if one was being recorded.
        episode: Option<String>,
    },
    /// The request was refused or failed.
    Error {
        /// The cause code.
        code: String,
        /// What happened: the code's summary and the specifics.
        message: String,
    },
}

impl Response {
    /// The response reporting `error`.
    #[must_use]
    pub fn error(error: &KaptoError) -> Self {
        Self::Error {
            code: error.code().id().to_owned(),
            message: error.message(),
        }
    }
}

/// What a watching connection is told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Announcement {
    /// An episode started being recorded.
    EpisodeStarted {
        /// Its ID.
        episode: String,
    },
    /// The episode being recorded ended.
    EpisodeEnded {
        /// Its ID.
        episode: String,
        /// Whether it was finalised; `false` if it was aborted or failed.
        finalised: bool,
    },
    /// An episode that recording left unfinished, by a crash, a kill or a
    /// power cut, was finalised when the capture process started. Its
    /// `episode.json` says whether any of it was lost. Told to every
    /// watcher, those connecting later included.
    EpisodeRecovered {
        /// Its ID.
        episode: String,
    },
    /// Something happened: an event, as kept. Told as it happens, recorded
    /// or not.
    EventNoted {
        /// The event.
        happened: Box<Event>,
        /// The episode it was recorded in, if one was being recorded.
        episode: Option<String>,
    },
}

impl Announcement {
    /// Whether every watcher connecting later is told it too: what was
    /// recovered happened before anyone could be watching.
    fn lasts(&self) -> bool {
        matches!(self, Self::EpisodeRecovered { .. })
    }
}

/// A session profile chosen for an episode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChosenProfile {
    /// The ID of the robot package it records.
    pub package: String,
    /// What it says, kept in the episode.
    pub profile: SessionProfile,
}

/// What the capture process is doing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// The episode being recorded, if one is.
    pub episode: Option<String>,
    /// Seconds since the episode started, or since receiving started while
    /// none is recorded.
    pub seconds: u64,
    /// Each stream's counts over the same time.
    pub streams: Vec<StreamStatus>,
    /// Pre-flight's latest run, once one has ended; while an episode is
    /// recorded, the run it keeps, with the checks it waived. Older capture
    /// processes leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preflight: Option<Preflight>,
    /// The episode being closed, if one is: stopped, and not yet
    /// finalised. Older capture processes leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closing: Option<String>,
}

/// One stream's counts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamStatus {
    /// The stream's ID.
    pub stream: String,
    /// Messages received.
    pub received: u64,
    /// Messages written to the episode; zero while none is recorded.
    pub written: u64,
    /// Messages Kapto discarded.
    pub dropped_by_us: u64,
    /// Messages the source sent that never arrived.
    pub lost_upstream: u64,
    /// The newest decoded values, field after field, array elements in
    /// order, if the live view decoded any. Older capture processes leave
    /// it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<f64>>,
    /// How long ago those values were decoded, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values_age_ms: Option<u64>,
    /// For a camera, what became of its frames on their way to the live
    /// view. Older capture processes leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_view: Option<LiveViewCounts>,
}

/// What became of a camera's frames on their way to the live view, since
/// the capture process started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveViewCounts {
    /// Frames offered: each camera's newest, at most `viewer.camera_max_fps`
    /// a second, and no more often than the viewer bridge asked for.
    pub offered: u64,
    /// Offered frames skipped because the live view held every slot.
    pub skipped: u64,
    /// Frames replaced by newer ones before they could be sent.
    pub superseded: u64,
    /// Frames not sent because no viewer bridge was listening.
    pub not_sent: u64,
    /// Frames the viewer bridge took.
    pub sent: u64,
}

/// A request waiting for the capture process's answer.
#[derive(Debug)]
pub struct Pending {
    /// The request.
    pub request: Request,
    reply: Sender<Response>,
}

impl Pending {
    /// Answers the request. A client that has gone away misses the answer;
    /// that changes nothing here.
    pub fn answer(self, response: Response) {
        let _ = self.reply.send(response);
    }
}

/// The capture process's end: listens on the control socket and hands each
/// request after `hello` to whoever polls [`ControlServer::pending`]. The
/// socket file is removed when it is dropped.
#[derive(Debug)]
pub struct ControlServer {
    requests: Receiver<Pending>,
    path: PathBuf,
    supervision: Arc<Supervision>,
    announcer: Announcer,
}

/// Tells every watching connection what happened, from any thread.
#[derive(Clone, Debug)]
pub struct Announcer {
    announcements: Sender<(u64, Announcement)>,
    made: Arc<AtomicU64>,
}

impl Announcer {
    /// Tells every watching connection what happened. Never waits: a
    /// thread of its own does the writing.
    pub fn announce(&self, announcement: Announcement) {
        // Numbered as it is made, so the announcing thread, which may still
        // be telling earlier ones, knows which watchers it came after.
        let number = self.made.fetch_add(1, Ordering::Relaxed);
        // Gone only with the process's end, when nobody is left to tell.
        let _ = self.announcements.send((number, announcement));
    }
}

/// The connections that asked to `watch`, and what each one connecting
/// later is told first, with how many announcements have been made.
#[derive(Debug, Default)]
struct Watchers {
    watching: Mutex<Watching>,
    made: Arc<AtomicU64>,
}

#[derive(Debug, Default)]
struct Watching {
    connections: Vec<Watcher>,
    lasting: Vec<Announcement>,
}

/// A watching connection, and the number of the first announcement made
/// after it asked to watch: it is told that one on.
#[derive(Debug)]
struct Watcher {
    connection: UnixStream,
    from: u64,
}

/// How long the announcing thread waits on one watcher before giving it up.
const WATCHER_TIMEOUT: Duration = Duration::from_secs(1);

/// When a supervisor last gave a sign of life: sent `supervise`, or closed
/// its connection, being there until then. `None` until one ever did.
#[derive(Debug, Default)]
struct Supervision {
    last: Mutex<Option<Instant>>,
}

impl Supervision {
    fn sign(&self) {
        *lock(&self.last) = Some(Instant::now());
    }
}

/// Held by a supervisor's connection: its end, however it ends, is its
/// last sign of life.
struct Supervising(Arc<Supervision>);

impl Drop for Supervising {
    fn drop(&mut self) {
        self.0.sign();
    }
}

/// Held by a connection being answered: its place among the
/// `capture.control_max_connections`, given back however it ends.
struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl ControlServer {
    /// Listens on `path`, replacing a socket left there by an earlier run
    /// that ended. A socket another process still answers on is left alone:
    /// replacing it would leave that process recording unreachable. At
    /// most `max_connections` are answered at once, each on a thread of its
    /// own; one more is answered with `capture.control_busy` and closed.
    ///
    /// # Errors
    ///
    /// `capture.already_running` if a process answers on `path`;
    /// `capture.control_socket_failed` if the path is too long for a Unix
    /// socket, is taken by a file that isn't a socket, or can't be bound.
    pub fn listen(path: &Path, max_connections: usize) -> Result<Self, KaptoError> {
        let failed = |detail: String| {
            KaptoError::new(ErrorCode::CaptureControlSocketFailed)
                .detail(detail)
                .context("socket", path.display().to_string())
        };
        // Asked before the socket is cleared away: one answering is no
        // leftover, but another capture still running.
        if let Ok(live) = UnixStream::connect(path) {
            return Err(already_running(path, &live));
        }
        prepare_socket_path(path, "capture.control_socket")
            .map_err(|error| failed(error.to_string()))?;
        let listener = UnixListener::bind(path).map_err(|error| failed(error.to_string()))?;
        let (sender, requests) = mpsc::channel();
        let supervision = Arc::new(Supervision::default());
        let watchers = Arc::new(Watchers::default());
        let made = Arc::clone(&watchers.made);
        let (announcements, announced) = mpsc::channel();
        crate::threads::named(crate::threads::Thread::ControlTell)
            .spawn({
                let watchers = Arc::clone(&watchers);
                move || tell(&announced, &watchers)
            })
            .map_err(|error| failed(error.to_string()))?;
        crate::threads::named(crate::threads::Thread::Control)
            .spawn({
                let supervision = Arc::clone(&supervision);
                move || {
                    let connections = (max_connections, &sender, &supervision, &watchers);
                    accept(&listener, connections);
                }
            })
            .map_err(|error| failed(error.to_string()))?;
        Ok(Self {
            requests,
            path: path.to_path_buf(),
            supervision,
            announcer: Announcer {
                announcements,
                made,
            },
        })
    }

    /// Tells every watching connection what happened. Never waits: a
    /// thread of its own does the writing.
    pub fn announce(&self, announcement: Announcement) {
        self.announcer.announce(announcement);
    }

    /// Tells the watchers from another thread.
    #[must_use]
    pub fn announcer(&self) -> Announcer {
        self.announcer.clone()
    }

    /// How long ago a supervisor last gave a sign of life: sent
    /// `supervise`, or closed its connection. An open connection that has
    /// fallen silent, its serve hung or stopped, is missed like a closed
    /// one. `None` if none ever was: a capture process run by hand has
    /// nobody to miss.
    pub fn unsupervised_for(&self) -> Option<Duration> {
        let last = lock(&self.supervision.last);
        last.map(|last| last.elapsed())
    }

    /// The requests received since the last call, oldest first. Never
    /// waits.
    pub fn pending(&self) -> impl Iterator<Item = Pending> + '_ {
        self.requests.try_iter()
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        // Nothing to do about a failure: the next run replaces the file.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What `accept` answers connections with: how many at most, where their
/// requests go, the supervision and the watchers.
type Connections<'a> = (
    usize,
    &'a Sender<Pending>,
    &'a Arc<Supervision>,
    &'a Arc<Watchers>,
);

fn accept(listener: &UnixListener, connections: Connections<'_>) {
    take(listener.incoming(), std::thread::sleep, connections);
}

/// The first wait after the control socket fails to take a connection.
const ACCEPT_RETRY_FIRST: Duration = Duration::from_millis(10);
/// The longest: still quick to answer once it can take one again.
const ACCEPT_RETRY_MOST: Duration = Duration::from_secs(1);

/// How long to wait after a failed accept that came `after` the last.
fn accept_retry(after: Option<Duration>) -> Duration {
    after.map_or(ACCEPT_RETRY_FIRST, |last| (last * 2).min(ACCEPT_RETRY_MOST))
}

/// Answers each of `incoming`, as [`accept`] does the listener's. One that
/// fails is waited after, longer and longer, rather than tried again at
/// once: the failure may last (too many files open), and the thread would
/// otherwise take a core from capture. Said once a run of failures.
fn take(
    incoming: impl Iterator<Item = io::Result<UnixStream>>,
    mut wait: impl FnMut(Duration),
    (max, requests, supervision, watchers): Connections<'_>,
) {
    let open = Arc::new(AtomicUsize::new(0));
    let mut retry = None;
    for connection in incoming {
        let connection = match connection {
            Ok(connection) => {
                retry = None;
                connection
            }
            Err(error) => {
                if retry.is_none() {
                    kapto_core::say!(
                        "{}",
                        KaptoError::new(ErrorCode::CaptureControlAcceptFailed)
                            .detail(error.to_string())
                            .report()
                    );
                }
                let next = accept_retry(retry);
                retry = Some(next);
                wait(next);
                continue;
            }
        };
        // Only this thread adds, so a place counted free is still free.
        if open.load(Ordering::Acquire) >= max {
            refuse_busy(connection, max);
            continue;
        }
        open.fetch_add(1, Ordering::AcqRel);
        let place = Place(Arc::clone(&open));
        let requests = requests.clone();
        let supervision = Arc::clone(supervision);
        let watchers = Arc::clone(watchers);
        // A thread per connection, so a slow client never holds up another.
        // Not started, the place is given back as the closure is dropped.
        let _ = crate::threads::named(crate::threads::Thread::ControlConn).spawn(move || {
            let _place = place;
            let _ = converse(connection, &requests, &supervision, &watchers);
        });
    }
}

/// Answers a connection beyond the `max` with `capture.control_busy` and
/// closes it, without a thread of its own: whatever the client sent is
/// read and discarded first, so it reads the error, not a reset.
fn refuse_busy(connection: UnixStream, max: usize) {
    let error = KaptoError::new(ErrorCode::CaptureControlBusy).detail(format!(
        "{max} control connections are open, the most capture.control_max_connections allows"
    ));
    let mut writer = connection;
    let _ = writer.set_write_timeout(Some(Duration::from_millis(100)));
    if send(&mut writer, &Response::error(&error)).is_err() {
        return;
    }
    if let Ok(reader) = writer.try_clone() {
        close_after_refusal(&mut BufReader::new(reader), &writer);
    }
}

/// Writes each announcement to every watcher that asked to watch before it
/// was made, dropping one that has gone or doesn't take it within
/// [`WATCHER_TIMEOUT`]. What lasts is told to every watcher, even one that
/// came while it was still waiting here: it wasn't yet among the lasting
/// ones that watcher was told first.
fn tell(announced: &Receiver<(u64, Announcement)>, watchers: &Watchers) {
    for (number, announcement) in announced {
        let mut watching = lock(&watchers.watching);
        watching.connections.retain_mut(|watcher| {
            (number < watcher.from && !announcement.lasts())
                || send(
                    &mut watcher.connection,
                    &Response::Announced(announcement.clone()),
                )
                .is_ok()
        });
        if announcement.lasts() {
            watching.lasting.push(announcement);
        }
    }
}

/// Answers one connection's requests until it closes. Ends on the first
/// error, after answering it.
fn converse(
    connection: UnixStream,
    requests: &Sender<Pending>,
    supervision: &Arc<Supervision>,
    watchers: &Watchers,
) -> io::Result<()> {
    let mut reader = BufReader::new(connection.try_clone()?);
    let mut writer = connection;
    let mut greeted = false;
    // Dropped when the connection ends, however it ends.
    let mut supervising = None;
    let mut line = String::new();
    loop {
        line.clear();
        let read = Read::take(&mut reader, MAX_LINE_BYTES as u64 + 1).read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        let request = if line.len() > MAX_LINE_BYTES {
            Err(invalid("the request is longer than 4096 bytes"))
        } else {
            serde_json::from_str::<Request>(&line).map_err(|error| invalid(&error.to_string()))
        };
        let (response, keep_going) = match request {
            Err(error) => (Response::error(&error), false),
            Ok(Request::Hello { version }) if version == PROTOCOL_VERSION => {
                greeted = true;
                (hello(), true)
            }
            Ok(Request::Hello { version }) => (Response::error(&version_mismatch(version)), false),
            Ok(_) if !greeted => (
                Response::error(&invalid("the first request must be `hello`")),
                false,
            ),
            // Answered here, so a sign of life never waits for the capture
            // process's own loop.
            Ok(Request::Supervise) => {
                supervision.sign();
                supervising.get_or_insert_with(|| Supervising(Arc::clone(supervision)));
                (Response::Supervised, true)
            }
            Ok(Request::Watch) => {
                writer.set_write_timeout(Some(WATCHER_TIMEOUT))?;
                // Answered, told what lasts and added under the lock the
                // announcing thread takes, so the answer comes first and
                // nothing is missed or told twice.
                let mut watching = lock(&watchers.watching);
                // Before the answer, under the lock: whatever is announced
                // once the client has its answer is told after this
                // connection is added, and nothing made before is.
                let from = watchers.made.load(Ordering::Relaxed);
                send(&mut writer, &Response::Watching)?;
                for announcement in &watching.lasting {
                    send(&mut writer, &Response::Announced(announcement.clone()))?;
                }
                watching.connections.push(Watcher {
                    connection: writer,
                    from,
                });
                drop(watching);
                // Only announcements from now on, written by their own
                // thread; whatever the client sends is ignored until it
                // closes, which drops it at the next announcement.
                return io::copy(&mut reader, &mut io::sink()).map(drop);
            }
            Ok(request) => {
                let (reply, answer) = mpsc::channel();
                if requests.send(Pending { request, reply }).is_err() {
                    return Ok(());
                }
                match answer.recv() {
                    Ok(response) => (response, true),
                    Err(_) => return Ok(()),
                }
            }
        };
        send(&mut writer, &response)?;
        if !keep_going {
            close_after_refusal(&mut reader, &writer);
            return Ok(());
        }
    }
}

/// Ends a connection after its refusal so the client reads the refusal and
/// then the end. Closing a Unix socket with unread data in it makes the
/// client's next read fail with a reset instead, which a client that sent
/// more than one request could take for a lost connection. Whatever it
/// already sent is read and discarded, up to a limit, so a client that
/// keeps sending can't hold the connection open.
fn close_after_refusal(reader: &mut BufReader<UnixStream>, writer: &UnixStream) {
    const LIMIT: u64 = 1024 * 1024;
    let _ = writer.shutdown(std::net::Shutdown::Write);
    let _ = writer.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = io::copy(&mut Read::take(reader, LIMIT), &mut io::sink());
}

/// What says another process answers on `path`, naming it where the
/// operating system tells who is at the other end of `live`.
fn already_running(path: &Path, live: &UnixStream) -> KaptoError {
    let detail = peer(live).map_or_else(
        || "another process answers on it".to_owned(),
        |pid| format!("process {pid} answers on it"),
    );
    KaptoError::new(ErrorCode::CaptureAlreadyRunning)
        .detail(detail)
        .context("socket", path.display().to_string())
}

/// The process at the other end of `connection`.
#[cfg(target_os = "linux")]
fn peer(connection: &UnixStream) -> Option<u32> {
    rustix::net::sockopt::socket_peercred(connection)
        .ok()
        .map(|credentials| credentials.pid.as_raw_nonzero().get().cast_unsigned())
}

/// Elsewhere the other end isn't asked: the message names no process.
#[cfg(not(target_os = "linux"))]
fn peer(_: &UnixStream) -> Option<u32> {
    None
}

fn hello() -> Response {
    Response::Hello {
        version: PROTOCOL_VERSION,
        kapto: env!("CARGO_PKG_VERSION").to_owned(),
    }
}

fn send(writer: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)
}

fn invalid(detail: &str) -> KaptoError {
    KaptoError::new(ErrorCode::CaptureControlInvalidRequest).detail(detail.to_owned())
}

fn version_mismatch(theirs: u32) -> KaptoError {
    KaptoError::new(ErrorCode::CaptureControlVersionMismatch).detail(format!(
        "the client speaks version {theirs}, this capture process version {PROTOCOL_VERSION}"
    ))
}

/// A client's end: a connection to a capture process, greeted.
#[derive(Debug)]
pub struct ControlClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl ControlClient {
    /// Connects to the capture process listening on `path` and says hello.
    /// Each request is written, and each answer waited for, within
    /// `timeout`.
    ///
    /// # Errors
    ///
    /// `capture.control_unreachable` if nothing listens there or it doesn't
    /// answer; `capture.control_version_mismatch` if it speaks another
    /// protocol version.
    pub fn connect(path: &Path, timeout: Duration) -> Result<Self, KaptoError> {
        let stream = UnixStream::connect(path).map_err(|error| {
            KaptoError::new(ErrorCode::CaptureControlUnreachable)
                .detail(error.to_string())
                .context("socket", path.display().to_string())
        })?;
        Self::greet(stream, timeout)
    }

    /// Says hello over `stream`, connected to a capture process by the
    /// caller, so it can tell from the connection's own error whether
    /// anything listens there. Each request is written, and each answer
    /// waited for, within `timeout`.
    ///
    /// # Errors
    ///
    /// `capture.control_unreachable` if it doesn't answer;
    /// `capture.control_version_mismatch` if it speaks another protocol
    /// version.
    pub fn greet(stream: UnixStream, timeout: Duration) -> Result<Self, KaptoError> {
        let unreachable = |error: io::Error| {
            KaptoError::new(ErrorCode::CaptureControlUnreachable).detail(error.to_string())
        };
        let writer = stream;
        writer
            .set_read_timeout(Some(timeout))
            .and_then(|()| writer.set_write_timeout(Some(timeout)))
            .map_err(unreachable)?;
        let reader = BufReader::new(writer.try_clone().map_err(unreachable)?);
        let mut client = Self { reader, writer };
        match client.ask(&Request::Hello {
            version: PROTOCOL_VERSION,
        })? {
            Response::Hello { .. } => Ok(client),
            other => Err(unexpected(&other)),
        }
    }

    /// Asks to be told each time an episode starts and ends, and returns
    /// the announcements as they come, waiting for each without a limit.
    /// They end when the capture process does.
    ///
    /// # Errors
    ///
    /// The capture process's refusal (an older one answers
    /// `capture.control_invalid_request`), or
    /// `capture.control_unreachable` if the connection fails.
    pub fn watch(mut self) -> Result<Announcements, KaptoError> {
        match self.ask(&Request::Watch)? {
            Response::Watching => {}
            other => return Err(unexpected(&other)),
        }
        self.writer.set_read_timeout(None).map_err(|error| {
            KaptoError::new(ErrorCode::CaptureControlUnreachable).detail(error.to_string())
        })?;
        Ok(Announcements {
            reader: self.reader,
        })
    }

    /// Sends `request` and waits for its answer. An error answer comes back
    /// as an error with its cause code.
    ///
    /// # Errors
    ///
    /// The capture process's refusal, or `capture.control_unreachable` if
    /// the connection fails.
    pub fn ask(&mut self, request: &Request) -> Result<Response, KaptoError> {
        let lost = |error: io::Error| {
            KaptoError::new(ErrorCode::CaptureControlUnreachable).detail(error.to_string())
        };
        send(&mut self.writer, request).map_err(lost)?;
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).map_err(lost)?;
        if read == 0 {
            return Err(lost(io::ErrorKind::UnexpectedEof.into()));
        }
        match serde_json::from_str(&line) {
            Ok(Response::Error { code, message }) => Err(refused(&code, &message)),
            Ok(response) => Ok(response),
            Err(error) => Err(lost(io::Error::other(error))),
        }
    }
}

/// What a watching client is told, one announcement at a time.
#[derive(Debug)]
pub struct Announcements {
    reader: BufReader<UnixStream>,
}

impl Iterator for Announcements {
    type Item = Announcement;

    /// The next announcement, once it comes; `None` once the connection
    /// has ended. A line that isn't an announcement is skipped.
    fn next(&mut self) -> Option<Announcement> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.reader.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Ok(Response::Announced(announcement)) = serde_json::from_str(&line) {
                return Some(announcement);
            }
        }
    }
}

/// The capture process's error, under its own cause code when this side
/// knows it.
fn refused(code: &str, message: &str) -> KaptoError {
    match ErrorCode::ALL.iter().find(|known| known.id() == code) {
        Some(&code) => {
            let detail = message
                .strip_prefix(code.summary())
                .map_or(message, |rest| rest.trim_start_matches(": "));
            if detail.is_empty() {
                KaptoError::new(code)
            } else {
                KaptoError::new(code).detail(detail.to_owned())
            }
        }
        None => KaptoError::new(ErrorCode::CaptureControlUnexpectedAnswer)
            .detail(format!("{code}: {message}")),
    }
}

fn unexpected(response: &Response) -> KaptoError {
    KaptoError::new(ErrorCode::CaptureControlUnexpectedAnswer)
        .detail(format!("unexpected answer: {response:?}"))
}

/// The most names a Start's `run` may give.
pub const MAX_RUN: usize = 64;

/// Why `run`, given with a Start, can't be kept as given, if it can't.
#[must_use]
pub fn run_refused(run: &BTreeMap<String, String>) -> Option<String> {
    if run.len() > MAX_RUN {
        return Some(format!(
            "`run` gives {} names; at most {MAX_RUN} are kept",
            run.len()
        ));
    }
    run.iter().find_map(|(name, text)| {
        let fits = (1..=64).contains(&name.len())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if !fits {
            Some(format!(
                "`run` name `{name}` isn't 1 to 64 letters, digits, `_`, `-` or `.`"
            ))
        } else if text.chars().count() > 1024 {
            Some(format!("`run.{name}` is longer than 1024 characters"))
        } else {
            None
        }
    })
}

#[cfg(test)]
mod accept_tests {
    use super::*;

    /// What a process at its open files limit gets from `accept`.
    fn too_many_files() -> io::Result<UnixStream> {
        Err(io::Error::from_raw_os_error(24))
    }

    fn take_all(incoming: Vec<io::Result<UnixStream>>) -> Vec<Duration> {
        let (requests, _pending) = mpsc::channel();
        let supervision = Arc::new(Supervision::default());
        let watchers = Arc::new(Watchers::default());
        let mut waits = Vec::new();
        take(
            incoming.into_iter(),
            |wait| waits.push(wait),
            (4, &requests, &supervision, &watchers),
        );
        waits
    }

    #[test]
    fn a_socket_that_keeps_failing_is_waited_after_longer_each_time_rather_than_spun_on() {
        let waits = take_all((0..10).map(|_| too_many_files()).collect());
        let ms = |ms| Duration::from_millis(ms);
        assert_eq!(
            waits[..7],
            [ms(10), ms(20), ms(40), ms(80), ms(160), ms(320), ms(640)]
        );
        assert_eq!(waits[7..], [ACCEPT_RETRY_MOST; 3]);
    }

    #[test]
    fn a_connection_taken_starts_the_waits_over() {
        let (connection, _client) = UnixStream::pair().unwrap();
        let waits = take_all(vec![
            too_many_files(),
            too_many_files(),
            Ok(connection),
            too_many_files(),
        ]);
        assert_eq!(
            waits,
            [
                ACCEPT_RETRY_FIRST,
                ACCEPT_RETRY_FIRST * 2,
                ACCEPT_RETRY_FIRST
            ]
        );
    }
}
