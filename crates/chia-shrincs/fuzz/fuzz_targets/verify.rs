#![no_main]

use chia_shrincs::{PublicKey, verify};
use hex_literal::hex;
use libfuzzer_sys::fuzz_target;

// Reference vectors from the crate README, for leaves 0 and 0x1234 respectively.
const MESSAGE: [u8; 3] = *b"abc";
const FIXTURES: [(PublicKey, &[u8]); 2] = [
    (
        hex!("efd16dbd0c62a84ac363460e39ad59f42ffb3b74204e4cce61f4f80fe019bdbe"),
        include_bytes!("../fixtures/one-level.sig"),
    ),
    (
        hex!("b11464d27b6f5381f02a5daecf70ac744d6840672fee85b8e4d0cd649a5a9c4d"),
        include_bytes!("../fixtures/two-level.sig"),
    ),
];

fuzz_target!(
    init: {
        for (key, signature) in FIXTURES {
            assert!(verify(&key, &MESSAGE, signature));
        }
    },
    |input: (bool, u8, u16)| {
        let (two_levels, field, bit) = input;
        let (mut key, signature) = FIXTURES[usize::from(two_levels)];
        let mut signature = signature.to_vec();
        let mut message = MESSAGE;
        let bytes: &mut [u8] = match field % 3 {
            0 => &mut key,
            1 => &mut message,
            _ => &mut signature,
        };
        let byte = usize::from(bit / 8) % bytes.len();
        bytes[byte] ^= 1 << (bit % 8);
        assert!(!verify(&key, &message, &signature));
    }
);
