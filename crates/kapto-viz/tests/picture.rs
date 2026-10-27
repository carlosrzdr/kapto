// SPDX-License-Identifier: Apache-2.0

//! Pictures taken out of each kind of camera frame: compressed ones byte
//! for byte, raw ones encoded as JPEG that an independent decoder reads
//! back at their size and colour, and frames that can't be shown saying
//! why, whatever their bytes.

#![allow(
    clippy::unwrap_used,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

use kapto_config::PixelEncoding;
use kapto_viz::picture::{CameraKind, PictureFormat, Pictures, Unshown};
use proptest::prelude::*;

/// Writes a message as CDR, little-endian, as ROS 2 serialises it.
struct Cdr(Vec<u8>);

impl Cdr {
    fn new() -> Self {
        Self(vec![0, 1, 0, 0])
    }

    fn align(&mut self, to: usize) {
        while !(self.0.len() - 4).is_multiple_of(to) {
            self.0.push(0);
        }
    }

    fn u32(mut self, value: u32) -> Self {
        self.align(4);
        self.0.extend(value.to_le_bytes());
        self
    }

    fn u8(mut self, value: u8) -> Self {
        self.0.push(value);
        self
    }

    fn string(self, text: &str) -> Self {
        let mut cdr = self.u32(u32::try_from(text.len() + 1).unwrap());
        cdr.0.extend(text.as_bytes());
        cdr.0.push(0);
        cdr
    }

    fn bytes(self, data: &[u8]) -> Self {
        let mut cdr = self.u32(u32::try_from(data.len()).unwrap());
        cdr.0.extend(data);
        cdr
    }

    fn header(self) -> Self {
        self.u32(1_772_700_400).u32(500).string("camera_optical")
    }
}

fn compressed_image(format: &str, data: &[u8]) -> Vec<u8> {
    Cdr::new().header().string(format).bytes(data).0
}

fn image(width: u32, height: u32, encoding: &str, step: u32, data: &[u8]) -> Vec<u8> {
    image_ordered(width, height, (encoding, false), step, data)
}

/// The same, its pixels stored most significant byte first if `big_endian`.
fn image_ordered(
    width: u32,
    height: u32,
    (encoding, big_endian): (&str, bool),
    step: u32,
    data: &[u8],
) -> Vec<u8> {
    Cdr::new()
        .header()
        .u32(height)
        .u32(width)
        .string(encoding)
        .u8(u8::from(big_endian))
        .u32(step)
        .bytes(data)
        .0
}

/// A small JPEG, as a camera's driver would compress it.
fn a_jpeg() -> Vec<u8> {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 90)
        .encode(&[200; 16 * 8 * 3], 16, 8, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    jpeg
}

/// The pixels of a JPEG, decoded independently, with its size.
fn decoded(jpeg: &[u8]) -> (Vec<u8>, (u16, u16)) {
    let mut decoder = jpeg_decoder::Decoder::new(jpeg);
    let pixels = decoder.decode().unwrap();
    let info = decoder.info().unwrap();
    (pixels, (info.width, info.height))
}

#[test]
fn a_compressed_pictures_jpeg_or_png_is_shown_byte_for_byte() {
    let mut pictures = Pictures::default();
    let jpeg = a_jpeg();
    let frame = compressed_image("jpeg", &jpeg);
    let picture = pictures
        .picture(&CameraKind::CompressedImage, &frame)
        .unwrap();
    assert_eq!(
        (picture.format, picture.size, picture.bytes),
        (PictureFormat::Jpeg, None, jpeg.as_slice())
    );
    // Told by its bytes, whatever the message calls it.
    let png = b"\x89PNG\r\n\x1a\n and the rest";
    let frame = compressed_image("rgb8; png compressed bgr8", png);
    let picture = pictures
        .picture(&CameraKind::CompressedImage, &frame)
        .unwrap();
    assert_eq!(
        (picture.format, picture.bytes),
        (PictureFormat::Png, &png[..])
    );
    // A TCP camera's message is the picture, after its framing's header.
    let mut framed = u32::try_from(jpeg.len()).unwrap().to_le_bytes().to_vec();
    framed.extend(&jpeg);
    let picture = pictures
        .picture(&CameraKind::Jpeg { skip: 4 }, &framed)
        .unwrap();
    assert_eq!(picture.bytes, jpeg.as_slice());
}

#[test]
fn a_raw_ros_2_image_is_encoded_as_a_jpeg_of_its_size_and_colour() {
    let mut pictures = Pictures::default();
    for (encoding, pixel, rgb) in [
        ("rgb8", vec![250, 10, 10], [250, 10, 10]),
        ("bgr8", vec![10, 10, 250], [250, 10, 10]),
        ("rgba8", vec![10, 250, 10, 0], [10, 250, 10]),
        ("bgra8", vec![250, 10, 10, 255], [10, 10, 250]),
        ("mono8", vec![128], [128, 128, 128]),
    ] {
        let (width, height) = (64_u32, 48_u32);
        let data = pixel.repeat(64 * 48);
        let step = width * u32::try_from(pixel.len()).unwrap();
        let frame = image(width, height, encoding, step, &data);
        let picture = pictures.picture(&CameraKind::Image, &frame).unwrap();
        assert_eq!(picture.format, PictureFormat::Jpeg);
        assert_eq!(picture.size, Some((64, 48)));
        let (pixels, size) = decoded(picture.bytes);
        assert_eq!(size, (64, 48), "{encoding}");
        // Grey decodes to one channel, colour to three.
        let first: Vec<u8> = pixels
            .iter()
            .take(if encoding == "mono8" { 1 } else { 3 })
            .copied()
            .collect();
        let expected = if encoding == "mono8" {
            &rgb[..1]
        } else {
            &rgb[..]
        };
        for (got, want) in first.iter().zip(expected) {
            assert!(
                got.abs_diff(*want) <= 8,
                "{encoding}: {first:?} for {rgb:?}"
            );
        }
    }
}

#[test]
fn a_depth_picture_is_shown_in_grey_its_nearest_white_and_no_reading_black() {
    // Four bands of eight columns: near, half way, far, and no reading.
    let (width, height) = (32_u32, 8_u32);
    let band = |column: u32| usize::try_from(column / 8).unwrap();
    let millimetres = [500_u16, 1000, 1500, 0];
    let metres = [0.5_f32, 1.0, 1.5, f32::NAN];
    let mut cases: Vec<((&str, bool), u32, Vec<u8>)> = Vec::new();
    for encoding in ["16UC1", "mono16"] {
        let data = (0..height)
            .flat_map(|_| (0..width).flat_map(|column| millimetres[band(column)].to_le_bytes()))
            .collect();
        cases.push(((encoding, false), width * 2, data));
    }
    for big_endian in [false, true] {
        let data = (0..height)
            .flat_map(|_| {
                (0..width).flat_map(move |column| {
                    let value = metres[band(column)];
                    if big_endian {
                        value.to_be_bytes()
                    } else {
                        value.to_le_bytes()
                    }
                })
            })
            .collect();
        cases.push((("32FC1", big_endian), width * 4, data));
    }
    let mut pictures = Pictures::default();
    for (encoding, step, data) in cases {
        let frame = image_ordered(width, height, encoding, step, &data);
        let picture = pictures.picture(&CameraKind::Image, &frame).unwrap();
        assert_eq!(picture.size, Some((32, 8)), "{encoding:?}");
        let (pixels, size) = decoded(picture.bytes);
        assert_eq!(size, (32, 8));
        // The middle of each band, in the middle row: grey decodes to one
        // channel.
        let shade = |band: usize| pixels[4 * 32 + band * 8 + 4];
        let expected = [255_u8, 128, 1, 0];
        for (band, want) in expected.iter().enumerate() {
            assert!(
                shade(band).abs_diff(*want) <= 12,
                "{encoding:?} band {band}: {} for {want}",
                shade(band)
            );
        }
    }
}

#[test]
fn a_raw_picture_is_made_small_for_looking_back_from_its_pixels() {
    let mut pictures = Pictures::default();
    // 1920 wide, at most 640: one pixel in three across and down, its
    // colours as they were.
    let rgb = [200_u8, 40, 30].repeat(1920 * 1080);
    let frame = image(1920, 1080, "rgb8", 1920 * 3, &rgb);
    let small = pictures
        .small(&CameraKind::Image, &frame, 640)
        .unwrap()
        .unwrap();
    assert_eq!(small.size, Some((640, 360)));
    let (pixels, size) = decoded(small.bytes);
    assert_eq!(size, (640, 360));
    assert!(
        pixels[0].abs_diff(200) < 12 && pixels[1].abs_diff(40) < 12,
        "{:?}",
        &pixels[..3]
    );
    // Rows padded, and sides that don't divide: rounded up.
    let padded: Vec<u8> = (0..10)
        .flat_map(|_| [vec![90_u8; 25], vec![0; 7]].concat())
        .collect();
    let frame = image(25, 10, "mono8", 32, &padded);
    let small = pictures
        .small(&CameraKind::Image, &frame, 8)
        .unwrap()
        .unwrap();
    assert_eq!(small.size, Some((7, 3)));
    assert_eq!(decoded(small.bytes).1, (7, 3));
    // Depth, in grey as shown live.
    let depth: Vec<u8> = (0..16 * 16).flat_map(|_| 700_u16.to_le_bytes()).collect();
    let frame = image(16, 16, "16UC1", 32, &depth);
    let small = pictures
        .small(&CameraKind::Image, &frame, 8)
        .unwrap()
        .unwrap();
    assert_eq!(small.size, Some((8, 8)));
    // Narrow enough already: whole.
    let frame = image(16, 16, "mono8", 16, &[50; 256]);
    let small = pictures
        .small(&CameraKind::Image, &frame, 640)
        .unwrap()
        .unwrap();
    assert_eq!(small.size, Some((16, 16)));
    // A compressed picture isn't made small here.
    let compressed = Cdr::new()
        .header()
        .string("jpeg")
        .bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10])
        .0;
    assert_eq!(
        pictures.small(&CameraKind::CompressedImage, &compressed, 640),
        Ok(None)
    );
}

#[test]
fn rows_padded_past_their_pixels_are_encoded_without_the_padding() {
    let mut pictures = Pictures::default();
    // 10 grey pixels a row, padded to 16 bytes with white the encoder must
    // never see.
    let mut data = Vec::new();
    for _ in 0..8 {
        data.extend([40; 10]);
        data.extend([255; 6]);
    }
    let frame = image(10, 8, "mono8", 16, &data);
    let picture = pictures.picture(&CameraKind::Image, &frame).unwrap();
    let (pixels, size) = decoded(picture.bytes);
    assert_eq!(size, (10, 8));
    assert!(
        pixels.iter().all(|&grey| grey.abs_diff(40) <= 8),
        "{pixels:?}"
    );
}

#[test]
fn a_raw_tcp_cameras_pixels_are_encoded_as_its_declaration_says() {
    let mut pictures = Pictures::default();
    let kind = CameraKind::Raw {
        width: 32,
        height: 16,
        encoding: PixelEncoding::Bgr8,
        skip: 0,
    };
    let frame = [0, 0, 255].repeat(32 * 16);
    let picture = pictures.picture(&kind, &frame).unwrap();
    let (pixels, size) = decoded(picture.bytes);
    assert_eq!(size, (32, 16));
    assert!(
        pixels[0] > 240 && pixels[1] < 16 && pixels[2] < 16,
        "{:?}",
        &pixels[..3]
    );
}

#[test]
fn frames_that_cant_be_shown_say_why() {
    let mut pictures = Pictures::default();
    let mut why = |kind: CameraKind, frame: &[u8]| pictures.picture(&kind, frame).unwrap_err();
    assert_eq!(
        why(
            CameraKind::CompressedImage,
            &compressed_image("tiff", b"II*\0")
        ),
        Unshown::Format("tiff".into())
    );
    assert_eq!(
        why(CameraKind::Jpeg { skip: 0 }, b"not a picture"),
        Unshown::Format("jpeg".into())
    );
    assert_eq!(
        why(CameraKind::Image, &image(2, 2, "yuv422", 4, &[0; 8])),
        Unshown::Encoding("yuv422".into())
    );
    assert_eq!(
        why(CameraKind::Image, &image(4, 4, "rgb8", 12, &[0; 40])),
        Unshown::Short {
            needed: 48,
            has: 40
        }
    );
    assert_eq!(
        why(
            CameraKind::Image,
            &image(70_000, 1, "mono8", 70_000, &vec![0; 70_000])
        ),
        Unshown::TooLarge(70_000, 1)
    );
    assert_eq!(
        why(
            CameraKind::Image,
            &compressed_image("jpeg", &a_jpeg())[..20]
        ),
        Unshown::Unreadable("cut short")
    );
    assert_eq!(
        why(CameraKind::CompressedImage, &[0, 7, 0, 0, 1, 2]),
        Unshown::Unreadable("not plain CDR")
    );
    // What the live view names it as.
    assert_eq!(
        Unshown::Encoding("yuv422".into()).to_string(),
        "raw pictures in `yuv422`, which the live view can't show: only rgb8, bgr8, rgba8, bgra8 and mono8, and depth in 16UC1, mono16 or 32FC1"
    );
}

#[test]
fn a_big_endian_image_is_read_too() {
    let mut frame = vec![0, 0, 0, 0];
    let mut put = |value: u32| frame.extend(value.to_be_bytes());
    put(0);
    put(0);
    put(1);
    frame.extend([0, 0, 0, 0]);
    // Height, width, then the encoding.
    frame.extend(2_u32.to_be_bytes());
    frame.extend(2_u32.to_be_bytes());
    frame.extend(6_u32.to_be_bytes());
    frame.extend(b"mono8\0");
    // `is_bigendian`, then padding to the step's four bytes.
    frame.extend([0, 0]);
    frame.extend(2_u32.to_be_bytes());
    frame.extend(4_u32.to_be_bytes());
    frame.extend([9, 9, 9, 9]);
    let mut pictures = Pictures::default();
    let picture = pictures.picture(&CameraKind::Image, &frame).unwrap();
    assert_eq!(picture.size, Some((2, 2)));
}

proptest! {
    #[test]
    fn any_bytes_are_shown_or_said_why_never_a_panic(frame in proptest::collection::vec(any::<u8>(), 0..512)) {
        let mut pictures = Pictures::default();
        for kind in [
            CameraKind::CompressedImage,
            CameraKind::Image,
            CameraKind::Jpeg { skip: 4 },
            CameraKind::Raw { width: 4, height: 4, encoding: PixelEncoding::Rgb8, skip: 4 },
        ] {
            let _ = pictures.picture(&kind, &frame);
        }
    }

    #[test]
    fn a_compressed_picture_round_trips_whatever_its_header(
        stamp in any::<u32>(),
        frame_id in "[a-z_]{0,20}",
        rest in proptest::collection::vec(any::<u8>(), 0..256),
    ) {
        let mut jpeg = vec![0xff, 0xd8, 0xff];
        jpeg.extend(&rest);
        let frame = Cdr::new().u32(stamp).u32(0).string(&frame_id).string("jpeg").bytes(&jpeg).0;
        let mut pictures = Pictures::default();
        let picture = pictures.picture(&CameraKind::CompressedImage, &frame).unwrap();
        prop_assert_eq!(picture.bytes, jpeg.as_slice());
    }
}

#[test]
fn a_tcp_cameras_pictures_start_after_its_length_prefix_but_a_fixed_frame_is_all_picture() {
    let declared = |framing: &str, camera: &str| {
        let file = kapto_config::ConfigFile {
            path: "streams.toml".into(),
            contents: format!(
                "[streams.front]\nmax_message_bytes = 2000000\n\
                 tcp = {{ listen = \"0.0.0.0:7010\", framing = {framing} }}\ncamera = {camera}\n"
            ),
        };
        kapto_config::parse_streams(&file).unwrap()[0]
            .camera_kind()
            .unwrap()
    };
    assert_eq!(
        declared(
            "{ kind = \"length_prefix\", length_bytes = 4 }",
            "{ format = \"jpeg\" }"
        ),
        CameraKind::Jpeg { skip: 4 }
    );
    assert_eq!(
        declared(
            "{ kind = \"length_prefix\", length_bytes = 2, header_bytes = 6 }",
            "{ format = \"jpeg\" }"
        ),
        CameraKind::Jpeg { skip: 6 }
    );
    assert_eq!(
        declared(
            "{ kind = \"fixed\", size = 12 }",
            "{ format = \"raw\", width = 2, height = 2, encoding = \"rgb8\" }"
        ),
        CameraKind::Raw {
            width: 2,
            height: 2,
            encoding: PixelEncoding::Rgb8,
            skip: 0
        }
    );
}

#[test]
fn a_raw_picture_for_a_narrower_panel_keeps_as_few_pixels_as_still_fill_it() {
    let mut pictures = Pictures::default();
    let frame = image(1920, 1080, "mono8", 1920, &vec![128; 1920 * 1080]);
    let size = |pictures: &mut Pictures, shown: Option<u32>| {
        pictures
            .picture_within(&CameraKind::Image, &frame, shown)
            .unwrap()
            .size
    };
    // A third as wide: one pixel in three, never narrower than the panel.
    assert_eq!(size(&mut pictures, Some(640)), Some((640, 360)));
    assert_eq!(size(&mut pictures, Some(600)), Some((640, 360)));
    assert_eq!(size(&mut pictures, Some(700)), Some((960, 540)));
    // Whole without a width, or for a panel as wide or wider.
    assert_eq!(size(&mut pictures, None), Some((1920, 1080)));
    assert_eq!(size(&mut pictures, Some(1920)), Some((1920, 1080)));
    assert_eq!(size(&mut pictures, Some(4000)), Some((1920, 1080)));
    // A camera not drawn still gets a small picture, not none.
    assert_eq!(size(&mut pictures, Some(0)), Some((160, 90)));
    // A compressed picture is passed on as it is.
    let jpeg = compressed_image("jpeg", &[0xFF, 0xD8, 0xFF]);
    let passed = pictures
        .picture_within(&CameraKind::CompressedImage, &jpeg, Some(100))
        .unwrap();
    assert_eq!(passed.size, None);
}

#[test]
fn a_smaller_picture_is_made_of_only_the_pixels_kept_never_the_others_or_the_padding() {
    let mut pictures = Pictures::default();
    // 48 wide, at most 16: the first of every three across and down is
    // kept. Those are 200, every other pixel 0, and the padding 255.
    let data: Vec<u8> = (0..12)
        .flat_map(|line| {
            (0..48)
                .map(move |column| {
                    if line % 3 == 0 && column % 3 == 0 {
                        200
                    } else {
                        0
                    }
                })
                .chain([255; 16])
        })
        .collect();
    let frame = image(48, 12, "mono8", 64, &data);
    let small = pictures
        .small(&CameraKind::Image, &frame, 16)
        .unwrap()
        .unwrap();
    let (pixels, size) = decoded(small.bytes);
    assert_eq!(size, (16, 4));
    assert!(
        pixels.iter().all(|&grey| grey.abs_diff(200) <= 8),
        "{pixels:?}"
    );
    // A depth picture's grey spreads over the readings kept: of 6x6 in
    // millimetres, keeping (0, 0), (0, 3), (3, 0) and (3, 3), the nearest of
    // those is white and the farthest nearly black, however near or far
    // the readings left out.
    let depth: Vec<u8> = (0..6)
        .flat_map(|line| {
            (0..6).flat_map(move |column| {
                let millimetres: u16 = match (line, column) {
                    (0, 0) | (3, 3) => 1000,
                    (0, 3) | (3, 0) => 2000,
                    _ if column % 2 == 0 => 1,
                    _ => 60_000,
                };
                millimetres.to_le_bytes()
            })
        })
        .collect();
    let frame = image(6, 6, "16UC1", 12, &depth);
    let small = pictures
        .small(&CameraKind::Image, &frame, 2)
        .unwrap()
        .unwrap();
    let (pixels, size) = decoded(small.bytes);
    assert_eq!(size, (2, 2));
    assert!(pixels[0] > 230 && pixels[3] > 230, "{pixels:?}");
    assert!(pixels[1] < 25 && pixels[2] < 25, "{pixels:?}");
}

#[test]
fn a_picture_shown_at_the_size_looking_back_wants_is_offered_for_it_any_other_is_not() {
    let mut pictures = Pictures::default();
    let frame = image(1920, 1080, "mono8", 1920, &vec![128; 1920 * 1080]);
    // Shown a third as wide, as looking back at 640 keeps it: the same.
    let shown = pictures
        .picture_within(&CameraKind::Image, &frame, Some(640))
        .unwrap()
        .bytes
        .to_vec();
    let offered = pictures.last_as_small(640).unwrap();
    assert_eq!(offered.size, Some((640, 360)));
    assert_eq!(offered.bytes, shown);
    assert_eq!(
        pictures
            .small(&CameraKind::Image, &frame, 640)
            .unwrap()
            .unwrap()
            .bytes,
        shown,
        "what looking back would have made of it"
    );
    // Shown at another size: made again.
    pictures
        .picture_within(&CameraKind::Image, &frame, None)
        .unwrap();
    assert_eq!(pictures.last_as_small(640), None);
    // A compressed picture, or one that can't be shown, offers nothing.
    pictures
        .picture_within(&CameraKind::Image, &frame, Some(640))
        .unwrap();
    let jpeg = compressed_image("jpeg", &[0xFF, 0xD8, 0xFF]);
    pictures
        .picture_within(&CameraKind::CompressedImage, &jpeg, None)
        .unwrap();
    assert_eq!(pictures.last_as_small(640), None);
    pictures
        .picture_within(&CameraKind::Image, &frame, Some(640))
        .unwrap();
    assert!(pictures.picture(&CameraKind::Image, &frame[..100]).is_err());
    assert_eq!(pictures.last_as_small(640), None);
}
