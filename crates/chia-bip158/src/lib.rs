//! A pure Rust port of the BIP-158 style Golomb-coded set filter used by Chia.
//!
//! The filter uses the Bitcoin Core GCS construction with the parameters
//! `k0 = 0`, `k1 = 0`, `P = 20` and `M = 1 << 20`.

use std::collections::HashSet;

use crate::compact_size::{read_compact_size, write_compact_size};
use crate::golomb::{BitReader, BitWriter, decode_value_p, encode_value_p};
use crate::siphash::hash_to_range;

mod compact_size;
mod error;
mod golomb;
mod siphash;

#[cfg(test)]
mod core_vector_data;

#[cfg(test)]
mod tests;

pub use error::Bip158Error;

/// Golomb-Rice parameter.
pub const P: u8 = 20;
/// Filter size multiplier.
pub const M: u32 = 1 << 20;
/// Maximum number of elements `N` accepted in an encoded filter, and the
/// maximum number of unique elements accepted by [`Bip158Filter::new`].
pub const MAX_SIZE: u64 = 0x0200_0000;

/// A Golomb-coded set filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bip158Filter {
    n: u32,
    f: u64,
    encoded: Vec<u8>,
    payload_offset: usize,
}

impl Bip158Filter {
    /// Constructs a filter from an iterator of byte strings.
    ///
    /// Elements are deduplicated by exact byte content before hashing.
    ///
    /// Returns [`Bip158Error::TooManyElements`] if there are more than
    /// [`MAX_SIZE`] unique elements.
    pub fn new<I, T>(elements: I) -> Result<Self, Bip158Error>
    where
        I: IntoIterator<Item = T>,
        T: AsRef<[u8]>,
    {
        let unique: HashSet<Vec<u8>> = elements
            .into_iter()
            .map(|element| element.as_ref().to_vec())
            .collect();

        let count = unique.len();
        if u64::try_from(count).map_or(true, |c| c > MAX_SIZE) {
            return Err(Bip158Error::TooManyElements);
        }
        // count <= MAX_SIZE < u32::MAX, so this cast cannot truncate.
        let n = count as u32;
        let f = u64::from(n) * u64::from(M);

        let mut values: Vec<u64> = unique
            .into_iter()
            .map(|element| hash_to_range(&element, f))
            .collect();
        values.sort_unstable();

        let mut encoded = Vec::new();
        write_compact_size(&mut encoded, u64::from(n));
        let payload_offset = encoded.len();

        if n > 0 {
            let mut writer = BitWriter::with_capacity(count);
            let mut last = 0u64;
            for value in values {
                let delta = value.wrapping_sub(last);
                encode_value_p(&mut writer, delta);
                last = value;
            }
            encoded.extend_from_slice(&writer.finish());
        }

        Ok(Self {
            n,
            f,
            encoded,
            payload_offset,
        })
    }

    /// Parses and validates an encoded filter.
    ///
    /// The original bytes are retained verbatim so that [`Self::encoded`]
    /// returns exactly the input.
    pub fn from_encoded(encoded: &[u8]) -> Result<Self, Bip158Error> {
        let mut offset = 0usize;
        let count = read_compact_size(encoded, &mut offset)?;
        let payload_offset = offset;
        // read_compact_size rejects values > MAX_SIZE < u32::MAX, so this cast
        // cannot truncate.
        let n = count as u32;
        let f = u64::from(n) * u64::from(M);

        let mut reader = BitReader::new(&encoded[offset..]);
        for _ in 0..n {
            decode_value_p(&mut reader)?;
        }

        if offset + reader.consumed_bytes() < encoded.len() {
            return Err(Bip158Error::ExcessData);
        }

        Ok(Self {
            n,
            f,
            encoded: encoded.to_vec(),
            payload_offset,
        })
    }

    /// Returns the verbatim encoded filter.
    pub fn encoded(&self) -> &[u8] {
        &self.encoded
    }

    /// Returns the number of elements in the filter.
    pub fn n(&self) -> u32 {
        self.n
    }

    /// Returns whether the filter may contain `element`.
    pub fn matches(&self, element: &[u8]) -> bool {
        self.match_any(std::iter::once(element))
    }

    /// Returns whether the filter may contain any of `elements`.
    ///
    /// Query elements are deduplicated by exact byte content and their hashed
    /// values are sorted before the filter is walked, matching Bitcoin Core's
    /// `GCSFilter::MatchInternal`.
    pub fn match_any<I, T>(&self, elements: I) -> bool
    where
        I: IntoIterator<Item = T>,
        T: AsRef<[u8]>,
    {
        if self.n == 0 {
            return false;
        }

        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        let mut queries: Vec<u64> = Vec::new();
        for element in elements {
            let bytes = element.as_ref();
            if seen.insert(bytes.to_vec()) {
                queries.push(hash_to_range(bytes, self.f));
            }
        }
        if queries.is_empty() {
            return false;
        }
        queries.sort_unstable();

        let mut reader = BitReader::new(&self.encoded[self.payload_offset..]);
        let mut value = 0u64;
        let mut index = 0usize;

        for _ in 0..self.n {
            let Ok(delta) = decode_value_p(&mut reader) else {
                return false;
            };
            value = value.wrapping_add(delta);
            loop {
                if index == queries.len() {
                    return false;
                } else if queries[index] == value {
                    return true;
                } else if queries[index] > value {
                    break;
                }
                index += 1;
            }
        }

        false
    }
}
