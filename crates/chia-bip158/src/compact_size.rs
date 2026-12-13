//! Bitcoin-style CompactSize encoding and decoding helpers.

use crate::MAX_SIZE;
use crate::error::Bip158Error;

pub(crate) fn write_compact_size(out: &mut Vec<u8>, value: u64) {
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

pub(crate) fn read_compact_size(data: &[u8], offset: &mut usize) -> Result<u64, Bip158Error> {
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
