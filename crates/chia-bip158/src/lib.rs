//! A pure Rust port of the BIP-158 style Golomb-coded set filter used by Chia.
//!
//! The filter uses the Bitcoin Core GCS construction with the parameters
//! `k0 = 0`, `k1 = 0`, `P = 20` and `M = 1 << 20`.

use std::collections::HashSet;
use std::fmt;

#[cfg(test)]
mod core_vector_data;

/// Golomb-Rice parameter.
pub const P: u8 = 20;
/// Filter size multiplier.
pub const M: u32 = 1 << 20;
/// Maximum number of elements `N` accepted in an encoded filter, and the
/// maximum number of unique elements accepted by [`Bip158Filter::new`].
pub const MAX_SIZE: u64 = 0x0200_0000;

/// Errors that can occur while reading an encoded filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Bip158Error {
    EndOfData,
    NonCanonicalCompactSize,
    CompactSizeTooLarge,
    ExcessData,
    TooManyElements,
}

impl fmt::Display for Bip158Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::EndOfData => "VectorReader::read(): end of data",
            Self::NonCanonicalCompactSize => "non-canonical ReadCompactSize()",
            Self::CompactSizeTooLarge => "ReadCompactSize(): size too large",
            Self::ExcessData => "encoded_filter contains excess data",
            Self::TooManyElements => "N must be <= MAX_SIZE (2^25)",
        };
        f.write_str(message)
    }
}

impl std::error::Error for Bip158Error {}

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
            let mut writer = BitWriter::new();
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

fn hash_to_range_keyed(k0: u64, k1: u64, element: &[u8], f: u64) -> u64 {
    let hash = siphash24(k0, k1, element);
    ((u128::from(hash) * u128::from(f)) >> 64) as u64
}

fn hash_to_range(element: &[u8], f: u64) -> u64 {
    hash_to_range_keyed(0, 0, element, f)
}

/// Computes SipHash-2-4 with the given little-endian key words.
pub(crate) fn siphash24(k0: u64, k1: u64, data: &[u8]) -> u64 {
    let mut state = [
        k0 ^ 0x736f_6d65_7073_6575,
        k1 ^ 0x646f_7261_6e64_6f6d,
        k0 ^ 0x6c79_6765_6e65_7261,
        k1 ^ 0x7465_6462_7974_6573,
    ];

    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        let mut block = [0u8; 8];
        block.copy_from_slice(chunk);
        let message = u64::from_le_bytes(block);

        state[3] ^= message;
        sip_round(&mut state);
        sip_round(&mut state);
        state[0] ^= message;
    }

    let mut tail = (data.len() as u64) << 56;
    for (index, &byte) in chunks.remainder().iter().enumerate() {
        tail |= u64::from(byte) << (8 * index);
    }

    state[3] ^= tail;
    sip_round(&mut state);
    sip_round(&mut state);
    state[0] ^= tail;

    state[2] ^= 0xff;
    sip_round(&mut state);
    sip_round(&mut state);
    sip_round(&mut state);
    sip_round(&mut state);

    state[0] ^ state[1] ^ state[2] ^ state[3]
}

#[inline]
fn sip_round(state: &mut [u64; 4]) {
    state[0] = state[0].wrapping_add(state[1]);
    state[1] = state[1].rotate_left(13);
    state[1] ^= state[0];
    state[0] = state[0].rotate_left(32);

    state[2] = state[2].wrapping_add(state[3]);
    state[3] = state[3].rotate_left(16);
    state[3] ^= state[2];

    state[0] = state[0].wrapping_add(state[3]);
    state[3] = state[3].rotate_left(21);
    state[3] ^= state[0];

    state[2] = state[2].wrapping_add(state[1]);
    state[1] = state[1].rotate_left(17);
    state[1] ^= state[2];
    state[2] = state[2].rotate_left(32);
}

fn write_compact_size(out: &mut Vec<u8>, value: u64) {
    if value < 253 {
        out.push(value as u8);
    } else if value <= 0xffff {
        out.push(253);
        out.extend_from_slice(&(value as u16).to_le_bytes());
    } else if value <= 0xffff_ffff {
        out.push(254);
        out.extend_from_slice(&(value as u32).to_le_bytes());
    } else {
        out.push(255);
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn read_compact_size(data: &[u8], offset: &mut usize) -> Result<u64, Bip158Error> {
    let first = *data.get(*offset).ok_or(Bip158Error::EndOfData)?;
    *offset += 1;

    let value = match first {
        253 => {
            let value = u64::from(u16::from_le_bytes(read_bytes::<2>(data, offset)?));
            if value < 253 {
                return Err(Bip158Error::NonCanonicalCompactSize);
            }
            value
        }
        254 => {
            let value = u64::from(u32::from_le_bytes(read_bytes::<4>(data, offset)?));
            if value < 0x1_0000 {
                return Err(Bip158Error::NonCanonicalCompactSize);
            }
            value
        }
        255 => {
            let value = u64::from_le_bytes(read_bytes::<8>(data, offset)?);
            if value < 0x1_0000_0000 {
                return Err(Bip158Error::NonCanonicalCompactSize);
            }
            value
        }
        byte => u64::from(byte),
    };

    if value > MAX_SIZE {
        return Err(Bip158Error::CompactSizeTooLarge);
    }

    Ok(value)
}

fn read_bytes<const N: usize>(data: &[u8], offset: &mut usize) -> Result<[u8; N], Bip158Error> {
    let end = offset.checked_add(N).ok_or(Bip158Error::EndOfData)?;
    let slice = data.get(*offset..end).ok_or(Bip158Error::EndOfData)?;

    let mut bytes = [0u8; N];
    bytes.copy_from_slice(slice);
    *offset = end;

    Ok(bytes)
}

struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    filled: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            current: 0,
            filled: 0,
        }
    }

    fn push_bit(&mut self, bit: bool) {
        self.current = (self.current << 1) | u8::from(bit);
        self.filled += 1;
        if self.filled == 8 {
            self.bytes.push(self.current);
            self.current = 0;
            self.filled = 0;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.filled > 0 {
            self.bytes.push(self.current << (8 - self.filled));
        }
        self.bytes
    }
}

fn encode_value<const BITS: u8>(writer: &mut BitWriter, delta: u64) {
    let quotient = delta >> BITS;
    for _ in 0..quotient {
        writer.push_bit(true);
    }
    writer.push_bit(false);
    for bit in (0..BITS).rev() {
        writer.push_bit((delta >> bit) & 1 != 0);
    }
}

/// Encodes one Golomb-Rice delta with the Chia parameter P.
fn encode_value_p(writer: &mut BitWriter, delta: u64) {
    encode_value::<P>(writer, delta);
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_offset: usize,
    buffer: u128,
    buffered_bits: u32,
    bits_consumed: u64,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_offset: 0,
            buffer: 0,
            buffered_bits: 0,
            bits_consumed: 0,
        }
    }

    fn fill(&mut self) {
        while self.buffered_bits <= 64 {
            let remaining = self.data.len() - self.byte_offset;
            if remaining >= 8 {
                let mut word = [0u8; 8];
                word.copy_from_slice(&self.data[self.byte_offset..self.byte_offset + 8]);
                self.buffer |= u128::from(u64::from_be_bytes(word)) << (64 - self.buffered_bits);
                self.byte_offset += 8;
                self.buffered_bits += 64;
            } else if remaining > 0 {
                let byte = self.data[self.byte_offset];
                self.buffer |= u128::from(byte) << (120 - self.buffered_bits);
                self.byte_offset += 1;
                self.buffered_bits += 8;
            } else {
                break;
            }
        }
    }

    fn consume(&mut self, count: u32) {
        debug_assert!(count <= self.buffered_bits);
        self.bits_consumed += u64::from(count);
        if count >= self.buffered_bits {
            self.buffer = 0;
            self.buffered_bits = 0;
        } else {
            self.buffer <<= count;
            self.buffered_bits -= count;
        }
    }

    fn read_bits(&mut self, count: u8) -> Result<u64, Bip158Error> {
        self.fill();
        let count = u32::from(count);
        if self.buffered_bits < count {
            return Err(Bip158Error::EndOfData);
        }
        if count == 0 {
            return Ok(0);
        }
        let value = (self.buffer >> (128 - count)) as u64;
        self.consume(count);
        Ok(value)
    }

    fn consumed_bytes(&self) -> usize {
        self.bits_consumed.div_ceil(8) as usize
    }
}

fn decode_value<const BITS: u8>(reader: &mut BitReader<'_>) -> Result<u64, Bip158Error> {
    let mut quotient = 0u64;
    loop {
        reader.fill();
        if reader.buffered_bits == 0 {
            return Err(Bip158Error::EndOfData);
        }

        let ones = reader.buffer.leading_ones().min(reader.buffered_bits);
        quotient = quotient.wrapping_add(u64::from(ones));

        if ones < reader.buffered_bits {
            reader.consume(ones + 1);
            break;
        }
        reader.consume(ones);
    }
    let remainder = reader.read_bits(BITS)?;
    Ok((quotient << BITS).wrapping_add(remainder))
}

/// Decodes one Golomb-Rice value with the Chia parameter P.
fn decode_value_p(reader: &mut BitReader<'_>) -> Result<u64, Bip158Error> {
    decode_value::<P>(reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_vector_data::CORE_VECTORS;
    use rand::Rng;
    use rand::SeedableRng;
    use rand_chacha::ChaCha20Rng;

    const SIPHASH_K0: u64 = 0x0706_0504_0302_0100;
    const SIPHASH_K1: u64 = 0x0f0e_0d0c_0b0a_0908;

    const SIPHASH_VECTORS: [u64; 16] = [
        0x726f_db47_dd0e_0e31,
        0x74f8_39c5_93dc_67fd,
        0x0d6c_8009_d9a9_4f5a,
        0x8567_6696_d7fb_7e2d,
        0xcf27_94e0_2771_87b7,
        0x1876_5564_cd99_a68d,
        0xcbc9_466e_58fe_e3ce,
        0xab02_00f5_8b01_d137,
        0x93f5_f579_9a93_2462,
        0x9e00_82df_0ba9_e4b0,
        0x7a5d_bbc5_94dd_b9f3,
        0xf4b3_2f46_226b_ada7,
        0x751e_8fbc_860e_e5fb,
        0x14ea_5627_c084_3d90,
        0xf723_ca90_8e7a_f2ee,
        0xa129_ca61_49be_45e5,
    ];

    #[test]
    fn siphash_reference_vectors() {
        for (length, &expected) in SIPHASH_VECTORS.iter().enumerate() {
            let message: Vec<u8> = (0..length).map(|byte| byte as u8).collect();
            assert_eq!(
                siphash24(SIPHASH_K0, SIPHASH_K1, &message),
                expected,
                "message length {length}"
            );
        }
    }

    fn sha256_elements() -> [Vec<u8>; 3] {
        [
            hex::decode("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
                .unwrap(),
            hex::decode("3608bca1e44ea6c4d268eb6db02260269892c0b42b86bbf1e77a6fa16c3c9282")
                .unwrap(),
            hex::decode("a665a45920422f9d417e4867efdc4fb8a04a1f3fff1fa07e998e86f7f7a27ae3")
                .unwrap(),
        ]
    }

    #[test]
    fn reference_encoding() {
        let elements = sha256_elements();
        let filter = Bip158Filter::new(elements.iter()).unwrap();

        assert_eq!(filter.encoded(), &[3, 174, 90, 204, 224, 219, 7, 253, 91]);
        assert_eq!(filter.n(), 3);

        for element in &elements {
            assert!(filter.matches(element));
        }
        assert!(filter.match_any(elements.iter()));
        assert!(!filter.match_any(std::iter::empty::<&[u8]>()));
        assert!(!filter.matches(b"not-present-1"));
        assert!(!filter.matches(b"not-present-2"));
    }

    #[test]
    fn empty_and_single_empty_element() {
        let filter = Bip158Filter::new(std::iter::empty::<&[u8]>()).unwrap();
        assert_eq!(filter.encoded(), &[0]);
        assert_eq!(filter.n(), 0);
        assert!(!filter.matches(b"anything"));
        assert!(!filter.match_any([b"anything".as_slice()]));

        let empty: &[u8] = &[];
        let filter = Bip158Filter::new([empty]).unwrap();
        assert_eq!(filter.encoded(), &[1, 15, 73, 32]);
        assert_eq!(filter.n(), 1);
        assert!(filter.matches(empty));
    }

    #[test]
    fn duplicates_match_single() {
        let element = sha256_elements()[0].clone();
        let single = Bip158Filter::new([element.clone()]).unwrap();
        let duplicate = Bip158Filter::new([element.clone(), element.clone()]).unwrap();

        assert_eq!(single.encoded(), duplicate.encoded());
        assert_eq!(duplicate.n(), 1);
    }

    #[test]
    fn decoding_errors_and_validation() {
        assert!(Bip158Filter::from_encoded(&[0]).is_ok());
        assert_eq!(
            Bip158Filter::from_encoded(&[]).unwrap_err(),
            Bip158Error::EndOfData
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[3, 174, 90]).unwrap_err(),
            Bip158Error::EndOfData
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[1]).unwrap_err(),
            Bip158Error::EndOfData
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[3, 174, 90, 204, 224, 219, 7, 253, 91, 0]).unwrap_err(),
            Bip158Error::ExcessData
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[0, 0]).unwrap_err(),
            Bip158Error::ExcessData
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[253, 1, 0]).unwrap_err(),
            Bip158Error::NonCanonicalCompactSize
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[254, 0, 0, 0, 3]).unwrap_err(),
            Bip158Error::CompactSizeTooLarge
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[255, 0, 0, 0, 0, 1, 0, 0, 0]).unwrap_err(),
            Bip158Error::CompactSizeTooLarge
        );
        assert_eq!(
            Bip158Filter::from_encoded(&[254, 0, 0, 1, 0]).unwrap_err(),
            Bip158Error::EndOfData
        );

        let padded = [3, 174, 90, 204, 224, 219, 7, 253, 92];
        let filter = Bip158Filter::from_encoded(&padded).unwrap();
        assert_eq!(filter.encoded(), &padded);

        let mut long_run = vec![1];
        long_run.extend(std::iter::repeat_n(0xff, 4096));
        assert_eq!(
            Bip158Filter::from_encoded(&long_run).unwrap_err(),
            Bip158Error::EndOfData
        );
    }

    #[test]
    fn decoding_large_unary_runs_and_word_boundaries() {
        let element = b"large unary run element".to_vec();
        let filter = Bip158Filter::new([element.clone()]).unwrap();
        let decoded = Bip158Filter::from_encoded(filter.encoded()).unwrap();
        assert_eq!(decoded.encoded(), filter.encoded());
        assert!(decoded.matches(&element));

        let mut long_run = vec![1];
        long_run.extend(std::iter::repeat_n(0xff, 8192));
        assert_eq!(
            Bip158Filter::from_encoded(&long_run).unwrap_err(),
            Bip158Error::EndOfData
        );

        let payload = [0xff, 0xff, 0xff, 0x00, 0x09, 0x18];
        let mut encoded = vec![1];
        encoded.extend_from_slice(&payload);
        let decoded = Bip158Filter::from_encoded(&encoded).unwrap();
        assert_eq!(decoded.encoded(), &encoded);
        assert_eq!(decoded.n(), 1);

        let mut reader = BitReader::new(&payload);
        assert_eq!(decode_value::<P>(&mut reader).unwrap(), 0x0180_0123);
        assert_eq!(reader.consumed_bytes(), payload.len());

        for delta in [
            0u64,
            1,
            (1 << P) - 1,
            1 << P,
            (7 << P) | 0xabc,
            (64 << P) | 0x12345,
            (1000 << P) | 0x54321,
        ] {
            let mut writer = BitWriter::new();
            encode_value::<P>(&mut writer, delta);
            let payload = writer.finish();
            let mut reader = BitReader::new(&payload);
            assert_eq!(decode_value::<P>(&mut reader).unwrap(), delta);
            assert_eq!(reader.consumed_bytes(), payload.len());
        }
    }

    #[test]
    fn compact_size_prefix_and_large_round_trip() {
        let elements: Vec<Vec<u8>> = (0..70000u32)
            .map(|index| index.to_be_bytes().to_vec())
            .collect();
        let filter = Bip158Filter::new(elements.iter()).unwrap();
        let encoded = filter.encoded();
        assert_eq!(encoded[0], 254);
        assert_eq!(&encoded[1..5], &70000u32.to_le_bytes());
        assert_eq!(filter.n(), 70000);

        let decoded = Bip158Filter::from_encoded(encoded).unwrap();
        assert_eq!(decoded.encoded(), encoded);
        assert_eq!(decoded.n(), filter.n());
        for element in elements.iter().step_by(997) {
            assert!(decoded.matches(element));
        }
        assert!(!decoded.matches(b"not-an-element"));

        let below: Vec<Vec<u8>> = (0..65535u32)
            .map(|index| index.to_be_bytes().to_vec())
            .collect();
        let filter = Bip158Filter::new(below.iter()).unwrap();
        assert_eq!(filter.encoded()[0], 253);

        let at: Vec<Vec<u8>> = (0..65536u32)
            .map(|index| index.to_be_bytes().to_vec())
            .collect();
        let filter = Bip158Filter::new(at.iter()).unwrap();
        assert_eq!(filter.encoded()[0], 254);
    }

    #[test]
    fn compact_size_boundaries() {
        for (value, expected) in [
            (252u64, vec![252u8]),
            (253, vec![253, 253, 0]),
            (0xffff, vec![253, 255, 255]),
            (0x1_0000, vec![254, 0, 0, 1, 0]),
        ] {
            let mut encoded = Vec::new();
            write_compact_size(&mut encoded, value);
            assert_eq!(encoded, expected);

            let mut offset = 0;
            assert_eq!(read_compact_size(&encoded, &mut offset).unwrap(), value);
            assert_eq!(offset, encoded.len());
        }
    }

    #[test]
    fn round_trip_random_sets() {
        let mut rng = ChaCha20Rng::seed_from_u64(0x5eed_b158);

        let mut sizes = vec![1usize, 2, 3, 10, 100, 1000, 1999, 2000];
        for _ in 0..20 {
            sizes.push(rng.random_range(1..=2000));
        }

        for size in sizes {
            let elements: Vec<Vec<u8>> = (0..size)
                .map(|_| {
                    let length = rng.random_range(0..64);
                    (0..length).map(|_| rng.random::<u8>()).collect()
                })
                .collect();

            let filter = Bip158Filter::new(elements.iter()).unwrap();
            let decoded = Bip158Filter::from_encoded(filter.encoded()).unwrap();

            assert_eq!(decoded.encoded(), filter.encoded());
            assert_eq!(decoded.n(), filter.n());

            for element in &elements {
                assert!(decoded.matches(element));
            }
        }
    }

    fn compact_size_len(value: u64) -> usize {
        if value < 253 {
            1
        } else if value <= 0xffff {
            3
        } else if value <= 0xffff_ffff {
            5
        } else {
            9
        }
    }

    #[test]
    fn reject_too_many_elements_in_header() {
        let mut encoded = vec![254u8];
        encoded.extend_from_slice(&((MAX_SIZE + 1) as u32).to_le_bytes());
        assert_eq!(
            Bip158Filter::from_encoded(&encoded).unwrap_err(),
            Bip158Error::CompactSizeTooLarge
        );

        let mut encoded = vec![255u8];
        encoded.extend_from_slice(&0x1_0000_0000u64.to_le_bytes());
        assert_eq!(
            Bip158Filter::from_encoded(&encoded).unwrap_err(),
            Bip158Error::CompactSizeTooLarge
        );

        let mut encoded = vec![254u8];
        encoded.extend_from_slice(&(MAX_SIZE as u32).to_le_bytes());
        assert_eq!(
            Bip158Filter::from_encoded(&encoded).unwrap_err(),
            Bip158Error::EndOfData
        );
    }

    #[test]
    fn payload_offset_and_matching() {
        fn check(elements: &[Vec<u8>], expected_prefix: usize) {
            let filter = Bip158Filter::new(elements.iter()).unwrap();
            assert_eq!(filter.payload_offset, expected_prefix);
            assert_eq!(compact_size_len(u64::from(filter.n())), expected_prefix);

            let decoded = Bip158Filter::from_encoded(filter.encoded()).unwrap();
            assert_eq!(decoded.payload_offset, filter.payload_offset);
            assert_eq!(decoded.n(), filter.n());
            assert_eq!(decoded.encoded(), filter.encoded());

            let stride = elements.len().div_ceil(256).max(1);
            for element in elements.iter().step_by(stride) {
                assert!(filter.matches(element));
                assert!(decoded.matches(element));
            }

            assert!(!filter.match_any(std::iter::empty::<&[u8]>()));
            assert!(!decoded.match_any(std::iter::empty::<&[u8]>()));

            if !elements.is_empty() {
                assert!(filter.match_any(elements.iter()));
                assert!(decoded.match_any(elements.iter()));
            }

            let absent = (0u32..1024)
                .map(|index| format!("absent-{index}").into_bytes())
                .find(|candidate| !filter.matches(candidate))
                .expect("an absent element exists");
            assert!(!decoded.matches(&absent));
        }

        check(&[], 1);

        check(&[b"single".to_vec()], 1);

        let few: Vec<Vec<u8>> = (0..10u32)
            .map(|index| format!("element-{index}").into_bytes())
            .collect();
        check(&few, 1);

        let medium: Vec<Vec<u8>> = (0..253u32)
            .map(|index| index.to_be_bytes().to_vec())
            .collect();
        check(&medium, 3);

        let large: Vec<Vec<u8>> = (0..70000u32)
            .map(|index| index.to_be_bytes().to_vec())
            .collect();
        check(&large, 5);
    }

    /// Covers the btcutil#141 case where an element hashes to 0 in the filter range.
    #[test]
    fn zero_hash_element_matches() {
        // Brute forcing big-endian u32 counters with F = 1 * 2^20, the first
        // counter whose element hashes to range value 0 is 249714.
        let element = [0x00, 0x03, 0xcf, 0x72];
        assert_eq!(element, 249_714_u32.to_be_bytes());
        assert_eq!(hash_to_range(&element, 1 << 20), 0);

        let filter = Bip158Filter::new([element]).unwrap();
        assert!(filter.matches(&element));

        let decoded = Bip158Filter::from_encoded(filter.encoded()).unwrap();
        assert!(decoded.matches(&element));

        // N = 1 and the single delta is 0: unary 0 followed by 20 zero bits
        // gives 21 zero payload bits, i.e. bytes [1, 0, 0, 0].
        assert_eq!(filter.encoded(), &[1, 0, 0, 0]);

        assert!(!filter.matches(&[0x00, 0x03, 0xcf, 0x73]));
    }

    /// Covers a zero delta in the middle of the Golomb-Rice stream.
    #[test]
    fn delta_zero_mid_stream() {
        let a: &[u8] = &[0x00, 0x00, 0x02, 0x92];
        let b: &[u8] = &[0x00, 0x00, 0x07, 0xaf];
        let c: &[u8] = &[0x63, 0x00, 0x01];
        let f = 3 * (1 << 20);

        assert_eq!(hash_to_range(a, f), 1_869_249);
        assert_eq!(hash_to_range(b, f), 1_869_249);
        assert_eq!(hash_to_range(c, f), 2_639_098);

        let expected = [3, 178, 23, 4, 0, 0, 11, 191, 57];
        let filter = Bip158Filter::new([a, b, c]).unwrap();
        assert_eq!(filter.encoded(), &expected);

        let decoded = Bip158Filter::from_encoded(&expected).unwrap();
        assert_eq!(decoded.n(), 3);

        for element in [a, b, c] {
            assert!(filter.matches(element));
            assert!(decoded.matches(element));
        }
        assert!(filter.match_any([a]));
        assert!(filter.match_any([b]));
        assert!(filter.match_any([c]));

        let mut reader = BitReader::new(&expected[1..]);
        let values: Vec<u64> = (0..3)
            .map(|_| decode_value::<P>(&mut reader).unwrap())
            .collect();
        assert_eq!(values, [1_869_249, 0, 769_849]);
    }

    /// Covers rust-bitcoin#4964: empty queries never match, even non-empty filters.
    #[test]
    fn match_any_empty_iterator_on_non_empty_filter() {
        let elements = sha256_elements();
        let filter = Bip158Filter::new(elements.iter()).unwrap();
        assert!(!filter.match_any(std::iter::empty::<&[u8]>()));

        let no_queries: Vec<Vec<u8>> = Vec::new();
        assert!(!filter.match_any(no_queries));

        let empty_filter = Bip158Filter::new(std::iter::empty::<&[u8]>()).unwrap();
        assert!(!empty_filter.match_any([b"non-empty".as_slice()]));
        assert!(!empty_filter.match_any([b"".as_slice()]));
    }

    /// Covers acceptance of non-zero padding bits while preserving the input bytes.
    #[test]
    fn non_zero_padding_bits_accepted_verbatim() {
        let empty: &[u8] = &[];
        let canonical = Bip158Filter::new([empty]).unwrap();
        assert_eq!(canonical.encoded(), &[1, 15, 73, 32]);

        // The same 21 payload bits, but the three padding bits are 0b101.
        let padded = [1, 15, 73, 37];
        let filter = Bip158Filter::from_encoded(&padded).unwrap();
        assert_eq!(filter.encoded(), &padded);
        assert_eq!(filter.n(), 1);
        assert!(filter.matches(empty));
        // Bitcoin Core does not check padding bits either, so this is accepted
        // even though it is not byte-for-byte equal to the canonical encoding.
        assert_ne!(filter, canonical);
    }

    // These helpers are parameterised over the Golomb-Rice parameter and take
    // the SipHash keys, multiplier and size at runtime so they can reproduce
    // Bitcoin Core's BIP-158 test vectors. The only production changes needed
    // were the const-generic parameters on encode/decode_value and the keyed
    // hash helper; they behave identically for the Chia parameters
    // (k0 = k1 = 0, P = 20, M = 2^20).
    fn build_with_params<const BITS: u8>(
        k0: u64,
        k1: u64,
        m: u32,
        elements: &[Vec<u8>],
    ) -> Vec<u8> {
        let unique: HashSet<Vec<u8>> = elements.iter().cloned().collect();
        let n = unique.len() as u32;
        let f = u64::from(n) * u64::from(m);

        let mut values: Vec<u64> = unique
            .iter()
            .map(|element| hash_to_range_keyed(k0, k1, element, f))
            .collect();
        values.sort_unstable();

        let mut encoded = Vec::new();
        write_compact_size(&mut encoded, u64::from(n));
        if n > 0 {
            let mut writer = BitWriter::new();
            let mut last = 0u64;
            for value in values {
                encode_value::<BITS>(&mut writer, value.wrapping_sub(last));
                last = value;
            }
            encoded.extend_from_slice(&writer.finish());
        }
        encoded
    }

    fn decode_with_params<const BITS: u8>(encoded: &[u8]) -> Result<Vec<u64>, Bip158Error> {
        let mut offset = 0usize;
        let n = read_compact_size(encoded, &mut offset)?;

        let mut reader = BitReader::new(&encoded[offset..]);
        let mut values = Vec::new();
        let mut value = 0u64;
        for _ in 0..n {
            value = value.wrapping_add(decode_value::<BITS>(&mut reader)?);
            values.push(value);
        }

        if offset + reader.consumed_bytes() < encoded.len() {
            return Err(Bip158Error::ExcessData);
        }
        Ok(values)
    }

    fn match_with_params<const BITS: u8>(
        k0: u64,
        k1: u64,
        m: u32,
        encoded: &[u8],
        element: &[u8],
    ) -> bool {
        let Ok(values) = decode_with_params::<BITS>(encoded) else {
            return false;
        };
        let n = values.len() as u64;
        if n == 0 {
            return false;
        }
        let target = hash_to_range_keyed(k0, k1, element, n * u64::from(m));
        values.binary_search(&target).is_ok()
    }

    /// Cross-checks the codec primitives (Golomb-Rice encode/decode, bit streams,
    /// CompactSize and hash-to-range) against Bitcoin Core's basic filter vectors.
    /// It does not drive Bip158Filter itself, which uses the fixed Chia parameters.
    #[test]
    fn core_blockfilter_vectors() {
        const ABSENT: &[u8] = b"definitely-not-an-element-of-the-filter";

        for vector in CORE_VECTORS {
            let height = vector.height;
            let note = vector.note;
            let label = format!("height {height} ({note})");

            let mut internal = hex::decode(vector.block_hash).unwrap();
            internal.reverse();
            let k0 = u64::from_le_bytes(internal[..8].try_into().unwrap());
            let k1 = u64::from_le_bytes(internal[8..16].try_into().unwrap());

            let elements: Vec<Vec<u8>> = vector
                .elements
                .iter()
                .map(|element| hex::decode(element).unwrap())
                .collect();
            let expected = hex::decode(vector.filter).unwrap();

            let built = build_with_params::<19>(k0, k1, 784_931, &elements);
            assert_eq!(built, expected, "{label}");

            let decoded = decode_with_params::<19>(&expected).unwrap();
            assert_eq!(decoded.len(), elements.len(), "{label}");
            assert!(decoded.windows(2).all(|pair| pair[0] <= pair[1]), "{label}");

            for element in &elements {
                assert!(
                    match_with_params::<19>(k0, k1, 784_931, &expected, element),
                    "{label}"
                );
            }

            if elements.is_empty() {
                assert_eq!(expected, vec![0], "{label}");
                assert!(
                    !match_with_params::<19>(k0, k1, 784_931, &expected, b""),
                    "{label}"
                );
            } else {
                assert!(
                    !match_with_params::<19>(k0, k1, 784_931, &expected, ABSENT),
                    "{label}"
                );
            }
        }
    }
}
