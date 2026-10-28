// SPDX-License-Identifier: Apache-2.0

//! Benchmark of receiving a batch of UDP datagrams: the system calls that move
//! waiting datagrams into a batch's slots.
//!
//! Datagrams are queued on a loopback socket first (untimed), then one
//! `receive` call takes them all (timed), across a grid of datagrams per
//! batch and datagram sizes. Beside it, TCP: messages written to a loopback
//! connection first (untimed), then received (timed) as a robot sending
//! one message at a time is, with time left to wait. Run with
//! `cargo bench -p kapto-transport --bench receive`.

#![allow(
    clippy::unwrap_used,
    reason = "benchmark setup fails loudly when the setup itself breaks"
)]

use std::io::Write;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use kapto_capture::Batch;
use kapto_core::ByteOrder;
use kapto_transport::{
    Framing, TcpConfig, TcpEndpoint, TcpTransport, Transport, UdpOptions, UdpSocketConfig,
    UdpTransport,
};

const MESSAGES: [usize; 4] = [1, 8, 64, 256];
const SIZES: [usize; 3] = [68, 256, 1024];

/// A transport on a free loopback port and a socket to send to it.
fn pair() -> (UdpTransport, UdpSocket, SocketAddr) {
    let config = UdpSocketConfig::new(0, "127.0.0.1:0".parse().unwrap());
    let transport = UdpTransport::open(&[config], UdpOptions::default()).unwrap();
    let target = transport.local_addrs().next().unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    (transport, sender, target)
}

/// Queues `messages` datagrams, then receives them; returns how many arrived.
fn queue_and_receive(
    transport: &mut UdpTransport,
    sender: &UdpSocket,
    target: SocketAddr,
    batch: &mut Batch,
    payload: &[u8],
    messages: usize,
) -> (usize, Duration) {
    for _ in 0..messages {
        sender.send_to(payload, target).unwrap();
    }
    batch.clear();
    let start = Instant::now();
    let received = transport.receive(batch, Duration::ZERO).unwrap();
    (received, start.elapsed())
}

fn receive(c: &mut Criterion) {
    let mut group = c.benchmark_group("udp_receive");
    for messages in MESSAGES {
        for size in SIZES {
            let (mut transport, sender, target) = pair();
            let mut batch = Batch::new(messages, size);
            let payload = vec![7_u8; size];
            // Larger grids may not fit the socket's receive buffer on this
            // machine; measuring them would time a partial batch, so they
            // are skipped instead.
            let (received, _) = queue_and_receive(
                &mut transport,
                &sender,
                target,
                &mut batch,
                &payload,
                messages,
            );
            if received != messages {
                eprintln!(
                    "skipping {messages}x{size}B: only {received} datagrams fit the receive buffer"
                );
                continue;
            }
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(
                BenchmarkId::from_parameter(format!("{messages}x{size}B")),
                |b| {
                    b.iter_custom(|iterations| {
                        let mut timed = Duration::ZERO;
                        for _ in 0..iterations {
                            let (received, elapsed) = queue_and_receive(
                                &mut transport,
                                &sender,
                                target,
                                &mut batch,
                                &payload,
                                messages,
                            );
                            assert_eq!(received, messages, "datagrams were lost on loopback");
                            timed += elapsed;
                        }
                        timed
                    });
                },
            );
        }
    }
    group.finish();
}

/// Writes `messages` length-prefixed messages of `payload` to `sender`,
/// then receives until they are all in `batch`, with up to a second to
/// wait each time; how long receiving took.
fn write_and_receive(
    transport: &mut TcpTransport,
    sender: &mut TcpStream,
    batch: &mut Batch,
    message: &[u8],
    messages: usize,
) -> Duration {
    for _ in 0..messages {
        sender.write_all(message).unwrap();
    }
    batch.clear();
    let start = Instant::now();
    let mut received = 0;
    while received < messages {
        received += transport.receive(batch, Duration::from_secs(1)).unwrap();
    }
    start.elapsed()
}

fn tcp_receive(c: &mut Criterion) {
    let mut group = c.benchmark_group("tcp_receive");
    for messages in [1, 64] {
        for size in SIZES {
            let framing = Framing::LengthPrefix {
                header_bytes: 4,
                length_offset: 0,
                length_bytes: 4,
                order: ByteOrder::Big,
                includes_header: false,
            };
            let endpoint = TcpEndpoint::Listen("127.0.0.1:0".parse().unwrap());
            // A frame is its 4-byte header and the message.
            let frame = 4 + size;
            let mut transport =
                TcpTransport::open(&TcpConfig::new(0, endpoint, framing, frame)).unwrap();
            let mut sender = TcpStream::connect(transport.local_addr().unwrap()).unwrap();
            sender.set_nodelay(true).unwrap();
            let mut message = u32::try_from(size).unwrap().to_be_bytes().to_vec();
            message.resize(frame, 7);
            let mut batch = Batch::new(messages, frame);
            // The first receive accepts the connection.
            write_and_receive(&mut transport, &mut sender, &mut batch, &message, messages);
            group.throughput(Throughput::Elements(messages as u64));
            group.bench_function(
                BenchmarkId::from_parameter(format!("{messages}x{size}B")),
                |b| {
                    b.iter_custom(|iterations| {
                        (0..iterations)
                            .map(|_| {
                                write_and_receive(
                                    &mut transport,
                                    &mut sender,
                                    &mut batch,
                                    &message,
                                    messages,
                                )
                            })
                            .sum()
                    });
                },
            );
        }
    }
    group.finish();
}

criterion_group!(benches, receive, tcp_receive);
criterion_main!(benches);
