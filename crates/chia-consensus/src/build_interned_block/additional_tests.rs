use super::*;
use crate::consensus_constants::TEST_CONSTANTS;
use crate::flags::ConsensusFlags;
use crate::flags::MEMPOOL_MODE;
use crate::run_block_generator::run_block_generator2;
use crate::solution_generator::{calculate_generator_length, solution_generator_backrefs};
use crate::spendbundle_conditions::run_spendbundle;
use chia_traits::Streamable;
use std::fs;
use std::path::Path;

/// For a single spend bundle: upper bound >= finalize cost, and finalize cost matches
/// `run_block_generator2(..., INTERNED_SPEND_LIST)` (block header cost).
fn assert_generator_cost_accuracy(bundle: &SpendBundle) {
    let mut a = Allocator::new();
    let conds = run_spendbundle(
        &mut a,
        bundle,
        11_000_000_000,
        ConsensusFlags::empty(),
        &TEST_CONSTANTS,
        None,
    )
    .expect("run_spendbundle")
    .0;

    let cost = conds.cost
        - (calculate_generator_length(&bundle.coin_spends) as u64 - 2)
            * TEST_CONSTANTS.cost_per_byte;

    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);
    let (added, _) = builder
        .add_spend_bundles([bundle], cost)
        .expect("add_spend_bundles");
    assert!(added, "bundle should fit in block");

    let upper_bound = builder.cost();
    let (generator, signature, exact_total) = builder.finalize().expect("finalize");

    assert!(
        upper_bound >= exact_total,
        "upper bound {upper_bound} should be >= exact {exact_total}"
    );

    let (_, conds) = run_block_generator2::<&[u8], _>(
        generator.as_slice(),
        [],
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &signature,
        None,
        &TEST_CONSTANTS,
    )
    .expect("run_block_generator2");

    assert_eq!(
        conds.cost, exact_total,
        "finalize() cost must match consensus INTERNED_SPEND_LIST path"
    );
}

#[test]
fn test_generator_cost_accuracy() {
    // Same hex-named fixtures as test_build_block (90 bundles). Each is checked as a
    // single-bundle block so aggregate signatures validate under run_block_generator2.
    let dir = Path::new("../../test-bundles");
    let mut count = 0;
    for entry in fs::read_dir(dir).expect("listing test-bundles directory") {
        let file = entry.expect("list dir").path();
        if file.extension().and_then(|s| s.to_str()) != Some("bundle") {
            continue;
        }
        // only use 32 byte hex encoded filenames
        if file.file_stem().map(std::ffi::OsStr::len) != Some(64_usize) {
            continue;
        }

        let buf = fs::read(&file).expect("read bundle file");
        let bundle = SpendBundle::from_bytes(buf.as_slice()).expect("parse SpendBundle");
        assert_generator_cost_accuracy(&bundle);
        count += 1;
    }
    assert_eq!(count, 90, "expected 90 hex-named test bundles");
}

#[test]
fn test_basic_functionality() {
    // Test basic add and finalize flow
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);

    assert_eq!(
        builder.cost(),
        WRAPPER_VBYTES * TEST_CONSTANTS.cost_per_byte
    );

    let (generator, sig, cost) = builder.finalize().expect("finalize");

    assert!(!generator.is_empty());
    assert_eq!(sig, Signature::default());
    // Empty builder: block_cost=0 + generator cost of ((nil)) wrapper
    // = 5 vbytes * cost_per_byte
    assert_eq!(cost, 5 * TEST_CONSTANTS.cost_per_byte);
}

fn make_test_coin_spend(parent: [u8; 32], amount: u64) -> chia_protocol::CoinSpend {
    use chia_protocol::{Coin, Program};
    use clvm_utils::tree_hash_from_bytes;

    let puzzle = Program::from(vec![0x01]); // CLVM atom 1
    let solution = Program::from(vec![0x80]); // nil
    let puzzle_hash = tree_hash_from_bytes(puzzle.as_ref())
        .expect("puzzle hash")
        .into();

    chia_protocol::CoinSpend::new(
        Coin::new(parent.into(), puzzle_hash, amount),
        puzzle,
        solution,
    )
}

#[test]
fn failed_batch_restores_allocator_and_preserves_accepted_spends() {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);
    let accepted = SpendBundle::new(vec![make_test_coin_spend([1; 32], 1)], Signature::default());
    assert!(builder.add_spend_bundles([&accepted], 1000).unwrap().0);
    let pairs_before = builder.allocator.pair_count();
    let atoms_before = builder.allocator.atom_count();
    let cost_before = builder.cost();

    let pending = SpendBundle::new(vec![make_test_coin_spend([2; 32], 2)], Signature::default());
    let mut invalid_spend = make_test_coin_spend([3; 32], 3);
    invalid_spend.solution = chia_protocol::Program::from(Vec::new());
    let invalid = SpendBundle::new(vec![invalid_spend], Signature::default());
    assert!(
        builder
            .add_spend_bundles([&pending, &invalid], 2000)
            .is_err()
    );
    assert_eq!(builder.allocator.pair_count(), pairs_before);
    assert_eq!(builder.allocator.atom_count(), atoms_before);
    assert_eq!(builder.cost(), cost_before);

    let mut reference = InternedBlockBuilder::new(&TEST_CONSTANTS);
    assert!(reference.add_spend_bundles([&accepted], 1000).unwrap().0);
    assert_eq!(builder.finalize().unwrap(), reference.finalize().unwrap());
}

/// CLVM execution + conditions cost only (excludes generator byte cost).
fn clvm_execution_cost(bundle: &SpendBundle) -> u64 {
    let mut a = Allocator::new();
    let conds = run_spendbundle(
        &mut a,
        bundle,
        11_000_000_000,
        ConsensusFlags::empty(),
        &TEST_CONSTANTS,
        None,
    )
    .expect("run_spendbundle")
    .0;
    conds.cost
        - (calculate_generator_length(&bundle.coin_spends) as u64 - 2)
            * TEST_CONSTANTS.cost_per_byte
}

/// finalize() must agree with run_block_generator2(..., INTERNED_SPEND_LIST).
#[test]
fn test_finalize_cost_matches_consensus() {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);

    // Five spends: same puzzle bytes (shared subtree) with different coins.
    let bundles = serde_2026_test_bundles();

    for bundle in &bundles {
        let exec_cost = clvm_execution_cost(bundle);
        let (added, _) = builder
            .add_spend_bundles([bundle], exec_cost)
            .expect("add_spend_bundles");
        assert!(added, "bundle should fit");
    }

    let upper_bound = builder.cost();
    let (generator, signature, finalize_cost) = builder.finalize().expect("finalize");

    assert!(
        upper_bound >= finalize_cost,
        "upper bound {upper_bound} must be >= finalize cost {finalize_cost}"
    );

    let (_, conds) = run_block_generator2::<&[u8], _>(
        generator.as_slice(),
        [],
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &signature,
        None,
        &TEST_CONSTANTS,
    )
    .expect("run_block_generator2");

    assert_eq!(
        conds.cost, finalize_cost,
        "finalize() cost must match consensus INTERNED_SPEND_LIST path"
    );
}

#[test]
fn test_single_spend_bundle() {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);

    let coin_spend = make_test_coin_spend([1u8; 32], 1000);
    let bundle = SpendBundle::new(vec![coin_spend], Signature::default());

    let (added, result) = builder
        .add_spend_bundles([&bundle], 1000)
        .expect("add_spend_bundles");

    assert!(added, "bundle should be added");
    assert!(result == BuildBlockResult::KeepGoing);

    let (generator, sig, cost) = builder.finalize().expect("finalize");

    assert!(!generator.is_empty(), "generator should not be empty");
    assert_eq!(sig, Signature::default());
    assert!(
        cost > 11 * TEST_CONSTANTS.cost_per_byte + 20,
        "cost should increase from base"
    );
}

#[test]
fn test_cost_accounting() {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);

    let initial_cost = builder.cost();

    let coin_spend1 = make_test_coin_spend([1u8; 32], 1000);
    let bundle1 = SpendBundle::new(vec![coin_spend1], Signature::default());

    let (added, _) = builder
        .add_spend_bundles([&bundle1], 5000)
        .expect("add_spend_bundles");
    assert!(added);

    let cost_after_first = builder.cost();
    assert!(
        cost_after_first > initial_cost,
        "cost should increase after adding bundle"
    );

    let coin_spend2 = make_test_coin_spend([2u8; 32], 2000);
    let bundle2 = SpendBundle::new(vec![coin_spend2], Signature::default());

    let (added, _) = builder
        .add_spend_bundles([&bundle2], 7000)
        .expect("add_spend_bundles");
    assert!(added);

    let cost_after_second = builder.cost();
    assert!(
        cost_after_second > cost_after_first,
        "cost should increase after adding second bundle"
    );
}

#[test]
fn test_block_full_overflow() {
    let small_max = 100_000;
    let mut builder =
        InternedBlockBuilder::new_with(TEST_CONSTANTS.cost_per_byte, small_max, false);

    let coin_spend = make_test_coin_spend([1u8; 32], 1000);
    let bundle = SpendBundle::new(vec![coin_spend], Signature::default());

    let (added, result) = builder
        .add_spend_bundles([&bundle], small_max - 5000)
        .expect("add_spend_bundles");

    assert!(!added, "bundle should not fit when block is near full");
    assert!(result == BuildBlockResult::Done);
}

#[test]
fn test_num_skipped() {
    let cost_per_byte = TEST_CONSTANTS.cost_per_byte;
    // Room for MIN_COST_THRESHOLD, but individual bundles can still be rejected.
    let max = MIN_COST_THRESHOLD + WRAPPER_VBYTES * cost_per_byte + 20 + 1_000_000;

    let mut builder = InternedBlockBuilder::new_with(cost_per_byte, max, false);

    let coin_spend = make_test_coin_spend([1u8; 32], 1000);
    let bundle = SpendBundle::new(vec![coin_spend], Signature::default());

    // Declared CLVM cost alone exceeds max (rejected before parsing spends).
    let declared_cost = max - WRAPPER_VBYTES * cost_per_byte - 20 + 1;

    for _ in 0..MAX_SKIPPED_ITEMS {
        let (added, result) = builder
            .add_spend_bundles([&bundle], declared_cost)
            .expect("add_spend_bundles");
        assert!(!added);
        assert!(result == BuildBlockResult::KeepGoing);
    }

    let (added, result) = builder
        .add_spend_bundles([&bundle], declared_cost)
        .expect("add_spend_bundles");
    assert!(!added);
    assert!(result == BuildBlockResult::Done);
}

#[test]
fn test_byte_cost_tracking() {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);

    assert_eq!(builder.byte_cost, 0, "byte_cost should start at 0");

    let coin_spend = make_test_coin_spend([1u8; 32], 1000);
    let bundle = SpendBundle::new(vec![coin_spend], Signature::default());

    let (added, _) = builder
        .add_spend_bundles([&bundle], 5000)
        .expect("add_spend_bundles");
    assert!(added);

    assert!(
        builder.byte_cost > 0,
        "byte_cost should increase after adding bundle"
    );

    let initial_byte_cost = builder.byte_cost;

    let coin_spend2 = make_test_coin_spend([2u8; 32], 2000);
    let bundle2 = SpendBundle::new(vec![coin_spend2], Signature::default());

    let (added, _) = builder
        .add_spend_bundles([&bundle2], 7000)
        .expect("add_spend_bundles");
    assert!(added);

    assert!(
        builder.byte_cost > initial_byte_cost,
        "byte_cost should increase with each bundle"
    );

    let upper_bound = builder.cost();
    let (_, _, exact_cost) = builder.finalize().expect("finalize");

    assert!(
        upper_bound >= exact_cost,
        "upper bound ({upper_bound}) should be >= exact cost ({exact_cost})"
    );
}

/// Deterministic set of bundles with shared puzzle bytes, used by the
/// serde_2026 emission tests below.
fn serde_2026_test_bundles() -> Vec<SpendBundle> {
    (0..5)
        .map(|i| {
            SpendBundle::new(
                vec![make_test_coin_spend([i + 1; 32], 1000 + i as u64)],
                Signature::default(),
            )
        })
        .collect()
}

fn build_block(bundles: &[SpendBundle]) -> (Vec<u8>, Signature, u64) {
    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);
    for bundle in bundles {
        let exec_cost = clvm_execution_cost(bundle);
        let (added, _) = builder
            .add_spend_bundles([bundle], exec_cost)
            .expect("add_spend_bundles");
        assert!(added, "bundle should fit");
    }
    builder.finalize().expect("finalize")
}

/// Independently constructs the classic-serialization reference generator
/// for the same spend list the builder would build, without going through
/// `InternedBlockBuilder` (which only ever emits serde_2026). Used to compare
/// serde_2026 output against a classic-format generator for the same
/// bundles, run under classic (pre-HF2) consensus rules. Delegates the
/// actual encoding to `solution_generator_backrefs`, the same-crate function
/// the mempool uses for this — the tuple conversion and signature
/// aggregation here are the only test-specific bits.
fn build_classic_reference(bundles: &[SpendBundle]) -> (Vec<u8>, Signature) {
    let mut signature = Signature::default();
    let mut spends = Vec::new();
    for bundle in bundles {
        for spend in &bundle.coin_spends {
            spends.push((
                spend.coin,
                spend.puzzle_reveal.as_ref(),
                spend.solution.as_ref(),
            ));
        }
        signature.aggregate(&bundle.aggregated_signature);
    }
    let generator = solution_generator_backrefs(spends).expect("solution_generator_backrefs");
    (generator, signature)
}

fn normalized_spends(
    generator: &[u8],
    signature: &Signature,
    flags: ConsensusFlags,
) -> (Vec<crate::owned_conditions::OwnedSpendConditions>, u64) {
    let (a, conds) = run_block_generator2::<&[u8], _>(
        generator,
        [],
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | flags,
        signature,
        None,
        &TEST_CONSTANTS,
    )
    .expect("run_block_generator2");
    let cost = conds.cost;
    let mut conds = crate::owned_conditions::OwnedSpendBundleConditions::from(&a, conds);
    conds.spends.sort_by_key(|s| s.coin_id);
    for s in &mut conds.spends {
        s.create_coin.sort();
        s.flags = 0;
        s.fingerprint = chia_protocol::Bytes::default();
    }
    (conds.spends, cost)
}

/// Agreement test: the interned builder's serde_2026 output, run under the
/// INTERNED_SPEND_LIST consensus path, yields the same spends/conditions as
/// an independently-built classic generator for the same bundles, run under
/// classic rules. serde_2026 has no canonical encoding, so this is not a
/// round trip.
#[test]
fn test_serde_2026_builder_matches_classic() {
    use clvmr::serde::SERDE_2026_MAGIC_PREFIX;

    let bundles = serde_2026_test_bundles();

    let (generator_2026, sig_2026, cost_2026) = build_block(&bundles);
    assert!(
        generator_2026.starts_with(&SERDE_2026_MAGIC_PREFIX),
        "builder output must always carry the serde_2026 magic prefix"
    );

    let (generator_classic, sig_classic) = build_classic_reference(&bundles);
    assert!(!generator_classic.starts_with(&SERDE_2026_MAGIC_PREFIX));

    let (spends_2026, run_cost_2026) = normalized_spends(
        &generator_2026,
        &sig_2026,
        ConsensusFlags::INTERNED_SPEND_LIST,
    );
    assert_eq!(
        run_cost_2026, cost_2026,
        "finalize() cost must match the INTERNED_SPEND_LIST consensus path"
    );

    // classic reference generator, run under classic (pre-HF2) rules
    let (spends_classic, _) =
        normalized_spends(&generator_classic, &sig_classic, ConsensusFlags::empty());

    assert_eq!(spends_2026, spends_classic);
}

/// tree_hash_2026 semantics: hashing the serde_2026 generator agrees with the
/// tree hash of the classic serialization of the same spend list. The classic
/// reference is quoted (`(q . ...)`), so we strip the quote wrapper before
/// hashing to compare the same tree.
#[test]
fn test_serde_2026_tree_hash_2026_agrees() {
    use crate::serde_2026::node_from_bytes_2026_trusted;
    use clvm_utils::{TreeCache, tree_hash_cached};
    use clvmr::SExp;
    use clvmr::serde::node_from_bytes;

    let bundles = serde_2026_test_bundles();
    let (generator_2026, _, _) = build_block(&bundles);
    let (generator_classic, _) = build_classic_reference(&bundles);

    // parse the quoted classic generator and extract the spend list
    let mut classic_a = Allocator::new();
    let quoted_root = node_from_bytes(&mut classic_a, &generator_classic).expect("node_from_bytes");
    let spend_list = match classic_a.sexp(quoted_root) {
        SExp::Pair(_, rest) => rest,
        SExp::Atom => panic!("expected pair"),
    };

    // same parse and hash as the wheel's tree_hash_2026()
    let mut a = Allocator::new();
    let node = node_from_bytes_2026_trusted(&mut a, &generator_2026)
        .expect("node_from_bytes_2026_trusted");
    let hash_2026 = tree_hash_cached(&a, node, &mut TreeCache::default());

    let hash_classic = tree_hash_cached(&classic_a, spend_list, &mut TreeCache::default());
    assert_eq!(hash_2026, hash_classic);
}

/// A spend bundle whose spends share one large puzzle. The mempool charges
/// the shared puzzle once (it interns the whole bundle), so the bundle is
/// admitted at well under the per-transaction limit. The builder must accept
/// it into an empty block.
#[test]
fn test_shared_puzzle_bundle_fits_empty_block() {
    use chia_protocol::{Coin, Program};
    use clvm_utils::tree_hash_from_bytes;
    use clvmr::serde::node_to_bytes;

    const NUM_SPENDS: u8 = 10;
    const PAYLOAD_LEN: usize = 100_000;

    // puzzle: (f (q . (() . <payload>))) which returns nil (no conditions)
    let mut a = Allocator::new();
    let payload = a.new_atom(&[0x42; PAYLOAD_LEN]).unwrap();
    let quoted = a.new_pair(a.nil(), payload).unwrap();
    let q = a.new_atom(&[1]).unwrap();
    let quoted = a.new_pair(q, quoted).unwrap();
    let args = a.new_pair(quoted, a.nil()).unwrap();
    let f = a.new_atom(&[5]).unwrap();
    let puzzle = a.new_pair(f, args).unwrap();
    let puzzle = Program::from(node_to_bytes(&a, puzzle).unwrap());
    let puzzle_hash = tree_hash_from_bytes(puzzle.as_ref()).unwrap().into();

    let coin_spends = (0..NUM_SPENDS)
        .map(|i| {
            chia_protocol::CoinSpend::new(
                Coin::new([i; 32].into(), puzzle_hash, 1),
                puzzle.clone(),
                Program::from(vec![0x80]),
            )
        })
        .collect();
    let bundle = SpendBundle::new(coin_spends, Signature::default());

    // mempool admission, as validate_clvm_and_signature() runs it
    let mut a = Allocator::new();
    let conds = run_spendbundle(
        &mut a,
        &bundle,
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &TEST_CONSTANTS,
        None,
    )
    .expect("run_spendbundle")
    .0;
    // the mempool's default max_tx_clvm_cost is half a block
    assert!(conds.cost <= TEST_CONSTANTS.max_block_cost_clvm / 2);

    let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);
    let (added, _) = builder
        .add_spend_bundles([&bundle], conds.execution_cost + conds.condition_cost)
        .expect("add_spend_bundles");
    assert!(
        added,
        "admitted bundle (cost {}) rejected by empty block",
        conds.cost
    );

    let (generator, signature, cost) = builder.finalize().expect("finalize");
    assert!(cost <= conds.cost + WRAPPER_VBYTES * TEST_CONSTANTS.cost_per_byte);
    let (_, block_conds) = run_block_generator2::<&[u8], _>(
        generator.as_slice(),
        [],
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &signature,
        None,
        &TEST_CONSTANTS,
    )
    .expect("run_block_generator2");
    assert_eq!(block_conds.cost, cost);
}

/// A bundle of one spend per parent byte, all with the puzzle
/// `(f (q . (() . <payload>)))`, which returns nil. Returns the bundle and its
/// execution + condition cost, as the mempool passes it to the builder.
fn payload_bundle(payload_byte: u8, payload_len: usize, parents: &[u8]) -> (SpendBundle, u64) {
    use chia_protocol::{Coin, Program};
    use clvm_utils::tree_hash_from_bytes;
    use clvmr::serde::node_to_bytes;

    let mut a = Allocator::new();
    let payload = a.new_atom(&vec![payload_byte; payload_len]).unwrap();
    let quoted = a.new_pair(a.nil(), payload).unwrap();
    let q = a.new_atom(&[1]).unwrap();
    let quoted = a.new_pair(q, quoted).unwrap();
    let args = a.new_pair(quoted, a.nil()).unwrap();
    let f = a.new_atom(&[5]).unwrap();
    let puzzle = a.new_pair(f, args).unwrap();
    let puzzle = Program::from(node_to_bytes(&a, puzzle).unwrap());
    let puzzle_hash = tree_hash_from_bytes(puzzle.as_ref()).unwrap().into();

    let coin_spends = parents
        .iter()
        .map(|p| {
            chia_protocol::CoinSpend::new(
                Coin::new([*p; 32].into(), puzzle_hash, 1),
                puzzle.clone(),
                Program::from(vec![0x80]),
            )
        })
        .collect();
    let bundle = SpendBundle::new(coin_spends, Signature::default());

    let mut a = Allocator::new();
    let conds = run_spendbundle(
        &mut a,
        &bundle,
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &TEST_CONSTANTS,
        None,
    )
    .expect("run_spendbundle")
    .0;
    (bundle, conds.execution_cost + conds.condition_cost)
}

/// cost() must equal the cost from a from-scratch intern of the whole generator.
fn assert_exact(builder: &mut InternedBlockBuilder) {
    let checkpoint = builder.allocator.checkpoint();
    let root = builder
        .allocator
        .new_pair(builder.spend_list, NodePtr::NIL)
        .unwrap();
    let exact = interned_vbytes(&intern_tree(&builder.allocator, root).unwrap());
    builder.allocator.restore_checkpoint(&checkpoint);
    assert_eq!(
        builder.cost(),
        exact * TEST_CONSTANTS.cost_per_byte + builder.block_cost
    );
}

fn assert_finalize_matches_consensus(builder: &mut InternedBlockBuilder) {
    let expected = builder.cost();
    let (generator, signature, cost) = builder.finalize().expect("finalize");
    assert_eq!(expected, cost);
    let (_, conds) = run_block_generator2::<&[u8], _>(
        generator.as_slice(),
        [],
        TEST_CONSTANTS.max_block_cost_clvm,
        MEMPOOL_MODE | ConsensusFlags::INTERNED_SPEND_LIST,
        &signature,
        None,
        &TEST_CONSTANTS,
    )
    .expect("run_block_generator2");
    assert_eq!(conds.cost, cost);
}

/// Many batches share one 100 kB puzzle. Each batch alone costs ~1.2G (11% of
/// a block), so a per-batch estimate fits ~9 of them. The puzzle is charged
/// once per block, so all 100 fit.
#[test]
fn test_shared_puzzle_across_batches() {
    let mut builder = InternedBlockBuilder::new_incremental(&TEST_CONSTANTS);
    for i in 0..100_u8 {
        let (bundle, cost) = payload_bundle(0x42, 100_000, &[i]);
        let (added, result) = builder
            .add_spend_bundles([&bundle], cost)
            .expect("add_spend_bundles");
        assert!(added, "batch {i} rejected at cost {}", builder.cost());
        assert!(result == BuildBlockResult::KeepGoing);
        assert_exact(&mut builder);
    }
    assert!(builder.cost() < TEST_CONSTANTS.max_block_cost_clvm / 4);
    assert_finalize_matches_consensus(&mut builder);
}

/// Fill a block to within one large bundle of the limit. A rejected bundle is
/// rolled back from the interner: re-offering its puzzle is charged in full
/// (and rejected again), while a bundle reusing a puzzle already in the block
/// is charged only its new spend.
#[test]
fn test_near_limit_rollback() {
    const LEN: usize = 300_000;
    let mut builder = InternedBlockBuilder::new_incremental(&TEST_CONSTANTS);
    for i in 0..3_u8 {
        let (bundle, cost) = payload_bundle(i, LEN, &[i]);
        let (added, _) = builder.add_spend_bundles([&bundle], cost).unwrap();
        assert!(added);
        assert_exact(&mut builder);
    }
    let full = builder.cost();

    // a fourth distinct 300 kB puzzle doesn't fit
    let (big, big_cost) = payload_bundle(3, LEN, &[3]);
    let (added, _) = builder.add_spend_bundles([&big], big_cost).unwrap();
    assert!(!added);
    assert_eq!(builder.cost(), full);
    assert_exact(&mut builder);

    // the same puzzle, with a different coin, still doesn't fit
    let (big2, big2_cost) = payload_bundle(3, LEN, &[4]);
    let (added, _) = builder.add_spend_bundles([&big2], big2_cost).unwrap();
    assert!(!added);
    assert_exact(&mut builder);

    // a 300 kB puzzle that's already in the block fits
    let (dup, dup_cost) = payload_bundle(0, LEN, &[5]);
    let (added, _) = builder.add_spend_bundles([&dup], dup_cost).unwrap();
    assert!(added);
    assert_exact(&mut builder);
    assert!(builder.cost() - full < 1_000 * TEST_CONSTANTS.cost_per_byte + dup_cost);

    assert_finalize_matches_consensus(&mut builder);
}

/// A batch that fails to parse, after a good spend, leaves the incremental
/// builder unchanged.
#[test]
fn test_incremental_error_rollback() {
    let mut builder = InternedBlockBuilder::new_incremental(&TEST_CONSTANTS);
    let (first, first_cost) = payload_bundle(1, 100, &[0]);
    assert!(builder.add_spend_bundles([&first], first_cost).unwrap().0);
    let before = builder.cost();

    let (good, cost) = payload_bundle(2, 100, &[1]);
    let mut bad = good.clone();
    bad.coin_spends[0].solution = vec![0xff].into();
    assert!(builder.add_spend_bundles([&good, &bad], cost * 2).is_err());
    assert_eq!(builder.cost(), before);
    assert_exact(&mut builder);

    assert!(builder.add_spend_bundles([&good], cost).unwrap().0);
    assert_exact(&mut builder);
    assert_finalize_matches_consensus(&mut builder);
}
