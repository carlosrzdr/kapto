// SPDX-License-Identifier: Apache-2.0

//! The order of a number's bytes, as a robot sends it: one type for every
//! place Kapto reads numbers from bytes (decoded fields, sequence numbers,
//! length prefixes) and for the settings that say which.

/// The order of a number's bytes (`byte_order = "little"` or `"big"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    /// Least significant byte first, as on x86 and most ARM systems.
    #[default]
    Little,
    /// Most significant byte first, as in network protocols.
    Big,
}
