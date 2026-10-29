// SPDX-License-Identifier: Apache-2.0

//! Episodes a simulation's script runs through the API, one after another,
//! each kept with what it was run with and listed apart from a real
//! robot's.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test helpers fail the test loudly when the setup itself breaks"
)]

mod common;

use std::collections::BTreeSet;

use common::root;
use common::serve::{Serve, streams};
use kapto_testkit::scratch;
use serde_json::{Value, json};

/// How many episodes the script runs.
const EPISODES: usize = 50;

fn listed(serve: &Serve, query: &str) -> Vec<Value> {
    let (code, body) = serve.http("GET", &format!("/api/episodes?limit=500{query}"), None);
    assert_eq!(code, 200, "{body}");
    serde_json::from_str::<Value>(&body)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn record(serve: &Serve, start: &str) -> String {
    let (code, body) = serve.http("POST", "/api/episodes/start", Some(start));
    assert_eq!(code, 201, "{body}");
    let (code, body) = serve.http("POST", "/api/episodes/stop", Some("{}"));
    assert_eq!(code, 200, "{body}");
    body
}

#[test]
fn a_scripts_fifty_episodes_each_keep_their_settings_and_are_listed_apart_from_a_real_robots() {
    let folder = scratch("simulation-episodes");
    let robot = root().join("packages/arm7/urdf/arm7.urdf");
    let real_mapping = root().join("packages/arm7/mapping.toml");

    // A real robot's episode first.
    let real = Serve::start_robot(&folder, &robot, &streams(&folder), &real_mapping, &[]);
    real.wait_for("Kapto is running: ", 1);
    record(&real, "{}");
    drop(real);

    // The same arm in a simulation: a clock stream whose time plays
    // `time.simulated`.
    let simulated = folder.join("simulated");
    std::fs::create_dir_all(&simulated).unwrap();
    let declared = std::fs::read_to_string(streams(&simulated)).unwrap();
    let clock_port = common::free_udp_port();
    let with_clock = simulated.join("streams.toml");
    std::fs::write(
        &with_clock,
        format!(
            "{declared}\n[streams.clock]\nrate_hz = 100\nudp = {{ bind = \"127.0.0.1:{clock_port}\" }}\n\
             decoder = {{ kind = \"struct\", fields = [{{ name = \"time\", type = \"time\", offset = 0 }}] }}\n"
        ),
    )
    .unwrap();
    let mapping = simulated.join("mapping.toml");
    let arm = std::fs::read_to_string(&real_mapping).unwrap();
    std::fs::write(
        &mapping,
        format!("{arm}\"time.simulated\" = \"clock.time\"\n"),
    )
    .unwrap();
    let sim = Serve::start_robot(&folder, &robot, &with_clock, &mapping, &[]);
    sim.wait_for("Kapto is running: ", 1);
    for seed in 0..EPISODES {
        let start = json!({"run": {"scene": "kitchen", "seed": seed.to_string()}});
        record(&sim, &start.to_string());
    }

    // Listed apart, each with what it was run with.
    let simulated = listed(&sim, "&simulated=true");
    assert_eq!(simulated.len(), EPISODES);
    assert!(simulated.iter().all(|episode| episode["simulated"] == true));
    let real = listed(&sim, "&simulated=false");
    assert_eq!(real.len(), 1, "{real:?}");
    assert_eq!(real[0]["simulated"], false);
    assert_eq!(listed(&sim, "").len(), EPISODES + 1);
    let seeds: BTreeSet<String> = simulated
        .iter()
        .map(|episode| {
            let id = episode["id"].as_str().unwrap();
            let (_, body) = sim.http("GET", &format!("/api/episodes/{id}"), None);
            let detail: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(detail["run"]["scene"], "kitchen", "{detail}");
            detail["run"]["seed"].as_str().unwrap().to_owned()
        })
        .collect();
    let expected: BTreeSet<String> = (0..EPISODES).map(|seed| seed.to_string()).collect();
    assert_eq!(seeds, expected, "each its own seed, none lost or mixed up");
}
