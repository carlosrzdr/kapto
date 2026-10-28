// SPDX-License-Identifier: Apache-2.0

//! The bridge's own defaults are the documented ones: what it does when
//! started without `kapto serve` (in tests, the demo) is what the `viewer.*`
//! settings say it does by default.

#![allow(
    clippy::unwrap_used,
    reason = "the documented defaults are small numbers; a failed conversion fails the test"
)]

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::time::Duration;

use kapto_config::keys::{self, DefaultValue};
use kapto_viz::BridgeSettings;
use kapto_viz::camera_history::CameraHistorySettings;
use kapto_viz::page_pictures::PageShare;

/// The documented default of the setting `path`, as a number; none if it
/// has no fixed one, which fails the comparison.
fn documented(path: &str) -> u64 {
    match keys::find(path).map(|key| &key.default) {
        Some(DefaultValue::Fixed(value)) => value.parse().unwrap_or(u64::MAX),
        _ => u64::MAX,
    }
}

const MIB: u64 = 1024 * 1024;

#[test]
fn the_bridges_defaults_are_the_viewer_settings_defaults() {
    let settings = BridgeSettings::new(
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        (0, 0),
        PathBuf::from("tap.sock"),
    );
    assert_eq!(
        settings.display_interval,
        Duration::from_secs(1) / u32::try_from(documented("viewer.display_rate")).unwrap()
    );
    assert_eq!(settings.history_bytes, documented("viewer.history") * MIB);
    assert_eq!(
        settings.history_age,
        Duration::from_secs(documented("viewer.history_age"))
    );
    assert_eq!(settings.camera_history, CameraHistorySettings::default());
    assert_eq!(settings.page_share, PageShare::default());
}

#[test]
fn camera_history_defaults_are_the_viewer_settings_defaults() {
    let defaults = CameraHistorySettings::default();
    assert_eq!(
        defaults.every,
        Duration::from_secs(1) / u32::try_from(documented("viewer.camera_history_fps")).unwrap()
    );
    assert_eq!(
        u64::from(defaults.width),
        documented("viewer.camera_history_width")
    );
    assert_eq!(
        defaults.bytes as u64,
        documented("viewer.camera_history") * MIB
    );
    // No limit of its own: the bridge keeps pictures as long as the rest
    // of its history, `viewer.history_age`.
    assert_eq!(defaults.age_ns, i64::MAX);
}

#[test]
fn page_share_defaults_are_the_viewer_settings_defaults() {
    let defaults = PageShare::default();
    assert_eq!(
        u64::from(defaults.pictures_per_second),
        documented("viewer.page_pictures")
    );
    assert_eq!(
        u64::from(defaults.camera_max_fps),
        documented("viewer.camera_max_fps")
    );
}
