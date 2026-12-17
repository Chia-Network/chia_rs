//! Unit tests for the BIP-158 filter implementation.

use super::*;
use crate::core_vector_data::CORE_VECTORS;
use crate::golomb::{decode_value, encode_value};
use crate::siphash::{hash_to_range_keyed, siphash24};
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
        hex::decode("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap(),
        hex::decode("3608bca1e44ea6c4d268eb6db02260269892c0b42b86bbf1e77a6fa16c3c9282").unwrap(),
        hex::decode("a665a45920422f9d417e4867efdc4fb8a04a1f3fff1fa07e998e86f7f7a27ae3").unwrap(),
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
        (63 << P) | 1,
        (65 << P) | 1,
        1_000_000 << P,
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

/// Packs `(value, count)` writes MSB-first, zero-padding the final byte.
fn pack_bits_reference(writes: &[(u64, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut byte = 0u8;
    let mut used = 0u32;
    for &(value, count) in writes {
        for bit in (0..count).rev() {
            byte = (byte << 1) | ((value >> bit) & 1) as u8;
            used += 1;
            if used == 8 {
                out.push(byte);
                byte = 0;
                used = 0;
            }
        }
    }
    if used > 0 {
        out.push(byte << (8 - used));
    }
    out
}

/// Writes every (value, count) pair to a fresh BitWriter and returns the finished bytes.
fn write_all(writes: &[(u64, u32)]) -> Vec<u8> {
    let mut writer = BitWriter::with_capacity(0);
    for &(value, count) in writes {
        writer.write_bits(value, count);
    }
    writer.finish()
}

#[test]
fn bit_writer_matches_bit_by_bit_reference() {
    let mut rng = ChaCha20Rng::seed_from_u64(0xb158_5eed);

    // Case A: random write sequences, including zero-length and 64-bit writes.
    for _ in 0..2000 {
        let writes: Vec<(u64, u32)> = (0..rng.random_range(1..=40))
            .map(|_| (rng.random::<u64>(), rng.random_range(0..=64)))
            .collect();
        assert_eq!(write_all(&writes), pack_bits_reference(&writes));
    }

    // Case B: totals around word boundaries, split into fixed-size chunks.
    for k in 0..3u32 {
        for r in 0..64u32 {
            let total = k * 64 + r;
            for split in 1..=64u32 {
                let mut writes = Vec::new();
                let mut left = total;
                let mut value = 0xdead_beef_1234_5678u64;
                while left > 0 {
                    let count = split.min(left);
                    writes.push((value, count));
                    value = value.rotate_left(7) ^ u64::from(count);
                    left -= count;
                }
                assert_eq!(write_all(&writes), pack_bits_reference(&writes));
            }
        }
    }
}

// These helpers are parameterised over the Golomb-Rice parameter and take
// the SipHash keys, multiplier and size at runtime so they can reproduce
// Bitcoin Core's BIP-158 test vectors. The only production changes needed
// were the const-generic parameters on encode/decode_value and the keyed
// hash helper; they behave identically for the Chia parameters
// (k0 = k1 = 0, P = 20, M = 2^20).
fn build_with_params<const BITS: u8>(k0: u64, k1: u64, m: u32, elements: &[Vec<u8>]) -> Vec<u8> {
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
