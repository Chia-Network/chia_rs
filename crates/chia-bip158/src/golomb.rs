//! Golomb-Rice encoding and decoding used by the BIP-158 filter.

use crate::P;
use crate::error::Bip158Error;

pub(crate) struct BitWriter {
    bytes: Vec<u8>,
    current: u8,
    filled: u8,
}

impl BitWriter {
    pub(crate) fn new() -> Self {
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

    pub(crate) fn finish(mut self) -> Vec<u8> {
        if self.filled > 0 {
            self.bytes.push(self.current << (8 - self.filled));
        }
        self.bytes
    }
}

pub(crate) fn encode_value<const BITS: u8>(writer: &mut BitWriter, delta: u64) {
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
