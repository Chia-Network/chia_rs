//! Golomb-Rice encoding and decoding used by the BIP-158 filter.

use crate::P;
use crate::error::Bip158Error;

/// Buffers bits in a u64 accumulator, most significant bit first.
/// Invariant: `bits` is the number of pending bits in the low bits of
/// `accumulator` and is always less than 64 between calls.
pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    accumulator: u64,
    bits: u32,
}

/// Returns a mask of the low `count` bits; `count >= 64` gives all ones.
const fn bit_mask(count: u32) -> u64 {
    if count >= 64 {
        u64::MAX
    } else {
        (1u64 << count) - 1
    }
}

impl BitWriter {
    pub(crate) fn with_capacity(element_count: usize) -> Self {
        // About P + 2 bits per element on average, plus one flush word.
        let capacity = element_count.saturating_mul(usize::from(P) + 2) / 8 + 8;
        Self {
            bytes: Vec::with_capacity(capacity),
            accumulator: 0,
            bits: 0,
        }
    }

    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::with_capacity(0)
    }

    fn flush_word(&mut self) {
        self.bytes
            .extend_from_slice(&self.accumulator.to_be_bytes());
        self.accumulator = 0;
        self.bits = 0;
    }

    /// Appends the low `count` bits of `value`, most significant bit first.
    /// `count` must be at most 64; bits of `value` above `count` are ignored.
    pub(crate) fn write_bits(&mut self, value: u64, count: u32) {
        if count == 0 {
            return;
        }
        debug_assert!(count <= 64);
        let value = value & bit_mask(count);

        // Required: the fit path below would shift accumulator by 64 here.
        if self.bits == 0 && count == 64 {
            self.bytes.extend_from_slice(&value.to_be_bytes());
            return;
        }

        let space = 64 - self.bits;
        if count <= space {
            self.accumulator = (self.accumulator << count) | value;
            self.bits += count;
            if self.bits == 64 {
                self.flush_word();
            }
            return;
        }

        let take = space;
        let chunk = value >> (count - take);
        self.accumulator = (self.accumulator << take) | chunk;
        self.flush_word();

        let remaining = count - take;
        self.accumulator = value & bit_mask(remaining);
        self.bits = remaining;
    }

    pub(crate) fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let byte_count = self.bits.div_ceil(8);
            let pad = byte_count * 8 - self.bits;
            let padded = self.accumulator << pad;
            self.bytes
                .extend_from_slice(&padded.to_be_bytes()[8 - byte_count as usize..]);
        }
        self.bytes
    }
}

pub(crate) fn encode_value<const BITS: u8>(writer: &mut BitWriter, delta: u64) {
    const { assert!(BITS < 64) };
    let mut quotient = delta >> BITS;
    while quotient >= 64 {
        writer.write_bits(u64::MAX, 64);
        quotient -= 64;
    }
    if quotient > 0 {
        writer.write_bits(u64::MAX, quotient as u32);
    }
    writer.write_bits(0, 1);
    writer.write_bits(delta, u32::from(BITS));
}

/// Encodes one Golomb-Rice delta with the Chia parameter P.
pub(crate) fn encode_value_p(writer: &mut BitWriter, delta: u64) {
    encode_value::<P>(writer, delta);
}

// #[inline] lets the hot BitReader helpers be inlined across codegen units;
// without it decode and matching are ~20-30% slower.
pub(crate) struct BitReader<'a> {
    data: &'a [u8],
    byte_offset: usize,
    buffer: u128,
    buffered_bits: u32,
    bits_consumed: u64,
}

impl<'a> BitReader<'a> {
    #[inline]
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_offset: 0,
            buffer: 0,
            buffered_bits: 0,
            bits_consumed: 0,
        }
    }

    #[inline]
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

    #[inline]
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

    #[inline]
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

    #[inline]
    pub(crate) fn consumed_bytes(&self) -> usize {
        self.bits_consumed.div_ceil(8) as usize
    }
}

pub(crate) fn decode_value<const BITS: u8>(reader: &mut BitReader<'_>) -> Result<u64, Bip158Error> {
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
pub(crate) fn decode_value_p(reader: &mut BitReader<'_>) -> Result<u64, Bip158Error> {
    decode_value::<P>(reader)
}
