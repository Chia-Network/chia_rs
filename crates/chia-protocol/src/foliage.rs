use std::io::Cursor;

use chia_sha2::Sha256;
use chia_streamable_macro::streamable;
use chia_traits::{Error, Result, Streamable};

use crate::Bytes32;
use crate::Coin;
use crate::PoolTarget;
use crate::ShrincsSignature;
use chia_bls::G2Element;

#[streamable]
pub struct TransactionsInfo {
    // Information that goes along with each transaction block
    generator_root: Bytes32, // sha256 of the block generator in this block
    generator_refs_root: Bytes32, // sha256 of the concatenation of the generator ref list entries
    aggregated_signature: G2Element,
    fees: u64, // This only includes user fees, not block rewards
    cost: u64, // This is the total cost of this block, including CLVM cost, cost of program size and conditions
    reward_claims_incorporated: Vec<Coin>, // These can be in any order
}

#[streamable]
pub struct FoliageTransactionBlock {
    // Information that goes along with each transaction block that is relevant for light clients
    prev_transaction_block_hash: Bytes32,
    timestamp: u64,
    filter_hash: Bytes32,
    additions_root: Bytes32,
    removals_root: Bytes32,
    transactions_info_hash: Bytes32,
}

#[streamable(no_streamable)]
pub struct FoliageBlockData {
    // Part of the block that is signed by the plot key
    unfinished_reward_block_hash: Bytes32,
    pool_target: PoolTarget,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    pool_signature: Option<Box<G2Element>>, // Iff ProofOfSpace has a pool pk
    farmer_reward_puzzle_hash: Bytes32,
    extension_data: Bytes32, // Used for future updates. Can be any 32 byte value initially
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    #[cfg_attr(feature = "serde", serde(default))]
    version: u8,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    end_of_slot_hash: Option<Bytes32>, // Version 1 only
}

impl FoliageBlockData {
    // Bit 0 marks pool signature presence. Bit 1 selects the foliage signature format.
    fn pool_signature_prefix(&self) -> Result<u8> {
        let version_bit = match self.version {
            0 => 0,
            1 => 0b10,
            _ => return Err(Error::InvalidOptional),
        };
        Ok(version_bit | u8::from(self.pool_signature.is_some()))
    }
}

impl Streamable for FoliageBlockData {
    fn update_digest(&self, digest: &mut Sha256) {
        self.unfinished_reward_block_hash.update_digest(digest);
        self.pool_target.update_digest(digest);
        self.pool_signature_prefix()
            .expect("foliage version must be 0 or 1")
            .update_digest(digest);
        if let Some(signature) = &self.pool_signature {
            signature.update_digest(digest);
        }
        self.farmer_reward_puzzle_hash.update_digest(digest);
        self.extension_data.update_digest(digest);
        if self.version == 1 {
            self.end_of_slot_hash.update_digest(digest);
        }
    }

    fn stream(&self, out: &mut Vec<u8>) -> Result<()> {
        let prefix = self.pool_signature_prefix()?;
        if self.version == 0 && self.end_of_slot_hash.is_some() {
            return Err(Error::InvalidOptional);
        }
        self.unfinished_reward_block_hash.stream(out)?;
        self.pool_target.stream(out)?;
        prefix.stream(out)?;
        if let Some(signature) = &self.pool_signature {
            signature.stream(out)?;
        }
        self.farmer_reward_puzzle_hash.stream(out)?;
        self.extension_data.stream(out)?;
        if self.version == 1 {
            self.end_of_slot_hash.stream(out)?;
        }
        Ok(())
    }

    fn parse<const TRUSTED: bool>(input: &mut Cursor<&[u8]>) -> Result<Self> {
        let unfinished_reward_block_hash = Bytes32::parse::<TRUSTED>(input)?;
        let pool_target = PoolTarget::parse::<TRUSTED>(input)?;
        let prefix = u8::parse::<TRUSTED>(input)?;
        let version = prefix >> 1;
        if version > 1 {
            return Err(Error::InvalidOptional);
        }
        let pool_signature = if prefix & 1 != 0 {
            Some(Box::<G2Element>::parse::<TRUSTED>(input)?)
        } else {
            None
        };
        Ok(Self {
            unfinished_reward_block_hash,
            pool_target,
            pool_signature,
            farmer_reward_puzzle_hash: Bytes32::parse::<TRUSTED>(input)?,
            extension_data: Bytes32::parse::<TRUSTED>(input)?,
            version,
            end_of_slot_hash: if version == 1 {
                Option::<Bytes32>::parse::<TRUSTED>(input)?
            } else {
                None
            },
        })
    }
}

#[streamable(no_streamable)]
pub struct Foliage {
    // The entire foliage block, containing signature and the unsigned back pointer
    // The hash of this is the "header hash". Note that for unfinished blocks, the prev_block_hash
    // Is the prev from the signage point, and can be replaced with a more recent block
    prev_block_hash: Bytes32,
    reward_block_hash: Bytes32,
    foliage_block_data: FoliageBlockData,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    foliage_block_data_signature: Option<G2Element>,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    foliage_transaction_block_hash: Option<Bytes32>,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    foliage_transaction_block_signature: Option<Box<G2Element>>,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    foliage_block_data_signature2: Option<ShrincsSignature>,
    #[cfg_attr(feature = "py-bindings", py_json_default)]
    foliage_transaction_block_signature2: Option<ShrincsSignature>,
}

impl Streamable for Foliage {
    fn update_digest(&self, digest: &mut Sha256) {
        self.prev_block_hash.update_digest(digest);
        self.reward_block_hash.update_digest(digest);
        self.foliage_block_data.update_digest(digest);
        let legacy = self.foliage_block_data.version == 0;
        if legacy && let Some(signature) = &self.foliage_block_data_signature {
            signature.update_digest(digest);
        }
        self.foliage_transaction_block_hash.update_digest(digest);
        // Version 1 omits both signature fields, including the optional's presence byte.
        if legacy {
            self.foliage_transaction_block_signature
                .update_digest(digest);
        }
    }

    fn stream(&self, out: &mut Vec<u8>) -> Result<()> {
        self.prev_block_hash.stream(out)?;
        self.reward_block_hash.stream(out)?;
        self.foliage_block_data.stream(out)?;
        if self.foliage_block_data.version == 0 {
            if self.foliage_block_data_signature2.is_some()
                || self.foliage_transaction_block_signature2.is_some()
            {
                return Err(Error::InvalidOptional);
            }
            self.foliage_block_data_signature
                .as_ref()
                .ok_or(Error::InvalidOptional)?
                .stream(out)?;
            self.foliage_transaction_block_hash.stream(out)?;
            self.foliage_transaction_block_signature.stream(out)
        } else {
            if self.foliage_block_data_signature.is_some()
                || self.foliage_transaction_block_signature.is_some()
            {
                return Err(Error::InvalidOptional);
            }
            self.foliage_block_data_signature2
                .as_ref()
                .ok_or(Error::InvalidOptional)?
                .stream(out)?;
            self.foliage_transaction_block_hash.stream(out)?;
            self.foliage_transaction_block_signature2.stream(out)
        }
    }

    fn parse<const TRUSTED: bool>(input: &mut Cursor<&[u8]>) -> Result<Self> {
        let prev_block_hash = Bytes32::parse::<TRUSTED>(input)?;
        let reward_block_hash = Bytes32::parse::<TRUSTED>(input)?;
        let foliage_block_data = FoliageBlockData::parse::<TRUSTED>(input)?;
        let legacy = foliage_block_data.version == 0;
        let (foliage_block_data_signature, foliage_block_data_signature2) = if legacy {
            (Some(G2Element::parse::<TRUSTED>(input)?), None)
        } else {
            (None, Some(ShrincsSignature::parse::<TRUSTED>(input)?))
        };
        let foliage_transaction_block_hash = Option::<Bytes32>::parse::<TRUSTED>(input)?;
        let (foliage_transaction_block_signature, foliage_transaction_block_signature2) = if legacy
        {
            (Option::<Box<G2Element>>::parse::<TRUSTED>(input)?, None)
        } else {
            (None, Option::<ShrincsSignature>::parse::<TRUSTED>(input)?)
        };
        Ok(Self {
            prev_block_hash,
            reward_block_hash,
            foliage_block_data,
            foliage_block_data_signature,
            foliage_transaction_block_hash,
            foliage_transaction_block_signature,
            foliage_block_data_signature2,
            foliage_transaction_block_signature2,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case(0, false)]
    #[case(1, false)]
    #[case(1, true)]
    fn foliage_wire_format(
        #[case] version: u8,
        #[case] has_end_of_slot_hash: bool,
        #[values(false, true)] has_pool_signature: bool,
        #[values(false, true)] is_transaction_block: bool,
    ) {
        let legacy = version == 0;
        let signature = G2Element::default();
        let foliage_block_data = FoliageBlockData::new(
            Bytes32::new([1; 32]),
            PoolTarget::new(Bytes32::new([2; 32]), 3),
            has_pool_signature.then(|| Box::new(signature.clone())),
            Bytes32::new([4; 32]),
            Bytes32::new([5; 32]),
            version,
            has_end_of_slot_hash.then_some(Bytes32::new([11; 32])),
        );
        let foliage = Foliage::new(
            Bytes32::new([6; 32]),
            Bytes32::new([7; 32]),
            foliage_block_data,
            legacy.then(|| signature.clone()),
            is_transaction_block.then_some(Bytes32::new([8; 32])),
            (legacy && is_transaction_block).then(|| Box::new(signature.clone())),
            (!legacy).then(|| vec![9; 548].try_into().unwrap()),
            (!legacy && is_transaction_block).then(|| vec![10; 5777].try_into().unwrap()),
        );

        let mut block_data_bytes = vec![1; 32];
        block_data_bytes.extend([2; 32]);
        block_data_bytes.extend(3_u32.to_be_bytes());
        block_data_bytes.push((version << 1) | u8::from(has_pool_signature));
        if has_pool_signature {
            block_data_bytes.extend(signature.to_bytes());
        }
        block_data_bytes.extend([4; 32]);
        block_data_bytes.extend([5; 32]);
        if version == 1 {
            block_data_bytes.push(u8::from(has_end_of_slot_hash));
            if has_end_of_slot_hash {
                block_data_bytes.extend([11; 32]);
            }
        }
        assert_eq!(
            foliage.foliage_block_data.to_bytes().unwrap(),
            block_data_bytes
        );
        assert_eq!(
            FoliageBlockData::from_bytes(&block_data_bytes).unwrap(),
            foliage.foliage_block_data
        );

        let mut expected = vec![6; 32];
        expected.extend([7; 32]);
        expected.extend(&block_data_bytes);
        let block_data_end = expected.len();
        if legacy {
            expected.extend(signature.to_bytes());
        } else {
            expected.extend(548_u32.to_be_bytes());
            expected.extend([9; 548]);
        }
        let transaction_hash_start = expected.len();
        expected.push(u8::from(is_transaction_block));
        if is_transaction_block {
            expected.extend([8; 32]);
        }
        let transaction_hash_end = expected.len();
        expected.push(u8::from(is_transaction_block));
        if is_transaction_block {
            if legacy {
                expected.extend(signature.to_bytes());
            } else {
                expected.extend(5777_u32.to_be_bytes());
                expected.extend([10; 5777]);
            }
        }
        assert_eq!(foliage.to_bytes().unwrap(), expected);
        assert_eq!(Foliage::from_bytes(&expected).unwrap(), foliage);
        let mut digest = Sha256::new();
        if legacy {
            digest.update(&expected);
        } else {
            digest.update(&expected[..block_data_end]);
            digest.update(&expected[transaction_hash_start..transaction_hash_end]);
        }
        assert_eq!(foliage.hash(), digest.finalize());

        if legacy {
            let mut invalid = foliage.foliage_block_data.clone();
            invalid.end_of_slot_hash = Some(Bytes32::new([11; 32]));
            assert_eq!(invalid.to_bytes(), Err(Error::InvalidOptional));
        }

        for bit in 2..8 {
            let mut bad_version = block_data_bytes.clone();
            bad_version[32 + 32 + 4] |= 1 << bit;
            assert_eq!(
                FoliageBlockData::from_bytes(&bad_version),
                Err(Error::InvalidOptional)
            );
        }
    }

    #[rstest]
    #[case::legacy(0, true)]
    #[case::shrincs(1, false)]
    fn foliage_digest_commits_to_signature_fields(
        #[case] version: u8,
        #[case] commits_to_signatures: bool,
    ) {
        let legacy = version == 0;
        let foliage = Foliage::new(
            Bytes32::default(),
            Bytes32::default(),
            FoliageBlockData::new(
                Bytes32::default(),
                PoolTarget::new(Bytes32::default(), 0),
                None,
                Bytes32::default(),
                Bytes32::default(),
                version,
                None,
            ),
            legacy.then(G2Element::default),
            Some(Bytes32::default()),
            legacy.then(|| Box::new(G2Element::default())),
            (!legacy).then(|| vec![1; 548].try_into().unwrap()),
            (!legacy).then(|| vec![2; 5777].try_into().unwrap()),
        );
        let bytes = foliage.to_bytes().unwrap();
        let digest = foliage.hash();

        let mut changed_block_signature = foliage.clone();
        let mut changed_transaction_signature = foliage.clone();
        let mut absent_transaction_signature = foliage.clone();
        if legacy {
            changed_block_signature.foliage_block_data_signature = Some(G2Element::generator());
            changed_transaction_signature.foliage_transaction_block_signature =
                Some(Box::new(G2Element::generator()));
            absent_transaction_signature.foliage_transaction_block_signature = None;
        } else {
            changed_block_signature.foliage_block_data_signature2 =
                Some(vec![3; 5777].try_into().unwrap());
            changed_transaction_signature.foliage_transaction_block_signature2 =
                Some(vec![4; 548].try_into().unwrap());
            absent_transaction_signature.foliage_transaction_block_signature2 = None;
        }

        for modified in [
            changed_block_signature,
            changed_transaction_signature,
            absent_transaction_signature,
        ] {
            assert_ne!(modified.to_bytes().unwrap(), bytes);
            assert_eq!(modified.hash() != digest, commits_to_signatures);
        }

        if legacy {
            let mut absent_block_signature = foliage;
            absent_block_signature.foliage_block_data_signature = None;
            assert_eq!(
                absent_block_signature.to_bytes(),
                Err(Error::InvalidOptional)
            );
        }
    }

    #[test]
    #[should_panic(expected = "foliage version must be 0 or 1")]
    fn invalid_foliage_version_cannot_be_hashed() {
        let block_data = FoliageBlockData::new(
            Bytes32::default(),
            PoolTarget::new(Bytes32::default(), 0),
            None,
            Bytes32::default(),
            Bytes32::default(),
            128,
            None,
        );
        assert_eq!(block_data.to_bytes(), Err(Error::InvalidOptional));
        block_data.hash();
    }
}
