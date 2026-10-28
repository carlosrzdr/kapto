// SPDX-License-Identifier: Apache-2.0

//! Shared types used by every Kapto crate: identifiers, timestamps, roles and errors with cause codes.

pub mod backoff;
pub mod byte_order;
pub mod clock;
pub mod digest;
pub mod episode;
pub mod error;
pub mod failpoints;
pub mod hex;
pub mod name;
pub mod output;
pub mod profiling;
pub mod role;
pub mod simulated;
pub mod stream;
pub mod sync;
pub mod time;

pub use byte_order::{ByteOrder, Number};
pub use clock::{ClockMap, ClockSample, ClockStep, FreshClock};
pub use episode::EpisodeId;
pub use error::{ErrorCode, KaptoError, ResultExt};
pub use hex::hex;
pub use role::Role;
pub use stream::StreamId;
pub use time::{RecvTime, SourceTime, nanos, utc_iso8601};
