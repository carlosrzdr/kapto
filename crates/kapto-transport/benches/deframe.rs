// SPDX-License-Identifier: Apache-2.0

//! Benchmark of cutting frames out of a TCP byte stream: the bytes are fed
//! to a [`Deframer`] one read at a time, as a connection's reads would
//! bring them, and every frame is taken. Delimited frames of a few sizes,
//! from the reference load's 68 bytes to a camera picture's megabytes, and
//! length-prefixed ones beside them. Run with
//! `cargo bench -p kapto-transport --bench deframe`.

#![allow(
    clippy::unwrap_used,
    reason = "benchmark setup fails loudly when the setup itself breaks"
)]

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use kapto_core::ByteOrder;
use kapto_transport::{Framing, tcp::Deframer};

/// The bytes of one read, as the TCP transport asks for.
const READ: usize = 64 * 1024;
/// About this many bytes of frames per stream fed.
const STREAM: usize = 4 * 1024 * 1024;
const SIZES: [usize; 3] = [68, 64 * 1024, 4 * 1024 * 1024];

/// `STREAM` bytes, or one frame if larger, of frames of `size` bytes under
/// `framing`; none of a frame's bytes is its delimiter.
fn stream(framing: &Framing, size: usize) -> Vec<u8> {
    let frames = (STREAM / size).max(1);
    let mut bytes = Vec::with_capacity(frames * (size + 8));
    for _ in 0..frames {
        if let Framing::Delimiter(delimiter) = framing {
            bytes.extend(std::iter::repeat_n(b'x', size));
            bytes.extend_from_slice(delimiter);
        } else {
            bytes.extend_from_slice(&u32::try_from(size).unwrap().to_be_bytes());
            bytes.extend(std::iter::repeat_n(b'x', size));
        }
    }
    bytes
}

/// Feeds `bytes` a read at a time and takes every frame; how many.
fn deframe(deframer: &mut Deframer, bytes: &[u8]) -> usize {
    deframer.reset();
    let mut frames = 0;
    for read in bytes.chunks(READ) {
        let space = deframer.space();
        space[..read.len()].copy_from_slice(read);
        deframer.filled(read.len());
        while let Some(frame) = deframer.next_frame() {
            black_box(frame);
            frames += 1;
        }
    }
    frames
}

fn tcp_deframe(c: &mut Criterion) {
    let mut group = c.benchmark_group("tcp_deframe");
    group.sample_size(10);
    let framings = [
        ("newline", Framing::Delimiter(b"\n".to_vec())),
        (
            "length",
            Framing::LengthPrefix {
                header_bytes: 4,
                length_offset: 0,
                length_bytes: 4,
                order: ByteOrder::Big,
                includes_header: false,
            },
        ),
    ];
    for (name, framing) in framings {
        for size in SIZES {
            let bytes = stream(&framing, size);
            let mut deframer = Deframer::new(framing.clone(), *SIZES.last().unwrap(), READ);
            group.throughput(Throughput::Bytes(bytes.len() as u64));
            group.bench_function(BenchmarkId::new(name, size), |b| {
                b.iter(|| deframe(&mut deframer, black_box(&bytes)));
            });
        }
    }
    group.finish();
}

criterion_group!(benches, tcp_deframe);
criterion_main!(benches);
