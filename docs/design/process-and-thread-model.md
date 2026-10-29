# Four processes from one binary; threads for high-rate work

## Context

Recording must continue no matter what else happens: the web UI hanging, the
viewer crashing, a slow check, a stalled upload. At the same time Kapto does
very different kinds of work: tens of thousands of small messages per second
in the recording path, a handful of web and API connections, CPU-heavy checks
after each episode, and long network uploads.

Each kind of work suits a different concurrency model. Async runtimes are
good for many mostly idle connections, but in a path handling 32,000 messages
a second they add scheduling jitter, move work between threads, and allocate
inside futures.

## Approach

Kapto runs as four long-lived processes, all started from the one `kapto`
binary:

| Process | Does | Runs as |
|---|---|---|
| server | Supervises the others; API and web UI; the only writer of the runtime database | the API and web UI on a small async runtime (`srv-api`); threads for the rest: one per supervised process (`srv-<process>`), the database's writer (`srv-db`), the episode index (`srv-index`), the worker's jobs (`srv-jobs`, `srv-jobs-<n>`), and watching capture and the system (`srv-watch`, `srv-stats`, `srv-announce`, `srv-status`) |
| capture | Receives, timestamps and records data | normal priority (real-time when configured *(planned)*): a receiver per input (`cap-rx-*`), the writer (`cap-writer`), the live view's tap (`cap-tap`), control (`cap-control`, `cap-control-tell`, one `cap-control-conn` per connection), pre-flight (`cap-preflight`, `cap-preflight-router`) and recovery after a crash (`cap-recover`); at low priority, `cap-hash` hashing the recording as it is written and `cap-finalise` closing each episode as the next phase runs |
| viewer bridge | Turns a lossy copy of live data into the web UI's live view | threads, slightly lowered priority: the stream to the pages (`viz-stream`, one `viz-stream-page` per page), the cameras' pictures (`viz-cameras`), capture's announcements (`viz-marks`) and its timer (`viz-timer`) |
| worker | Checks, statistics, relevance selection, labelling, export, upload | low priority; one thread for CPU work (`wrk-cpu-0`), doing jobs one at a time as `wrk-sched` takes them, one taking uploads (`wrk-upload`) with a small async runtime for their requests (`wrk-upload-io`), and one watching whether capture is recording (`wrk-watch`) |

- The server starts capture, the viewer bridge and the worker again
  whenever one exits, after a delay that doubles with each quick failure.
  It never restarts capture during a recording. If the server dies, or hangs and
  stops giving capture its sign of life, capture keeps recording for
  `capture.control_timeout` (60 s by default), then finishes the current
  episode. A server that died is then not waited for:
  every process ends once the server that started it has gone and it has
  nothing left to finish, so none is left holding ports or sockets from the
  next server.
- Control messages travel over Unix sockets. Capture answers at most
  `capture.control_max_connections` control connections at once, 16 by
  default, each on a thread of its own: only the server, the worker
  (`wrk-watch`), the viewer bridge (`viz-marks`) and the command line
  connect, and the bound keeps capture's declared memory finite. Live
  data reaches the viewer
  bridge over non-blocking datagrams that are dropped, and counted, when the
  reader is slow, so a slow reader can never slow capture. The worker reads
  finished recordings, never live data.
- Python plugins run as separate, time-limited processes *(planned)*.
- Every thread is named, so system tools and profilers show where time goes.
  Off Linux, where a process isn't told its parent has gone, the worker and
  the viewer bridge also run `parent-watch`, looking once a second.

## Consequences

- A crash or hang outside capture can't stop a recording.
- Heavy work can't take CPU from capture: it runs at low priority and, by
  default, pauses while an episode is recording (`worker.pause_while_recording`
  and `upload.pause_while_recording` let it run on, still at low priority).
- Capture code stays plain and synchronous; the crates it uses never depend
  on an async runtime.
- Communication between processes needs a small, versioned message protocol.
- One binary to build and ship, despite four processes.

## Alternatives considered

- **One process, everything async:** simplest to write, but any blocking or
  crashing code takes recording down with it, and async adds jitter to the
  recording path.
- **One process with threads:** better latency, but still no isolation from
  crashes.
- **Separate programs:** the same isolation, but several artifacts to build,
  version and ship together.
