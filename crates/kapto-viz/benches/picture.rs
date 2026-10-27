// SPDX-License-Identifier: Apache-2.0

//! How long the bridge takes to make a raw camera frame into a JPEG a page
//! draws: a ROS 2 `sensor_msgs/msg/Image` of 1920x1080 RGB with its rows
//! padded, whole, for a panel a third its width, and for looking back at
//! 640 pixels wide; and a 640x480 depth picture, whole and for the
//! narrowest panel. Run with `cargo bench -p kapto-viz --bench picture`.

#![allow(
    clippy::unwrap_used,
    reason = "benchmark setup fails loudly when the setup itself breaks"
)]

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use kapto_viz::picture::{CameraKind, Pictures};

/// A `sensor_msgs/msg/Image` as ROS 2 serialises it: CDR, little-endian.
fn image(width: u32, height: u32, encoding: &str, step: u32, data: &[u8]) -> Vec<u8> {
    fn align(cdr: &mut Vec<u8>, to: usize) {
        while !(cdr.len() - 4).is_multiple_of(to) {
            cdr.push(0);
        }
    }
    fn u32(cdr: &mut Vec<u8>, value: u32) {
        align(cdr, 4);
        cdr.extend(value.to_le_bytes());
    }
    fn string(cdr: &mut Vec<u8>, text: &str) {
        u32(cdr, u32::try_from(text.len() + 1).unwrap());
        cdr.extend(text.as_bytes());
        cdr.push(0);
    }
    let mut cdr = vec![0, 1, 0, 0];
    u32(&mut cdr, 1_772_700_400);
    u32(&mut cdr, 500);
    string(&mut cdr, "camera_optical");
    u32(&mut cdr, height);
    u32(&mut cdr, width);
    string(&mut cdr, encoding);
    cdr.push(0);
    u32(&mut cdr, step);
    u32(&mut cdr, u32::try_from(data.len()).unwrap());
    cdr.extend(data);
    cdr
}

/// Bytes that vary like a picture's, so the encoder has something to do.
fn pixels(len: usize) -> Vec<u8> {
    (0..len)
        .map(|at| u8::try_from((at * 7 + at / 1913) % 251).unwrap())
        .collect()
}

fn picture(c: &mut Criterion) {
    let (width, height) = (1920, 1080);
    // Each row padded by 128 bytes, as some drivers align them.
    let step = width * 3 + 128;
    let colour = image(
        width,
        height,
        "rgb8",
        step,
        &pixels((step * height) as usize),
    );
    let depth = image(640, 480, "16UC1", 1280, &pixels(1280 * 480));
    let mut pictures = Pictures::default();
    let mut group = c.benchmark_group("picture");
    group.sample_size(20);
    for (name, frame, shown) in [
        ("rgb8_1920x1080", &colour, None),
        ("rgb8_1920x1080", &colour, Some(640)),
        ("depth_640x480", &depth, None),
        ("depth_640x480", &depth, Some(160)),
    ] {
        let id = BenchmarkId::new(
            name,
            shown.map_or_else(|| "whole".to_owned(), |width| format!("shown_{width}")),
        );
        group.bench_with_input(id, frame, |b, frame| {
            b.iter(|| {
                let picture = pictures
                    .picture_within(&CameraKind::Image, black_box(frame), shown)
                    .unwrap();
                black_box(picture.bytes.len())
            });
        });
    }
    group.bench_with_input(
        BenchmarkId::new("rgb8_1920x1080", "look_back_640"),
        &colour,
        |b, frame| {
            b.iter(|| {
                let picture = pictures
                    .small(&CameraKind::Image, black_box(frame), 640)
                    .unwrap()
                    .unwrap();
                black_box(picture.bytes.len())
            });
        },
    );
    group.finish();
}

criterion_group!(benches, picture);
criterion_main!(benches);
