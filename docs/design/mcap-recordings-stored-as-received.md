# MCAP recordings, payloads stored as received

## Context

A recording mixes very different data: joint states at 2 kHz, force and
torque readings, compressed camera frames, audio, robot status. The file
format has to hold all of it, survive a crash or power cut part-way through,
describe its own contents, and be readable by tools people already use.

Raw robot data is the most valuable thing Kapto produces. Once anything is
lost or altered on the way to disk, it can't be recovered.

## Approach

- Each episode is recorded as an **MCAP** file (or a series of rotated
  segments *(planned)*), with one channel per stream and the schema of each
  channel embedded in the file, and one channel of Kapto's own,
  `kapto.events`, for what happened while recording. Data is written in
  chunks (`capture.chunk_size`, 1 MiB by default), compressed with a fast
  compressor (lz4 by default, or zstd; at the compressor's own default
  level unless `capture.compression_level` says, or not at all with
  `capture.compression = "none"`), and put on disk every
  `capture.sync_interval` (half a second by default).
- **Payloads are stored exactly as received.** Nothing is transcoded or
  re-encoded while recording.
  - Payloads in self-describing encodings get the matching MCAP encoding
    (ROS 2 CDR, JSON; Protobuf and FlatBuffers *(planned)*), so other tools
    can decode them directly; the fields Kapto reads from them are in the
    channel's metadata. MessagePack, which MCAP has no encoding for, is
    stored under Kapto's own, with its layout as the schema.
  - Payloads in a plain binary layout are stored as received, with a schema
    describing the layout. Kapto's readers, exporters and Python package
    decode them.
  - Payloads of a stream with no decoder declared are stored as received
    without a schema, their message encoding `kapto.raw`.
- **Two timestamps per message**, never overwriting each other: when Kapto
  received it (host clock), as the log time, and the time its source gave
  it (robot clock), as the publish time, where the transport gives one (a
  ROS 2 publisher's timestamp); otherwise the publish time is the log
  time. A timestamp inside the payload stays there, as received.

## Consequences

- Recordings open in the `mcap` command-line tool, Foxglove, and ROS 2 tools
  (MCAP is ROS 2's default bag format).
- Chunking makes crash recovery possible: a recording cut off part-way
  through is recoverable up to its last complete chunk.
- Recording costs little CPU, because nothing is converted on the way in.
- Streams with a plain binary layout appear as raw bytes in other tools until
  they are exported; Kapto's own tools show them decoded.

## Alternatives considered

- **ROS 2 bags in SQLite:** tied to ROS, and not readable without it.
- **HDF5:** good for arrays, but poor at appending many interleaved streams
  and fragile when a write is cut off.
- **Rerun's `.rrd` format:** made for its viewer, not as an archival format
  with stability guarantees.
- **A format of our own:** full control, but no existing tools could read it.
