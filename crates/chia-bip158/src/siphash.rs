//! SipHash-2-4 and the BIP-158 hash-to-range helper.

pub(crate) fn hash_to_range_keyed(k0: u64, k1: u64, element: &[u8], f: u64) -> u64 {
    let hash = siphash24(k0, k1, element);
    ((u128::from(hash) * u128::from(f)) >> 64) as u64
}

pub(crate) fn hash_to_range(element: &[u8], f: u64) -> u64 {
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
