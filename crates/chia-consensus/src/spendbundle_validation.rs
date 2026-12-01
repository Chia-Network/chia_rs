use crate::allocator::make_allocator;
use crate::consensus_constants::ConsensusConstants;
use crate::flags::ConsensusFlags;
use crate::owned_conditions::OwnedSpendBundleConditions;
use crate::spendbundle_conditions::run_spendbundle;
use crate::validation_error::{ErrorCode, ValidationErr};
use chia_bls::GTElement;
use chia_bls::{aggregate_verify_gt, hash_to_g2};
use chia_protocol::SpendBundle;
use chia_sha2::Sha256;
use std::time::{Duration, Instant};

// type definition makes clippy happy
pub type ValidationPair = ([u8; 32], GTElement);

/// Validate CLVM and the aggregate signature for a mempool spend bundle.
///
/// `timeout` is a wall-clock limit for CLVM execution across all spends in the
/// bundle (shared deadline). See [`run_spendbundle`].
pub fn validate_clvm_and_signature(
    spend_bundle: &SpendBundle,
    max_cost: u64,
    constants: &ConsensusConstants,
    flags: ConsensusFlags,
    timeout: Duration,
) -> Result<(OwnedSpendBundleConditions, Vec<ValidationPair>), ValidationErr> {
    let start = Instant::now();
    let mut a = make_allocator(ConsensusFlags::LIMIT_HEAP);
    let (sbc, pkm_pairs) = run_spendbundle(
        &mut a,
        spend_bundle,
        max_cost,
        flags,
        constants,
        Some(timeout),
    )?;
    let conditions = OwnedSpendBundleConditions::from(sbc);

    if start.elapsed() >= timeout {
        return Err(ValidationErr::Err(ErrorCode::Timeout));
    }

    // Collect all pairs in a single vector to avoid multiple iterations
    let mut pairs = Vec::new();

    let mut aug_msg = Vec::<u8>::new();

    for (pk, msg) in pkm_pairs {
        aug_msg.clear();
        aug_msg.extend_from_slice(&pk.to_bytes());
        aug_msg.extend(&*msg);
        let aug_hash = hash_to_g2(&aug_msg);
        let pairing = aug_hash.pair(&pk);

        let mut key = Sha256::new();
        key.update(&aug_msg);
        pairs.push((key.finalize(), pairing));
    }
    // Verify aggregated signature
    let result = aggregate_verify_gt(
        &spend_bundle.aggregated_signature,
        pairs.iter().map(|tuple| &tuple.1),
    );
    if !result {
        return Err(ValidationErr::Err(ErrorCode::BadAggregateSignature));
    }

    // Collect results
    Ok((conditions, pairs))
}

/// The prev_tx_height is the previous transaction block height of the most
/// recent transaction block prior / to the signage point index of the current
/// block. (i.e. not necessarily the / transaction block preceeding the current
/// one).
pub fn get_flags_for_height_and_constants(
    prev_tx_height: u32,
    constants: &ConsensusConstants,
) -> ConsensusFlags {
    //  the hard-fork initiated with 2.0. To activate June 2024
    //  * costs are ascribed to some unknown condition codes, to allow for
    // soft-forking in new conditions with cost
    //  * a new condition, SOFTFORK, is added which takes a first parameter to
    //    specify its cost. This allows soft-forks similar to the softfork
    //    operator
    //  * BLS operators introduced in the soft-fork (behind the softfork
    //    guard) are made available outside of the guard.
    //  * division with negative numbers are allowed, and round toward
    //    negative infinity
    //  * AGG_SIG_* conditions are allowed to have unknown additional
    //    arguments
    //  * Allow the block generator to be serialized with the improved clvm
    //   serialization format (with back-references)

    // The soft fork initiated with 2.5.0. The activation date is still TBD.
    // Adds a new keccak256 operator under the softfork guard with extension 1.
    // This operator can be hard forked in later, but is not included in a hard fork yet.

    // In hard fork 2, we enable the keccak operator outside the softfork guard
    let mut flags = ConsensusFlags::empty();
    if prev_tx_height >= constants.hard_fork2_height {
        flags |= ConsensusFlags::ENABLE_KECCAK_OPS_OUTSIDE_GUARD
            | ConsensusFlags::COST_CONDITIONS
            | ConsensusFlags::ENABLE_SECP_OPS
            | ConsensusFlags::NEW_COST_MODEL
            | ConsensusFlags::RELAXED_BLS
            | ConsensusFlags::INTERNED_SPEND_LIST
            | ConsensusFlags::ISOLATE_PUZZLES;
    } else if prev_tx_height >= constants.soft_fork8_height {
        // once the hard fork activates, we no longer disable the operators
        flags |= ConsensusFlags::DISABLE_OP;
    }

    if prev_tx_height >= constants.soft_fork9_height {
        flags |= ConsensusFlags::SIMPLE_GENERATOR
            | ConsensusFlags::CANONICAL_INTS
            | ConsensusFlags::LIMIT_SPENDS;
        // LIMITS is enabled with soft fork 9, but is subsumed by the hard fork
        // 2 behavior once it activates
        if prev_tx_height < constants.hard_fork2_height {
            flags |= ConsensusFlags::LIMITS;
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conditions::ELIGIBLE_FOR_DEDUP;
    use crate::consensus_constants::TEST_CONSTANTS;
    use crate::flags::MEMPOOL_MODE;
    use crate::make_aggsig_final_message::u64_to_bytes;
    use crate::opcodes::{
        AGG_SIG_AMOUNT, AGG_SIG_ME, AGG_SIG_PARENT, AGG_SIG_PARENT_AMOUNT, AGG_SIG_PARENT_PUZZLE,
        AGG_SIG_PUZZLE, AGG_SIG_PUZZLE_AMOUNT, AGG_SIG_UNSAFE, ConditionOpcode,
    };
    use chia_bls::{G2Element, PublicKey, SecretKey, Signature, sign};
    use chia_protocol::{Bytes, Coin, CoinSpend, Program};
    use clvm_utils::tree_hash_atom;
    use hex::FromHex;
    use hex_literal::hex;
    use rstest::rstest;

    fn mk_spend(puzzle: &[u8], solution: &[u8]) -> CoinSpend {
        let ph = tree_hash_atom(puzzle).to_bytes();
        let test_coin = Coin::new(
            hex!("4444444444444444444444444444444444444444444444444444444444444444").into(),
            ph.into(),
            1_000_000_000,
        );
        CoinSpend::new(test_coin, Program::new(puzzle.into()), solution.into())
    }

    fn keys() -> (PublicKey, SecretKey) {
        let sk_hex = "52d75c4707e39595b27314547f9723e5530c01198af3fc5849d9a7af65631efb";
        let sk = SecretKey::from_bytes(&<[u8; 32]>::from_hex(sk_hex).unwrap()).unwrap();
        (sk.public_key(), sk)
    }

    fn mk_agg_sig_solution(cond: ConditionOpcode, pk: &PublicKey) -> Vec<u8> {
        // ((<cond> <pk> "hello"))
        [
            hex!("ffff").as_slice(),
            &(cond as u8).to_be_bytes(),
            hex!("ffb0").as_slice(),
            pk.to_bytes().as_slice(),
            hex!("ff8568656c6c6f8080").as_slice(),
        ]
        .concat()
    }

    fn mk_agg_sig(
        cond: ConditionOpcode,
        sk: &SecretKey,
        spend: &CoinSpend,
        msg: &[u8],
    ) -> Signature {
        let msg = match cond {
            AGG_SIG_AMOUNT => [
                msg,
                u64_to_bytes(spend.coin.amount).as_slice(),
                TEST_CONSTANTS.agg_sig_amount_additional_data.as_slice(),
            ]
            .concat(),
            AGG_SIG_PARENT => [
                msg,
                spend.coin.parent_coin_info.as_slice(),
                TEST_CONSTANTS.agg_sig_parent_additional_data.as_slice(),
            ]
            .concat(),
            AGG_SIG_PUZZLE => [
                msg,
                spend.coin.puzzle_hash.as_slice(),
                TEST_CONSTANTS.agg_sig_puzzle_additional_data.as_slice(),
            ]
            .concat(),
            AGG_SIG_PUZZLE_AMOUNT => [
                msg,
                spend.coin.puzzle_hash.as_slice(),
                u64_to_bytes(spend.coin.amount).as_slice(),
                TEST_CONSTANTS
                    .agg_sig_puzzle_amount_additional_data
                    .as_slice(),
            ]
            .concat(),
            AGG_SIG_PARENT_AMOUNT => [
                msg,
                spend.coin.parent_coin_info.as_slice(),
                u64_to_bytes(spend.coin.amount).as_slice(),
                TEST_CONSTANTS
                    .agg_sig_parent_amount_additional_data
                    .as_slice(),
            ]
            .concat(),
            AGG_SIG_PARENT_PUZZLE => [
                msg,
                spend.coin.parent_coin_info.as_slice(),
                spend.coin.puzzle_hash.as_slice(),
                TEST_CONSTANTS
                    .agg_sig_parent_puzzle_additional_data
                    .as_slice(),
            ]
            .concat(),
            AGG_SIG_UNSAFE => msg.to_vec(),
            AGG_SIG_ME => [
                msg,
                spend.coin.coin_id().as_slice(),
                TEST_CONSTANTS.agg_sig_me_additional_data.as_slice(),
            ]
            .concat(),
            _ => panic!("unexpected"),
        };
        sign(sk, msg.as_slice())
    }

    #[rstest]
    #[case(0, 0)]
    #[case(TEST_CONSTANTS.hard_fork_height, 0)]
    #[case(5_716_000, 0)]
    fn test_get_flags(#[case] prev_tx_height: u32, #[case] expected_bits: u32) {
        assert_eq!(
            get_flags_for_height_and_constants(prev_tx_height, &TEST_CONSTANTS).bits(),
            expected_bits
        );
    }

    // Constants with well-separated, non-placeholder fork heights so we can
    // pin down exactly which flags are active in each fork window.
    const FORK_CONSTANTS: ConsensusConstants = ConsensusConstants {
        soft_fork8_height: 100,
        soft_fork9_height: 200,
        hard_fork2_height: 300,
        ..TEST_CONSTANTS
    };

    // Regression table: exactly which flags are enabled at each fork boundary.
    // Note: soft fork 8 enables DISABLE_OP; soft fork 9 additionally enables
    // LIMITS + the generator flags; hard fork 2 subsumes soft fork 8/LIMITS
    // (they turn off) while keeping the soft fork 9 generator flags.
    #[rstest]
    // before any fork -> no flags
    #[case(0, ConsensusFlags::empty())]
    #[case(99, ConsensusFlags::empty())]
    // soft fork 8 window: DISABLE_OP only
    #[case(100, ConsensusFlags::DISABLE_OP)]
    #[case(199, ConsensusFlags::DISABLE_OP)]
    // soft fork 9 window: DISABLE_OP + generator flags + LIMITS
    #[case(
        200,
        ConsensusFlags::DISABLE_OP
            .union(ConsensusFlags::SIMPLE_GENERATOR)
            .union(ConsensusFlags::CANONICAL_INTS)
            .union(ConsensusFlags::LIMIT_SPENDS)
            .union(ConsensusFlags::LIMITS)
    )]
    #[case(
        299,
        ConsensusFlags::DISABLE_OP
            .union(ConsensusFlags::SIMPLE_GENERATOR)
            .union(ConsensusFlags::CANONICAL_INTS)
            .union(ConsensusFlags::LIMIT_SPENDS)
            .union(ConsensusFlags::LIMITS)
    )]
    // hard fork 2 window: keccak/secp/cost flags + generator flags +
    // INTERNED_SPEND_LIST, but NOT DISABLE_OP and NOT LIMITS (mutually
    // exclusive with hard fork 2)
    #[case(
        300,
        ConsensusFlags::ENABLE_KECCAK_OPS_OUTSIDE_GUARD
            .union(ConsensusFlags::COST_CONDITIONS)
            .union(ConsensusFlags::ENABLE_SECP_OPS)
            .union(ConsensusFlags::NEW_COST_MODEL)
            .union(ConsensusFlags::RELAXED_BLS)
            .union(ConsensusFlags::SIMPLE_GENERATOR)
            .union(ConsensusFlags::CANONICAL_INTS)
            .union(ConsensusFlags::LIMIT_SPENDS)
            .union(ConsensusFlags::INTERNED_SPEND_LIST)
            .union(ConsensusFlags::ISOLATE_PUZZLES)
    )]
    #[case(
        u32::MAX,
        ConsensusFlags::ENABLE_KECCAK_OPS_OUTSIDE_GUARD
            .union(ConsensusFlags::COST_CONDITIONS)
            .union(ConsensusFlags::ENABLE_SECP_OPS)
            .union(ConsensusFlags::NEW_COST_MODEL)
            .union(ConsensusFlags::RELAXED_BLS)
            .union(ConsensusFlags::SIMPLE_GENERATOR)
            .union(ConsensusFlags::CANONICAL_INTS)
            .union(ConsensusFlags::LIMIT_SPENDS)
            .union(ConsensusFlags::INTERNED_SPEND_LIST)
            .union(ConsensusFlags::ISOLATE_PUZZLES)
    )]
    fn test_get_flags_at_forks(#[case] prev_tx_height: u32, #[case] expected: ConsensusFlags) {
        assert_eq!(
            get_flags_for_height_and_constants(prev_tx_height, &FORK_CONSTANTS),
            expected
        );

        // LIMITS is enabled only from soft fork 9 up to (but not including)
        // hard fork 2.
        let has_limits = expected.contains(ConsensusFlags::LIMITS);
        let expected_limits = (FORK_CONSTANTS.soft_fork9_height..FORK_CONSTANTS.hard_fork2_height)
            .contains(&prev_tx_height);
        assert_eq!(has_limits, expected_limits);

        // DISABLE_OP is likewise enabled only from soft fork 8 up to (but not
        // including) hard fork 2.
        let has_disable_op = expected.contains(ConsensusFlags::DISABLE_OP);
        let expected_disable_op = (FORK_CONSTANTS.soft_fork8_height
            ..FORK_CONSTANTS.hard_fork2_height)
            .contains(&prev_tx_height);
        assert_eq!(has_disable_op, expected_disable_op);

        // INTERNED_SPEND_LIST turns on at (and stays on from) hard fork 2.
        let has_interned_generator = expected.contains(ConsensusFlags::INTERNED_SPEND_LIST);
        let expected_interned_generator = prev_tx_height >= FORK_CONSTANTS.hard_fork2_height;
        assert_eq!(has_interned_generator, expected_interned_generator);
        assert_eq!(
            expected.contains(ConsensusFlags::ISOLATE_PUZZLES),
            prev_tx_height >= FORK_CONSTANTS.hard_fork2_height,
        );
    }

    #[test]
    fn test_invalid_puzzle_hash() {
        let solution = hex!(
            "ff\
ff33\
ffa02222222222222222222222222222222222222222222222222222222222222222\
ff01\
80\
80"
        );
        let test_coin = Coin::new(
            hex!("4444444444444444444444444444444444444444444444444444444444444444").into(),
            hex!("4444444444444444444444444444444444444444444444444444444444444444").into(),
            1_000_000_000,
        );
        let spend = CoinSpend::new(
            test_coin,
            Program::new([1_u8].as_slice().into()),
            solution.as_slice().into(),
        );
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: Signature::default(),
        };
        assert_eq!(
            validate_clvm_and_signature(
                &spend_bundle,
                TEST_CONSTANTS.max_block_cost_clvm,
                &TEST_CONSTANTS,
                MEMPOOL_MODE,
                Duration::MAX,
            )
            .unwrap_err()
            .error_code(),
            ErrorCode::WrongPuzzleHash
        );
    }

    #[test]
    fn test_validate_no_pks() {
        let solution = hex!(
            "ff\
ff33\
ffa02222222222222222222222222222222222222222222222222222222222222222\
ff01\
80\
80"
        );
        let spend = mk_spend(&[1_u8], &solution);
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: Signature::default(),
        };
        validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::MAX,
        )
        .expect("SpendBundle should be valid for this test");
    }

    #[test]
    fn test_fingerprint() {
        let solution = hex!(
            "ff\
ff33\
ffa02222222222222222222222222222222222222222222222222222222222222222\
ff843B9ACA00\
80\
80"
        );
        let spend = mk_spend(&[1_u8], &solution);
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: Signature::default(),
        };
        let (conds, _pks) = validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE | ConsensusFlags::COMPUTE_FINGERPRINT,
            Duration::MAX,
        )
        .expect("SpendBundle should be valid for this test");

        assert_ne!(conds.spends[0].flags & ELIGIBLE_FOR_DEDUP, 0);
        assert_ne!(conds.spends[0].fingerprint, Bytes::default());
    }

    #[test]
    fn test_go_over_cost() {
        use std::fs::read_to_string;
        let my_str =
            read_to_string("../../generator-tests/large_spendbundle_validation_test.clsp.hex")
                .expect("test file not found");
        let solution = hex::decode(my_str).expect("parsing hex");
        // this solution makes 2400 CREATE_COIN conditions

        let spend = mk_spend(&[1_u8], &solution);

        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: G2Element::default(),
        };
        let expected_cost = 5_527_116_044;
        let max_cost = expected_cost;
        let (conds, _) = validate_clvm_and_signature(
            &spend_bundle,
            max_cost,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::MAX,
        )
        .expect("validate_clvm_and_signature failed");
        assert_eq!(conds.cost, expected_cost);
        let result = validate_clvm_and_signature(
            &spend_bundle,
            max_cost - 1,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::MAX,
        );
        assert!(matches!(
            result,
            Err(ValidationErr::Err(ErrorCode::CostExceeded))
        ));
    }

    #[rstest]
    fn test_validate_agg_sig(
        #[values(
            AGG_SIG_AMOUNT,
            AGG_SIG_PARENT,
            AGG_SIG_PUZZLE,
            AGG_SIG_PUZZLE_AMOUNT,
            AGG_SIG_PARENT_AMOUNT,
            AGG_SIG_PARENT_PUZZLE,
            AGG_SIG_UNSAFE,
            AGG_SIG_ME
        )]
        cond: ConditionOpcode,
        #[values(false, true)] isolate: bool,
        #[values(1, 2)] num_spends: u8,
    ) {
        let (pk, sk) = keys();

        // ((<cond> <pk> "hello"))
        let solution = mk_agg_sig_solution(cond, &pk);

        let spends: Vec<_> = (0..num_spends)
            .map(|i| {
                let mut spend = mk_spend(&[1_u8], &solution);
                spend.coin.parent_coin_info = [i; 32].into();
                spend
            })
            .collect();
        let sig = chia_bls::aggregate(
            spends
                .iter()
                .map(|spend| mk_agg_sig(cond, &sk, spend, b"hello")),
        );
        let spend_bundle = SpendBundle {
            coin_spends: spends,
            aggregated_signature: sig,
        };
        validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE
                | if isolate {
                    ConsensusFlags::ISOLATE_PUZZLES
                } else {
                    ConsensusFlags::empty()
                },
            Duration::MAX,
        )
        .expect("SpendBundle should be valid for this test");
    }

    #[rstest]
    fn test_failures(
        #[values(
            AGG_SIG_AMOUNT,
            AGG_SIG_PARENT,
            AGG_SIG_PUZZLE,
            AGG_SIG_PUZZLE_AMOUNT,
            AGG_SIG_PARENT_AMOUNT,
            AGG_SIG_PARENT_PUZZLE,
            AGG_SIG_UNSAFE,
            AGG_SIG_ME
        )]
        condition_code: ConditionOpcode,
        #[values(0, 1)] whats_wrong: u8,
    ) {
        let (pk, sk) = keys();
        let solution = mk_agg_sig_solution(condition_code, &pk);
        let msg = if whats_wrong == 0 {
            b"goodbye".as_slice()
        } else {
            b"hello".as_slice()
        };
        let sk = if whats_wrong == 1 {
            SecretKey::from_bytes(
                &<[u8; 32]>::from_hex(
                    "52d75c4707e39595b27314547f9723e5530c01198af3fc5849d9a7af65631efc",
                )
                .unwrap(),
            )
            .unwrap()
        } else {
            sk
        };
        let spend = mk_spend(&[1_u8], &solution);
        let sig = mk_agg_sig(condition_code, &sk, &spend, msg);
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: sig,
        };
        let result = validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::MAX,
        );
        assert!(matches!(
            result,
            Err(ValidationErr::Err(ErrorCode::BadAggregateSignature))
        ));
    }

    // Same ~25M-cost program used by clvmr's run_program_with_timeout tests.
    const EXPENSIVE_PUZZLE: &[u8] = &hex!(
        "ff02ffff01ff02ff02ffff04ff02ffff04ff05ffff04ff0bff8080808080ffff04ffff01ff02ffff03ffff09ff0bff8080ffff01ff0101ffff01ff10ff05ffff02ff02ffff04ff02ffff04ff05ffff04ffff11ff0bffff010180ff80808080808080ff0180ff018080"
    );
    const EXPENSIVE_SOLUTION: &[u8] = &hex!("ff8213a9ff82271080");

    #[test]
    fn test_validate_timeout() {
        use clvm_utils::tree_hash;
        use clvmr::allocator::Allocator;
        use clvmr::serde::node_from_bytes;

        let mut a = Allocator::new();
        let puz = node_from_bytes(&mut a, EXPENSIVE_PUZZLE).expect("puzzle");
        let ph = tree_hash(&a, puz).to_bytes();
        let test_coin = Coin::new(
            hex!("4444444444444444444444444444444444444444444444444444444444444444").into(),
            ph.into(),
            1_000_000_000,
        );
        let spend = CoinSpend::new(
            test_coin,
            Program::new(EXPENSIVE_PUZZLE.into()),
            EXPENSIVE_SOLUTION.into(),
        );
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: Signature::default(),
        };

        // A near-zero timeout aborts the expensive puzzle during CLVM execution.
        let result = validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::from_nanos(1),
        );
        assert_eq!(result, Err(ValidationErr::Err(ErrorCode::Timeout)));
    }

    #[test]
    fn test_validate_non_canonical_clvm() {
        // atom 1 with a non-canonical length prefix (0xc0 0x01 0x01 instead of 0x01)
        let puzzle = hex!("c00101");
        let spend = mk_spend(&puzzle, &hex!("80"));
        let spend_bundle = SpendBundle {
            coin_spends: vec![spend],
            aggregated_signature: Signature::default(),
        };
        let result = validate_clvm_and_signature(
            &spend_bundle,
            TEST_CONSTANTS.max_block_cost_clvm,
            &TEST_CONSTANTS,
            MEMPOOL_MODE,
            Duration::MAX,
        );
        assert_eq!(
            result,
            Err(ValidationErr::Err(
                ErrorCode::InvalidTransactionsGeneratorEncoding
            ))
        );
        assert_eq!(
            u32::from(ErrorCode::InvalidTransactionsGeneratorEncoding),
            148
        );
    }
}
