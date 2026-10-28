// SPDX-License-Identifier: Apache-2.0

//! Benchmarks of each stage of the recording path that runs on whole batches:
//! handing a batch from receiver to writer, loss accounting, writing MCAP,
//! offering it to the live view, and reading the clock.
//!
//! Each stage runs across a grid of messages per batch and message sizes, so
//! its cost can be split into a part per batch, per message and per byte.
//! Run with `cargo bench -p kapto-capture --bench stages`; results land in
//! `target/criterion/`.

#![allow(
    clippy::unwrap_used,
    reason = "benchmark setup fails loudly when the setup itself breaks"
)]

use std::hint::black_box;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use kapto_capture::loss::{RateGap, SequenceField, SequenceWidth};
use kapto_capture::tap::frames::{FrameConfig, frames};
use kapto_capture::tap::{TapConfig, tap};
use kapto_capture::{
    Accounting, Batch, ChannelSpec, Compression, Kept, KeptStream, LossCounters, LossDetection,
    PreRoll, PreRollStream, Publication, Recording, RingConfig, SimulatedNow, StreamIndex,
    WriterConfig, ring,
};
use kapto_core::ByteOrder;
use kapto_core::clock::monotonic_now;
use kapto_core::{ClockMap, ClockSample, StreamId};

/// Messages per batch: one shows the cost per batch, the largest the cost per
/// message.
const MESSAGES: [usize; 4] = [1, 8, 64, 256];
/// Message sizes in bytes: the load generator's 68 up to a large status message.
const SIZES: [usize; 3] = [68, 256, 1024];
/// Streams the messages are spread over, as at the reference load.
const STREAMS: u16 = 16;

/// What each message of a benchmark's batch says besides its bytes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum With {
    Nothing,
    /// When it was sent, as ROS 2 messages do.
    SourceTime,
    /// When it was sent and its publisher's count of it, as ROS 2 messages
    /// do over Fast DDS and Zenoh.
    Publication,
    /// Nothing, its stream's silences judged by a simulation's time.
    SimulatedTime,
}

/// A batch of `messages` messages of `size` bytes, round-robin over the
/// streams, each starting with its stream's next sequence number (u32, little
/// endian) taken from `next_sequence`, and saying what `with` says.
fn batch(messages: usize, size: usize, next_sequence: &mut [u32], with: With) -> Batch {
    let mut batch = Batch::new(messages, size);
    let mut payload = vec![0_u8; size];
    for index in 0..messages {
        let stream = StreamIndex::try_from(index % usize::from(STREAMS)).unwrap();
        let sequence = &mut next_sequence[usize::from(stream)];
        payload[..4].copy_from_slice(&sequence.to_le_bytes());
        let sent = u64::from(*sequence) * 500_000 + 1;
        match with {
            With::Nothing | With::SimulatedTime => batch.push(stream, &payload),
            With::SourceTime => batch.push_with_source_time(stream, &payload, sent),
            With::Publication => batch.push_from_publisher(
                stream,
                &payload,
                sent,
                Publication {
                    publisher: 0,
                    number: u64::from(*sequence) + 1,
                },
            ),
        };
        *sequence = sequence.wrapping_add(1);
    }
    batch.set_recv_time(monotonic_now());
    batch
}

fn grid() -> impl Iterator<Item = (usize, usize)> {
    MESSAGES
        .into_iter()
        .flat_map(|messages| SIZES.into_iter().map(move |size| (messages, size)))
}

fn id(messages: usize, size: usize) -> BenchmarkId {
    BenchmarkId::from_parameter(format!("{messages}x{size}B"))
}

/// Sending a filled batch to the writer and getting it back. Only the
/// hand-off is timed, not filling the batch.
fn hand_off(c: &mut Criterion) {
    let mut group = c.benchmark_group("hand_off");
    for (messages, size) in grid() {
        group.throughput(Throughput::Elements(messages as u64));
        group.bench_function(id(messages, size), |b| {
            let (mut filler, mut drainer, _) = ring(&RingConfig {
                batches: 4,
                batch_capacity: messages,
                max_message_len: size,
                streams: usize::from(STREAMS),
            });
            let payload = vec![7_u8; size];
            b.iter_custom(|iterations| {
                let mut timed = Duration::ZERO;
                for _ in 0..iterations {
                    for _ in 0..messages {
                        filler.batch().push(0, &payload);
                    }
                    let start = Instant::now();
                    black_box(filler.send());
                    drop(black_box(drainer.take()));
                    timed += start.elapsed();
                }
                timed
            });
        });
    }
    group.finish();
}

/// Counting a batch with sequence-number detection (which reads each
/// message's number) and with rate-gap detection, on receive times and on
/// the sending times the messages carry.
fn accounting(c: &mut Criterion) {
    let sequence = LossDetection::Sequence(SequenceField {
        offset: 0,
        width: SequenceWidth::U32,
        byte_order: ByteOrder::Little,
    });
    let rate_gap = LossDetection::RateGap(RateGap::for_rate(2_000));
    for (name, detection, with) in [
        ("accounting_sequence", sequence, With::Nothing),
        ("accounting_rate_gap", rate_gap, With::Nothing),
        ("accounting_rate_gap_stamped", rate_gap, With::SourceTime),
        ("accounting_rate_gap_numbered", rate_gap, With::Publication),
        (
            "accounting_rate_gap_simulated",
            rate_gap,
            With::SimulatedTime,
        ),
    ] {
        let mut group = c.benchmark_group(name);
        for (messages, size) in grid() {
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(id(messages, size), |b| {
                let streams: Vec<_> = (0..STREAMS).map(|stream| (stream, detection)).collect();
                let counters = Arc::new(LossCounters::new(usize::from(STREAMS)));
                let mut accounting = Accounting::new(counters, &streams);
                if with == With::SimulatedTime {
                    // A simulation's time the live view set, read per batch.
                    let now = Arc::new(SimulatedNow::new());
                    now.set(1_000_000_000);
                    accounting.follow_simulated(now, Duration::from_millis(48));
                }
                let mut next_sequence = vec![0_u32; usize::from(STREAMS)];
                // A fresh batch each time, so sequence numbers keep rising as
                // they do in a real recording; building it isn't timed.
                b.iter_batched_ref(
                    || batch(messages, size, &mut next_sequence, with),
                    |batch| accounting.count(batch),
                    BatchSize::SmallInput,
                );
            });
        }
        group.finish();
    }
}

/// Where benchmark recordings are written: under `target/`, on disk, not in
/// a memory-backed temporary folder.
fn recording_path(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bench-recordings");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}-{}.mcap", std::process::id()))
}

/// Recordings are restarted (untimed) after this many bytes, so a benchmark
/// never fills the disk.
const RESTART_BYTES: usize = 256 * 1024 * 1024;

/// Writing a batch into an MCAP recording, with each compression. Chunks are
/// compressed as they fill, so compression is included at its amortised cost.
fn mcap_write(c: &mut Criterion) {
    let streams: Vec<ChannelSpec> = (0..STREAMS)
        .map(|stream| {
            ChannelSpec::from((
                stream,
                format!("joints_{stream}").parse::<StreamId>().unwrap(),
            ))
        })
        .collect();
    for (name, compression) in [
        ("mcap_write_uncompressed", Compression::None),
        ("mcap_write_lz4", Compression::Lz4),
        ("mcap_write_zstd", Compression::Zstd),
    ] {
        let mut group = c.benchmark_group(name);
        for (messages, size) in grid() {
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(id(messages, size), |b| {
                let config = WriterConfig {
                    compression,
                    ..WriterConfig::default()
                };
                let clock = ClockMap::new(ClockSample::now());
                let counters = LossCounters::new(usize::from(STREAMS));
                let path = recording_path(name);
                let open = || Recording::create(&path, &streams, &clock, &config).unwrap();
                let mut recording = Some(open());
                let mut written = 0;
                let mut next_sequence = vec![0_u32; usize::from(STREAMS)];
                let batch = batch(messages, size, &mut next_sequence, With::Nothing);
                b.iter_custom(|iterations| {
                    let mut timed = Duration::ZERO;
                    for _ in 0..iterations {
                        if written > RESTART_BYTES {
                            if let Some(full) = recording.take() {
                                full.finish(&clock).unwrap();
                            }
                            recording = Some(open());
                            written = 0;
                        }
                        let current = recording.as_mut().unwrap();
                        let start = Instant::now();
                        current.write(&batch, &counters).unwrap();
                        timed += start.elapsed();
                        written += messages * size;
                    }
                    timed
                });
                drop(recording);
                let _ = std::fs::remove_file(&path);
            });
        }
        group.finish();
    }
}

/// Offering a batch's newest message of each stream to the live view, the
/// writer's part of the tap: alone, and with two of the streams cameras,
/// whose newest frame is offered too when one is due (at most thirty times
/// a second: the batches between only look for them). The tap thread's
/// taking the offers isn't timed.
fn tap_offer(c: &mut Criterion) {
    for (name, cameras) in [("tap_offer", 0), ("tap_offer_cameras", 2)] {
        let mut group = c.benchmark_group(name);
        for (messages, size) in grid() {
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(id(messages, size), |b| {
                let (mut feed, mut drain, _) = tap(&TapConfig {
                    slots: 16 * usize::from(STREAMS),
                    max_message_len: size,
                    streams: usize::from(STREAMS),
                });
                let config = FrameConfig {
                    cameras: (0..cameras).map(|stream| (stream, size)).collect(),
                    min_interval: Duration::from_secs(1) / 30,
                };
                // Nothing listens there: the frames are only offered.
                let socket = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("bench-frames.sock");
                let (frame_feed, sender, _) = frames(&config, &socket);
                if cameras > 0 {
                    feed.set_frames(frame_feed);
                }
                let mut next_sequence = vec![0_u32; usize::from(STREAMS)];
                let batch = batch(messages, size, &mut next_sequence, With::Nothing);
                b.iter_custom(|iterations| {
                    let mut timed = Duration::ZERO;
                    for _ in 0..iterations {
                        let start = Instant::now();
                        feed.offer(black_box(&batch));
                        timed += start.elapsed();
                        drain.each(|_, _, bytes| {
                            black_box(bytes);
                        });
                    }
                    timed
                });
                drop(sender);
            });
        }
        group.finish();
    }
}

/// Reading the monotonic clock (once per batch) and converting a receive
/// time to UTC (once per batch when writing).
fn timestamps(c: &mut Criterion) {
    let mut group = c.benchmark_group("timestamp");
    group.bench_function("monotonic_now", |b| b.iter(monotonic_now));
    let clock = ClockMap::new(ClockSample::now());
    group.bench_function("to_utc", |b| {
        b.iter(|| clock.to_utc_ns(black_box(monotonic_now())));
    });
    group.finish();
}

/// Holding each message of a batch in its stream's pre-roll, as the writer
/// does for every stream with one: every stream pre-rolled, a second at
/// 2 kHz, the rings turning over as they do in a long session.
fn pre_roll_hold(c: &mut Criterion) {
    let mut group = c.benchmark_group("pre_roll_hold");
    for (messages, size) in grid() {
        group.throughput(Throughput::Elements(messages as u64));
        group.bench_function(id(messages, size), |b| {
            let streams: Vec<PreRollStream> = (0..STREAMS)
                .map(|stream| PreRollStream {
                    stream,
                    seconds: Duration::from_secs(1),
                    bytes: 2_508 * size,
                    messages: 2_508,
                })
                .collect();
            let mut pre_roll = PreRoll::new(&streams);
            let mut next_sequence = vec![0_u32; usize::from(STREAMS)];
            let batch = batch(messages, size, &mut next_sequence, With::Nothing);
            b.iter(|| pre_roll.hold(&batch));
        });
    }
    group.finish();
}

/// Keeping the newest message of every stream, as if each were kept for
/// late subscribers, as the writer does with each batch: the worst case,
/// where in practice only a few slow streams (`/tf_static`) are.
fn kept_keep(c: &mut Criterion) {
    let mut group = c.benchmark_group("kept_keep");
    for (messages, size) in grid() {
        group.throughput(Throughput::Elements(messages as u64));
        group.bench_function(id(messages, size), |b| {
            let streams: Vec<KeptStream> = (0..STREAMS)
                .map(|stream| KeptStream {
                    stream,
                    depth: 1,
                    max_message_len: size,
                })
                .collect();
            let mut kept = Kept::new(&streams);
            let mut next_sequence = vec![0_u32; usize::from(STREAMS)];
            let batch = batch(messages, size, &mut next_sequence, With::Publication);
            b.iter(|| kept.keep(&batch));
        });
    }
    group.finish();
}

criterion_group!(
    stages,
    hand_off,
    accounting,
    mcap_write,
    tap_offer,
    pre_roll_hold,
    kept_keep,
    timestamps
);
criterion_main!(stages);
