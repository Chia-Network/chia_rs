use crate::consensus_constants::ConsensusConstants;
use crate::error::Result;
use crate::generator_cost::interned_vbytes;
use crate::serde_2026::SERDE_2026_COMPRESSION_LEVEL;
use chia_bls::Signature;
use chia_protocol::SpendBundle;
use clvmr::allocator::{Allocator, NodePtr};
use clvmr::serde::{intern_tree, node_from_bytes_backrefs, serialize_2026};
use interner::Interner;
use std::borrow::Borrow;

mod interner;

#[cfg(feature = "py-bindings")]
use pyo3::prelude::*;
#[cfg(feature = "py-bindings")]
use pyo3::types::PyList;

/// Maximum number of mempool items that can be skipped (not considered) during
/// the creation of a block bundle. An item is skipped if it won't fit in the
/// block we're trying to create.
const MAX_SKIPPED_ITEMS: u32 = 6;

/// Typical cost of a standard XCH spend. It's used as a heuristic to help
/// determine how close to the block size limit we're willing to go.
const MIN_COST_THRESHOLD: u64 = 6_000_000;

/// Interned vbyte weight of the `((spend_list))` wrapper.
const WRAPPER_VBYTES: u64 = 5;

/// Interned vbyte weight of the nil atom.
const NIL_VBYTES: u64 = 2;

/// Returned from add_spend_bundle(), indicating whether more bundles can be
/// added or not.
#[derive(PartialEq)]
pub enum BuildBlockResult {
    /// More spend bundles can be added
    KeepGoing,
    /// No more spend bundles can be added. We're too close to the limit
    Done,
}

/// This takes a list of spends, highest priority first, and returns a
/// block generator with as many spends as possible, that fit within the
/// specified maximum block cost. The priority of spends is typically the
/// fee-per-cost (higher is better). The cost of the generated block is computed
/// incrementally, based on the interned vbyte size of the generator tree, the
/// execution cost and conditions cost of each spend. Each batch's vbyte
/// contribution is estimated by interning all of its spends together in a
/// scratch allocator, the same way mempool admission charges a spend bundle.
/// By the triangle inequality (vbytes(A ∪ B) ≤ vbytes(A) + vbytes(B)), the
/// running sum is an upper bound on the true interned cost of all spends
/// combined. finalize() computes the exact cost.
///
/// new_incremental() selects an alternative strategy: a hash-cons table of the
/// spend list is kept across batches, so each batch is charged exactly the
/// vbytes of its content new to the block, and cost() equals the cost
/// finalize() returns.
///
/// finalize() always emits the generator in serde_2026 format (interned
/// serialization, magic-prefixed). There is no classic-emission mode: this
/// builder's cost accounting charges by interned vbytes, which is only
/// correct once INTERNED_SPEND_LIST is active, and serde_2026 acceptance
/// activates at that same height (single activation) — so there is no valid
/// height at which this builder's output could be classic-serialized.
#[cfg_attr(feature = "py-bindings", pyclass)]
pub struct InternedBlockBuilder {
    allocator: Allocator,
    signature: Signature,
    spend_list: NodePtr,

    // the cost of the block we've built up so far, not including the byte-cost.
    // That's separated out into the byte_cost member.
    block_cost: u64,

    // the byte cost, so for, of what's in the generator (upper-bound estimate,
    // or exact with the incremental strategy)
    byte_cost: u64,

    // hash-cons table of spend_list, present with the incremental strategy
    interner: Option<Interner>,

    // the number of spend bundles we've failed to add. Once this grows too
    // large, we give up
    num_skipped: u32,

    // from consensus constants, set at construction
    cost_per_byte: u64,
    max_block_cost: u64,
}

fn result(num_skipped: u32) -> BuildBlockResult {
    if num_skipped > MAX_SKIPPED_ITEMS {
        BuildBlockResult::Done
    } else {
        BuildBlockResult::KeepGoing
    }
}

impl InternedBlockBuilder {
    fn new_with(cost_per_byte: u64, max_block_cost: u64, incremental: bool) -> Self {
        let a = Allocator::new();
        let spend_list = a.nil();
        Self {
            allocator: a,
            signature: Signature::default(),
            spend_list,
            block_cost: 0,
            byte_cost: 0,
            interner: incremental.then(Interner::default),
            num_skipped: 0,
            cost_per_byte,
            max_block_cost,
        }
    }

    pub fn new(constants: &ConsensusConstants) -> Self {
        // the generator we produce is just a spend list wrapper: the spend
        // list as the first (and only) item of an outer list whose rest is
        // reserved for extension data. Nothing fancy.
        // Its format is as follows:
        // ( ( ( parent-id puzzle-reveal amount solution ) ... ) )

        Self::new_with(
            constants.cost_per_byte,
            constants.max_block_cost_clvm,
            false,
        )
    }

    /// Like new(), with exact incremental batch cost: content shared across
    /// batches is charged once. Uses extra memory for a table kept for the
    /// lifetime of the block.
    pub fn new_incremental(constants: &ConsensusConstants) -> Self {
        Self::new_with(constants.cost_per_byte, constants.max_block_cost_clvm, true)
    }

    /// Prepend a spend tuple, ( parent-id puzzle-reveal amount solution ),
    /// to spend_list and return the new list.
    fn push_spend(
        a: &mut Allocator,
        spend: &chia_protocol::CoinSpend,
        spend_list: NodePtr,
    ) -> Result<NodePtr> {
        // solution
        let solution = node_from_bytes_backrefs(a, spend.solution.as_ref())?;
        let item = a.new_pair(solution, NodePtr::NIL)?;
        // amount
        let amount = a.new_number(spend.coin.amount.into())?;
        let item = a.new_pair(amount, item)?;
        // puzzle reveal
        let puzzle = node_from_bytes_backrefs(a, spend.puzzle_reveal.as_ref())?;
        let item = a.new_pair(puzzle, item)?;
        // parent-id
        let parent_id = a.new_atom(&spend.coin.parent_coin_info)?;
        let item = a.new_pair(parent_id, item)?;

        Ok(a.new_pair(item, spend_list)?)
    }

    /// add a batch of spend bundles to the generator. The cost for each bundle
    /// must be *only* the CLVM execution cost + the cost of the conditions.
    /// It must not include the byte cost of the bundle. The byte cost is
    /// unpredictible as the generator is being
    /// built. The true byte cost is computed by this function.
    /// returns true if the bundles could be added to the generator, false otherwise.
    /// Note that either all bundles are added, or none of them. If the resulting
    /// block exceeds the cost limit, none of the bundles are added
    pub fn add_spend_bundles<T, S>(
        &mut self,
        bundles: T,
        cost: u64,
    ) -> Result<(bool, BuildBlockResult)>
    where
        T: IntoIterator<Item = S>,
        S: Borrow<SpendBundle>,
    {
        let wrapper_cost = WRAPPER_VBYTES * self.cost_per_byte;

        // if we're very close to a full block, we're done. It's very unlikely
        // any transaction will be smallar than MIN_COST_THRESHOLD
        if self.byte_cost + wrapper_cost + self.block_cost + MIN_COST_THRESHOLD
            > self.max_block_cost
        {
            return Ok((false, BuildBlockResult::Done));
        }

        if self.byte_cost + wrapper_cost + self.block_cost + cost > self.max_block_cost {
            self.num_skipped += 1;
            return Ok((false, result(self.num_skipped)));
        }

        let a = &mut self.allocator;

        // by default, the batch's spends are also built into a nil-terminated
        // list in a scratch allocator. Its interned vbytes is an upper bound on
        // what the batch adds to the generator, and shares content across all
        // spends in the batch, matching the mempool's per-bundle cost.
        let mut scratch = Allocator::new();
        let mut scratch_list = scratch.nil();
        let incremental = self.interner.is_some();
        let mut spend_list = self.spend_list;
        let mut cumulative_signature = Signature::default();
        let checkpoint = a.checkpoint();
        let appended = (|| -> Result<()> {
            for bundle in bundles {
                for spend in &bundle.borrow().coin_spends {
                    if !incremental {
                        scratch_list = Self::push_spend(&mut scratch, spend, scratch_list)?;
                    }
                    spend_list = Self::push_spend(a, spend, spend_list)?;
                }
                cumulative_signature.aggregate(&bundle.borrow().aggregated_signature);
            }

            // Keep room for the outer list pair allocated by finalize().
            let checkpoint_before_wrapper = a.checkpoint();
            a.new_pair(spend_list, NodePtr::NIL)?;
            a.restore_checkpoint(&checkpoint_before_wrapper);
            Ok(())
        })();
        // the byte cost of the whole spend list, including this batch
        let new_total_byte_cost = appended.and_then(|()| {
            if let Some(interner) = &mut self.interner {
                // visits only the new spends; the old list is already known.
                // The list's nil terminator is part of WRAPPER_VBYTES, so it's
                // subtracted here
                interner.add(a, spend_list);
                Ok((interner.vbytes() - NIL_VBYTES) * self.cost_per_byte)
            } else {
                let batch = interned_vbytes(&intern_tree(&scratch, scratch_list)?);
                Ok(self.byte_cost + batch * self.cost_per_byte)
            }
        });
        let new_total_byte_cost = match new_total_byte_cost {
            Ok(cost) => cost,
            Err(error) => {
                a.restore_checkpoint(&checkpoint);
                return Err(error);
            }
        };

        if new_total_byte_cost + wrapper_cost + self.block_cost + cost > self.max_block_cost {
            // Undo the last add() call. The table is rolled back first, while
            // the nodes it refers to still exist.
            if let Some(interner) = &mut self.interner {
                interner.rollback(&self.allocator);
            }
            self.allocator.restore_checkpoint(&checkpoint);
            self.num_skipped += 1;
            return Ok((false, result(self.num_skipped)));
        }
        if let Some(interner) = &mut self.interner {
            interner.commit();
        }
        self.byte_cost = new_total_byte_cost;
        self.spend_list = spend_list;
        self.block_cost += cost;
        self.signature.aggregate(&cumulative_signature);

        // if we're very close to a full block, we're done. It's very unlikely
        // any transaction will be smallar than MIN_COST_THRESHOLD
        let result = if self.byte_cost + wrapper_cost + self.block_cost + MIN_COST_THRESHOLD
            > self.max_block_cost
        {
            BuildBlockResult::Done
        } else {
            BuildBlockResult::KeepGoing
        };
        Ok((true, result))
    }

    pub fn cost(&self) -> u64 {
        self.byte_cost + WRAPPER_VBYTES * self.cost_per_byte + self.block_cost
    }

    // returns generator, sig, cost
    pub fn finalize(&mut self) -> Result<(Vec<u8>, Signature, u64)> {
        let root = self
            .allocator
            .new_pair(self.spend_list, self.allocator.nil())?;
        let serialized = serialize_2026(&self.allocator, root, SERDE_2026_COMPRESSION_LEVEL)?;

        let interned = intern_tree(&self.allocator, root)?;
        let total_cost = interned_vbytes(&interned) * self.cost_per_byte + self.block_cost;

        assert!(total_cost <= self.max_block_cost);
        Ok((serialized, std::mem::take(&mut self.signature), total_cost))
    }
}

#[cfg(feature = "py-bindings")]
#[pymethods]
impl InternedBlockBuilder {
    #[new]
    #[pyo3(signature = (constants, incremental=false))]
    pub fn py_new(constants: &ConsensusConstants, incremental: bool) -> PyResult<Self> {
        Ok(if incremental {
            Self::new_incremental(constants)
        } else {
            Self::new(constants)
        })
    }

    /// the first bool indicates whether the bundles was added.
    /// the second bool indicates whether we're done
    #[pyo3(name = "add_spend_bundles")]
    pub fn py_add_spend_bundle(
        &mut self,
        bundles: &Bound<'_, PyList>,
        cost: u64,
    ) -> PyResult<(bool, bool)> {
        let (added, result) = self.add_spend_bundles(
            bundles.iter().map(|item| {
                // ideally, the failures in here would be reported back as python
                // exceptions, but map() is infallible, so it's not so easy to
                // propagate errors back
                // TODO: It would be nice to not have to clone the SpendBundle
                // here
                item.extract::<Bound<'_, SpendBundle>>()
                    .expect("spend bundle")
                    .borrow()
                    .clone()
            }),
            cost,
        )?;
        let done = matches!(result, BuildBlockResult::Done);
        Ok((added, done))
    }

    #[pyo3(name = "cost")]
    pub fn py_cost(&self) -> u64 {
        self.cost()
    }

    /// generate the block generator
    #[pyo3(name = "finalize")]
    pub fn py_finalize(&mut self) -> PyResult<(Vec<u8>, Signature, u64)> {
        let cost_per_byte = self.cost_per_byte;
        let max_block_cost = self.max_block_cost;
        let incremental = self.interner.is_some();
        match self.finalize() {
            Ok(x) => {
                *self = InternedBlockBuilder::new_with(cost_per_byte, max_block_cost, incremental);
                Ok(x)
            }
            Err(err) => Err(err.into()),
        }
    }
}

#[cfg(test)]
mod additional_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consensus_constants::TEST_CONSTANTS;
    use crate::flags::ConsensusFlags;
    use crate::flags::MEMPOOL_MODE;
    use crate::owned_conditions::OwnedSpendBundleConditions;
    use crate::run_block_generator::run_block_generator2;
    use crate::solution_generator::calculate_generator_length;
    use crate::spendbundle_conditions::run_spendbundle;
    use chia_protocol::{Bytes, Coin};
    use chia_traits::Streamable;
    use rand::rngs::StdRng;
    use rand::{SeedableRng, prelude::SliceRandom};
    use std::collections::HashSet;
    use std::fs;
    use std::time::Instant;

    #[ignore = "expensive test, only run in release mode (--include-ignored)"]
    #[test]
    fn test_build_block() {
        let mut all_bundles = vec![];
        println!("loading spend bundles from disk");
        let mut seen_spends = HashSet::new();
        for entry in fs::read_dir("../../test-bundles").expect("listing test-bundles directory") {
            let file = entry.expect("list dir").path();
            if file.extension().map(|s| s.to_str()) != Some(Some("bundle")) {
                continue;
            }
            // only use 32 byte hex encoded filenames
            if file.file_stem().map(std::ffi::OsStr::len) != Some(64_usize) {
                continue;
            }
            let buf = fs::read(file.clone()).expect("read bundle file");
            let bundle = SpendBundle::from_bytes(buf.as_slice()).expect("parsing SpendBundle");

            let mut a = Allocator::new();
            let conds = run_spendbundle(
                &mut a,
                &bundle,
                11_000_000_000,
                ConsensusFlags::empty(),
                &TEST_CONSTANTS,
                None,
            )
            .expect("run_spendbundle")
            .0;

            if conds
                .spends
                .iter()
                .any(|s| seen_spends.contains(&*s.coin_id))
            {
                // We can't have conflicting spend bundles, since we combine
                // them randomly. In this case two spend bundles spend the same
                // coin
                panic!(
                    "conflict in {}",
                    file.file_name().unwrap().to_str().unwrap()
                );
            }
            if conds.spends.iter().any(|s| {
                s.create_coin.iter().any(|c| {
                    seen_spends.contains(&Coin::new(*s.coin_id, c.puzzle_hash, c.amount).coin_id())
                })
            }) {
                // We can't have conflicting spend bundles, since we combine
                // them randomly. In this case one spend bundle spends the coin
                // created by another. This is probably OK in most cases, but
                // not in the general case. We have restrictions on ephemeral
                // spends (they cannot have relative time-lock conditions).
                // Since the combination is random, we may end up with an
                // invalid block.
                panic!(
                    "conflict in {}",
                    file.file_name().unwrap().to_str().unwrap()
                );
            }
            for spend in &conds.spends {
                seen_spends.insert(*spend.coin_id);
                for coin in &spend.create_coin {
                    seen_spends
                        .insert(Coin::new(*spend.coin_id, coin.puzzle_hash, coin.amount).coin_id());
                }
            }

            // cost is supposed to not include byte-cost, so we have to subtract
            // it here
            let cost = conds.cost
                - (calculate_generator_length(&bundle.coin_spends) as u64 - 2)
                    * TEST_CONSTANTS.cost_per_byte;

            let mut conds = OwnedSpendBundleConditions::from(&a, conds);
            for s in &mut conds.spends {
                // when running a block in consensus mode, we don't bother
                // establishing whether a spend is eligible for dedup or not.
                // So, to compare with the generator output later, we need to clear
                // this field
                s.flags = 0;
                s.fingerprint = Bytes::default();
                // when parsing conditions, create coin conditions are stored in
                // a hash set to cheaply check for double spends. This means the
                // order of this collection is not deterministic. In order to
                // compare to the generator output later, we need to sort both.
                s.create_coin.sort();
            }
            all_bundles.push(Box::new((bundle, cost, conds)));
        }
        all_bundles.sort_by_key(|x| x.1);
        /*
        let mut last_cost = 0;
        for entry in &all_bundles {
            let (cond, cost, _) = entry.as_ref();
            if *cost != last_cost {
                println!("\n== {cost}");
                last_cost = *cost;
            }
            print!("{}.bundle ", cond.name());
        }
        println!("\n");
        */
        println!("loaded {} spend bundles", all_bundles.len());

        let num_cores: usize = std::thread::available_parallelism().unwrap().into();
        let pool = blocking_threadpool::Builder::new()
            .num_threads(num_cores)
            .queue_len(num_cores + 1)
            .build();

        for seed in 0..30 {
            let mut bundles = all_bundles.clone();
            let mut rng = StdRng::seed_from_u64(seed);
            pool.execute(move || {
                bundles.shuffle(&mut rng);

                let start = Instant::now();
                let mut builder = InternedBlockBuilder::new(&TEST_CONSTANTS);
                let mut skipped = 0;
                let mut num_tx = 0;
                let mut max_call_time = 0.0f32;
                let mut spends = vec![];
                for entry in &bundles {
                    let (bundle, cost, conds) = entry.as_ref();
                    let start_call = Instant::now();
                    let (added, result) = builder
                        .add_spend_bundles([bundle], *cost)
                        .expect("add_spend_bundle");

                    max_call_time = f32::max(max_call_time, start_call.elapsed().as_secs_f32());
                    if added {
                        num_tx += 1;
                        spends.extend(conds.spends.iter());
                    } else {
                        skipped += 1;
                    }
                    if result == BuildBlockResult::Done {
                        break;
                    }
                }
                let upper_bound_cost = builder.cost();
                let (generator, signature, cost) =
                    builder.finalize().expect("finalize()");

                // cost() is an upper-bound estimate (no deduplication); finalize() returns
                // the exact interned cost. The upper bound must be >= the exact cost.
                assert!(
                    upper_bound_cost >= cost,
                    "upper bound {upper_bound_cost} must be >= exact cost {cost}"
                );

                println!(
                    "idx: {seed:3} built block in {:>5.2} seconds, cost: {cost:11} skipped: {skipped:2} longest-call: {max_call_time:>5.2}s TX: {num_tx}",
                    start.elapsed().as_secs_f32()
                );

                //fs::write(format!("../../{seed}.generator"), generator.as_slice())
                //    .expect("write generator");

                let (a, conds) = run_block_generator2::<&[u8], _>(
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
                let mut conds = OwnedSpendBundleConditions::from(&a, conds);

                assert_eq!(conds.spends.len(), spends.len());
                conds.spends.sort_by_key(|s| s.coin_id);
                spends.sort_by_key(|s| s.coin_id);
                for (mut generator, tx) in conds.spends.into_iter().zip(spends) {
                    generator.create_coin.sort();
                    generator.flags = 0;
                    generator.fingerprint = Bytes::default();
                    assert_eq!(&generator, tx);
                }
            });
            assert_eq!(pool.panic_count(), 0);
        }
        pool.join();
        assert_eq!(pool.panic_count(), 0);
    }
}
