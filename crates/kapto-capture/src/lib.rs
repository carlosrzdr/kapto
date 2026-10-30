// SPDX-License-Identifier: Apache-2.0

//! The recording path: batch buffers, loss accounting, the MCAP writer and episode finalisation.

pub mod batch;
#[cfg(unix)]
pub mod control;
#[cfg(unix)]
pub mod disk;
pub mod durability;
pub mod finalise;
pub mod hash_behind;
pub mod kept;
pub mod layout;
pub mod loss;
pub mod post_roll;
pub mod pre_roll;
pub mod preflight;
pub mod reader;
pub mod recover;
pub mod ring;
pub mod salvage;
pub mod seek;
pub mod simulated;
#[cfg(unix)]
pub mod tap;
pub mod threads;
pub mod writer;

pub use batch::{Batch, Gap, Publication, StreamIndex};
pub use durability::DurabilityStats;
pub use hash_behind::{HashBehind, Hashed, Written};
pub use kept::{Kept, KeptHeld, KeptStream};
pub use loss::{Accounting, LossCounters, LossDetection, StreamTotals};
pub use post_roll::PostRoll;
pub use pre_roll::{HeldMessage, PreRoll, PreRollStream, Waiting};
pub use reader::RecordedSchema;
pub use recover::{RecoveredEpisode, recover_interrupted};
pub use ring::{Drainer, Filler, Received, RingConfig, RingStats, Sent, ring};
pub use salvage::{Salvaged, salvage};
pub use simulated::SimulatedNow;
pub use writer::{
    ChannelSchema, ChannelSpec, Compression, HandedOver, Recording, WriterConfig, discard,
    discard_keeping_rings,
};
