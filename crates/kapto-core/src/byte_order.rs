// SPDX-License-Identifier: Apache-2.0

//! The order of a number's bytes, as a robot sends it: one type for every
//! place Kapto reads numbers from bytes (decoded fields, sequence numbers,
//! length prefixes) and for the settings that say which, with the readers
//! that turn bytes in either order into numbers.

/// The order of a number's bytes (`byte_order = "little"` or `"big"`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ByteOrder {
    /// Least significant byte first, as on x86 and most ARM systems.
    #[default]
    Little,
    /// Most significant byte first, as in network protocols.
    Big,
}

impl ByteOrder {
    /// The number `bytes` hold in this order: what `from_le_bytes` or
    /// `from_be_bytes` gives for any integer or float type.
    #[inline]
    #[must_use]
    pub fn read<N: Number>(self, bytes: N::Bytes) -> N {
        match self {
            Self::Little => N::from_le_bytes(bytes),
            Self::Big => N::from_be_bytes(bytes),
        }
    }

    /// The unsigned number in `bytes`, a field of any width up to 8 bytes,
    /// such as a length prefix or a sequence number; `None` if it is wider.
    #[inline]
    #[must_use]
    pub fn read_unsigned(self, bytes: &[u8]) -> Option<u64> {
        if bytes.len() > 8 {
            return None;
        }
        // Byte by byte rather than copied into a buffer: a copy of a length
        // known only at run time is a call to `memcpy` for every number.
        let add = |number: u64, byte: &u8| (number << 8) | u64::from(*byte);
        Some(match self {
            Self::Little => bytes.iter().rev().fold(0, add),
            Self::Big => bytes.iter().fold(0, add),
        })
    }
}

/// A number [`ByteOrder::read`] reads: every integer and float type of a
/// fixed size.
pub trait Number: sealed::Sealed + Sized {
    /// Its bytes, as `to_le_bytes` returns them.
    type Bytes;
    /// The number from its bytes, least significant first.
    fn from_le_bytes(bytes: Self::Bytes) -> Self;
    /// The number from its bytes, most significant first.
    fn from_be_bytes(bytes: Self::Bytes) -> Self;
}

mod sealed {
    pub trait Sealed {}
}

macro_rules! number {
    ($($ty:ty),*) => {$(
        impl sealed::Sealed for $ty {}
        impl Number for $ty {
            type Bytes = [u8; size_of::<$ty>()];
            #[inline]
            fn from_le_bytes(bytes: Self::Bytes) -> Self {
                <$ty>::from_le_bytes(bytes)
            }
            #[inline]
            fn from_be_bytes(bytes: Self::Bytes) -> Self {
                <$ty>::from_be_bytes(bytes)
            }
        }
    )*};
}

number!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_read_in_either_order_match_the_standard_library() {
        let bytes = [0x01, 0x02, 0x03, 0x04];
        assert_eq!(ByteOrder::Little.read::<u32>(bytes), 0x0403_0201);
        assert_eq!(ByteOrder::Big.read::<u32>(bytes), 0x0102_0304);
        assert_eq!(ByteOrder::Big.read::<i16>([0xff, 0xfe]), -2);
        assert_eq!(
            ByteOrder::Little
                .read::<f64>(1.5_f64.to_le_bytes())
                .to_bits(),
            1.5_f64.to_bits()
        );
    }

    #[test]
    fn an_unsigned_field_of_any_width_up_to_eight_bytes_is_read() {
        let bytes = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09];
        assert_eq!(ByteOrder::Little.read_unsigned(&[]), Some(0));
        assert_eq!(ByteOrder::Big.read_unsigned(&bytes[..1]), Some(1));
        assert_eq!(
            ByteOrder::Little.read_unsigned(&bytes[..3]),
            Some(0x03_0201)
        );
        assert_eq!(ByteOrder::Big.read_unsigned(&bytes[..3]), Some(0x01_0203));
        assert_eq!(
            ByteOrder::Big.read_unsigned(&bytes[..8]),
            Some(0x0102_0304_0506_0708)
        );
        assert_eq!(
            ByteOrder::Little.read_unsigned(&bytes[..8]),
            Some(0x0807_0605_0403_0201)
        );
    }

    #[test]
    fn a_field_wider_than_eight_bytes_reads_nothing() {
        assert_eq!(ByteOrder::Little.read_unsigned(&[0; 9]), None);
        assert_eq!(ByteOrder::Big.read_unsigned(&[0; 9]), None);
    }
}
