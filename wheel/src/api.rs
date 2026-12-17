use crate::error::map_pyerr;
use crate::run_generator::{
    additions_and_removals, extract_buffers, generator_interned_vbytes_trusted, py_to_slice,
    run_block_generator, run_block_generator2,
};
use chia_consensus::allocator::make_allocator;
use chia_consensus::build_compressed_block::BlockBuilder;
use chia_consensus::build_interned_block::InternedBlockBuilder;
use chia_consensus::check_time_locks::py_check_time_locks;
use chia_consensus::consensus_constants::ConsensusConstants;
use chia_consensus::flags::{ConsensusFlags, MEMPOOL_MODE};
use chia_consensus::merkle_set::compute_merkle_set_root as compute_merkle_root_impl;
use chia_consensus::merkle_tree::{MerkleSet, validate_merkle_proof};
use chia_consensus::owned_conditions::{OwnedSpendBundleConditions, OwnedSpendConditions};
use chia_consensus::run_block_generator::setup_generator_args;
use chia_consensus::run_block_generator::{
    get_coinspends_for_trusted_block, get_coinspends_with_conditions_for_trusted_block,
};
use chia_consensus::solution_generator::solution_generator as native_solution_generator;
use chia_consensus::solution_generator::solution_generator_2026 as native_solution_generator_2026;
use chia_consensus::solution_generator::solution_generator_backrefs as native_solution_generator_backrefs;
use chia_consensus::spendbundle_conditions::get_conditions_from_spendbundle;
use chia_consensus::spendbundle_validation::{
    get_flags_for_height_and_constants, validate_clvm_and_signature,
};
use chia_consensus::vdf;
use chia_protocol::{
    BlockRecord, Bytes32, ChallengeBlockInfo, ChallengeChainSubSlot, ClassgroupElement, Coin,
    CoinRecord, CoinSpend, CoinState, CoinStateFilters, CoinStateUpdate, EndOfSubSlotBundle,
    FeeEstimate, FeeEstimateGroup, FeeRate, Foliage, FoliageBlockData, FoliageTransactionBlock,
    FullBlock, Handshake, HeaderBlock, InfusedChallengeChainSubSlot, LazyNode, MempoolItemsAdded,
    MempoolItemsRemoved, Message, NewCompactVDF, NewPeak, NewPeakWallet,
    NewSignagePointOrEndOfSubSlot, NewTransaction, NewUnfinishedBlock, NewUnfinishedBlock2,
    PoolTarget, Program, ProofBlockHeader, ProofOfSpace, PuzzleSolutionResponse, PyPlotParam,
    RecentChainData, RegisterForCoinUpdates, RegisterForPhUpdates, RejectAdditionsRequest,
    RejectBlock, RejectBlockHeaders, RejectBlocks, RejectCoinState, RejectHeaderBlocks,
    RejectHeaderRequest, RejectPuzzleSolution, RejectPuzzleState, RejectRemovalsRequest,
    RemovedMempoolItem, RequestAdditions, RequestBlock, RequestBlockHeader, RequestBlockHeaders,
    RequestBlocks, RequestChildren, RequestCoinState, RequestCompactVDF, RequestCostInfo,
    RequestFeeEstimates, RequestHeaderBlocks, RequestMempoolTransactions, RequestPeers,
    RequestProofOfWeight, RequestPuzzleSolution, RequestPuzzleState, RequestRemovals,
    RequestRemoveCoinSubscriptions, RequestRemovePuzzleSubscriptions, RequestSesInfo,
    RequestSignagePointOrEndOfSubSlot, RequestTransaction, RequestUnfinishedBlock,
    RequestUnfinishedBlock2, RespondAdditions, RespondBlock, RespondBlockHeader,
    RespondBlockHeaders, RespondBlocks, RespondChildren, RespondCoinState, RespondCompactVDF,
    RespondCostInfo, RespondEndOfSubSlot, RespondFeeEstimates, RespondHeaderBlocks, RespondPeers,
    RespondProofOfWeight, RespondPuzzleSolution, RespondPuzzleState, RespondRemovals,
    RespondRemoveCoinSubscriptions, RespondRemovePuzzleSubscriptions, RespondSesInfo,
    RespondSignagePoint, RespondToCoinUpdates, RespondToPhUpdates, RespondTransaction,
    RespondUnfinishedBlock, RewardChainBlock, RewardChainBlockUnfinished, RewardChainSubSlot,
    SendTransaction, SpendBundle, SubEpochChallengeSegment, SubEpochData, SubEpochSegments,
    SubEpochSummary, SubSlotData, SubSlotProofs, TimestampedPeerInfo, TransactionAck,
    TransactionsInfo, UnfinishedBlock, UnfinishedHeaderBlock, VDFInfo, VDFProof, WeightProof,
};
use chia_protocol::{
    PartialProof, calculate_ip_iters, calculate_sp_interval_iters, calculate_sp_iters,
    is_overflow_block, py_expected_plot_size,
};
use chia_sha2::Sha256;
use chia_traits::ChiaToPython;
use clvm_utils::tree_hash_from_bytes;
use pyo3::buffer::PyBuffer;
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedBytes;
use pyo3::types::PyTuple;
use pyo3::types::{PyBytes, PyDict};
use pyo3::types::{PyList, PySequence};
use pyo3::wrap_pyfunction;
use std::path::Path;

use std::iter::zip;
use std::time::{Duration, Instant};

use crate::run_program::{run_chia_program, serialized_length, serialized_length_trusted};

use chia_consensus::fast_forward::fast_forward_singleton as native_ff;
use chia_consensus::get_puzzle_and_solution::get_puzzle_and_solution_for_coin as parse_puzzle_solution;
use chia_consensus::serde_2026::{
    max_canonical_blob_size as native_max_canonical_blob_size, node_from_bytes_2026_trusted,
    reencode_2026 as native_reencode_2026,
};
use chia_consensus::validation_error::{ErrorCode, ValidationErr};
use clvmr::ChiaDialect;
use clvmr::allocator::NodePtr;
use clvmr::cost::Cost;
use clvmr::error::EvalErr;
use clvmr::reduction::Reduction;
use clvmr::run_program;
use clvmr::serde::is_canonical_serialization;
use clvmr::serde::{
    SERDE_2026_MAGIC_PREFIX, node_from_bytes, node_from_bytes_backrefs, node_to_bytes,
};

use chia_bls::{
    BlsCache, DerivableKey, G1Element, GTElement, PublicKey, SecretKey, Signature,
    hash_to_g2 as native_hash_to_g2,
};
#[pyfunction]
pub fn compute_merkle_set_root<'p>(
    py: Python<'p>,
    values: Vec<Bound<'p, PyBytes>>,
) -> PyResult<Bound<'p, PyBytes>> {
    let mut buffer = Vec::<[u8; 32]>::with_capacity(values.len());
    for b in values {
        use pyo3::types::PyBytesMethods;
        buffer.push(b.as_bytes().try_into()?);
    }
    Ok(PyBytes::new(py, &compute_merkle_root_impl(&mut buffer)))
}

#[pyfunction]
pub fn confirm_included_already_hashed(
    root: Bytes32,
    item: Bytes32,
    proof: &[u8],
) -> PyResult<bool> {
    validate_merkle_proof(proof, (&item).into(), (&root).into())
        .map_err(|_| PyValueError::new_err("Invalid proof"))
}

#[pyfunction]
pub fn confirm_not_included_already_hashed(
    root: Bytes32,
    item: Bytes32,
    proof: &[u8],
) -> PyResult<bool> {
    validate_merkle_proof(proof, (&item).into(), (&root).into())
        .map_err(|_| PyValueError::new_err("Invalid proof"))
        .map(|r| !r)
}

#[pyfunction]
pub fn tree_hash(py: Python<'_>, blob: PyBuffer<u8>) -> PyResult<Bound<'_, PyAny>> {
    let slice = py_to_slice(&blob);
    ChiaToPython::to_python(
        &Bytes32::from(&tree_hash_from_bytes(slice).map_err(map_pyerr)?.into()),
        py,
    )
}

#[pyfunction]
pub fn tree_hash_2026(py: Python<'_>, blob: PyBuffer<u8>) -> PyResult<Bound<'_, PyAny>> {
    let slice = py_to_slice(&blob);
    let mut a = clvmr::Allocator::new();
    // Unconditional serde_2026 parse, no magic-prefix sniffing: the caller
    // (chia-blockchain's generator_root(version=1, ...)) already knows this
    // blob is serde_2026 from the block's version, and has already validated
    // the block, so this is a trusted read.
    let node = node_from_bytes_2026_trusted(&mut a, slice).map_err(map_pyerr)?;
    // serde_2026 can encode trees whose expansion is exponential in the blob
    // size, so the hash must be DAG-aware: tree_hash_cached memoizes shared
    // pairs, keeping the work linear in the number of unique nodes (which
    // parsing already bounds by the blob length). The uncached tree_hash
    // would walk the full expansion.
    let mut cache = clvm_utils::TreeCache::default();
    let hash = clvm_utils::tree_hash_cached(&a, node, &mut cache);
    ChiaToPython::to_python(&Bytes32::from(&hash.into()), py)
}

/// Return the conservative serialized size bound in bytes for the given cost limit.
#[pyfunction]
pub fn max_canonical_blob_size(max_cost: u64, cost_per_byte: u64) -> usize {
    native_max_canonical_blob_size(max_cost, cost_per_byte)
}

/// Re-encode a serde_2026 blob, preserving its tree hash. `max_size` caps
/// the input length when supplied. The default and `level=None` select
/// the fast compression level (0). Compare lengths to keep the more compact
/// encoding.
#[pyfunction]
#[pyo3(signature = (blob, max_size=None, level=0))]
pub fn reencode_2026<'py>(
    py: Python<'py>,
    blob: &[u8],
    max_size: Option<usize>,
    level: Option<i64>,
) -> PyResult<Bound<'py, PyBytes>> {
    let level = match level {
        None => 0,
        Some(l) if l < 0 => {
            return Err(PyValueError::new_err(format!("negative level: {l}")));
        }
        // levels saturate, so clamping to u32::MAX doesn't change the result
        Some(l) => u32::try_from(l).unwrap_or(u32::MAX),
    };
    let max_size = max_size.unwrap_or(blob.len());
    // `&[u8]` only accepts `bytes`, which is immutable, so the blob can't
    // change while the GIL is released.
    let out = py
        .detach(|| native_reencode_2026(blob, max_size, level))
        .map_err(map_pyerr)?;
    Ok(PyBytes::new(py, &out))
}

#[pyfunction]
fn compute_plot_id_v1(
    plot_pk: G1Element,
    pool_pk: Option<G1Element>,
    pool_contract: Option<Bytes32>,
) -> Bytes32 {
    chia_protocol::compute_plot_id_v1(&plot_pk, pool_pk.as_ref(), pool_contract.as_ref())
}

#[pyfunction]
fn compute_plot_id_v2(
    strength: u8,
    plot_pk: G1Element,
    pool_pk: Option<G1Element>,
    pool_contract: Option<Bytes32>,
    plot_index: u16,
    meta_group: u8,
) -> Bytes32 {
    chia_protocol::compute_plot_id_v2(
        strength,
        &plot_pk,
        pool_pk.as_ref(),
        pool_contract.as_ref(),
        plot_index,
        meta_group,
    )
}

#[pyfunction]
fn compute_plot_group_id_v2(
    strength: u8,
    plot_pk: G1Element,
    pool_pk: Option<G1Element>,
    pool_contract: Option<Bytes32>,
) -> Bytes32 {
    chia_protocol::compute_plot_group_id_v2(
        strength,
        &plot_pk,
        pool_pk.as_ref(),
        pool_contract.as_ref(),
    )
}

// there is an updated version of this function that doesn't require serializing
// and deserializing the generator and arguments.
#[allow(clippy::too_many_arguments)]
#[pyfunction]
pub fn get_puzzle_and_solution_for_coin(
    py: Python<'_>,
    program: PyBuffer<u8>,
    args: PyBuffer<u8>,
    max_cost: Cost,
    find_parent: Bytes32,
    find_amount: u64,
    find_ph: Bytes32,
    flags: ConsensusFlags,
) -> PyResult<(Bound<'_, PyBytes>, Bound<'_, PyBytes>)> {
    let mut allocator = make_allocator(ConsensusFlags::LIMIT_HEAP);

    let program = py_to_slice(&program);
    let args = py_to_slice(&args);

    let program = node_from_bytes_backrefs(&mut allocator, program).map_err(map_pyerr)?;
    let args = node_from_bytes_backrefs(&mut allocator, args).map_err(map_pyerr)?;
    let dialect = &ChiaDialect::new(flags.to_clvm_flags());

    let (puzzle, solution) = py
        .detach(|| -> Result<(NodePtr, NodePtr), EvalErr> {
            let Reduction(_cost, result) =
                run_program(&mut allocator, dialect, program, args, max_cost)?;
            match parse_puzzle_solution(
                &allocator,
                result,
                &Coin::new(find_parent, find_ph, find_amount),
            ) {
                Err(ValidationErr::Err(_)) => Err(EvalErr::InvalidOpArg(
                    NodePtr::NIL,
                    "coin not found".to_string(),
                )),
                Err(ValidationErr::Eval(e)) => Err(e),
                Ok(pair) => Ok(pair),
            }
        })
        .map_err(map_pyerr)?;

    // keep serializing normally, until wallets support backrefs
    let serialize = node_to_bytes;
    Ok((
        PyBytes::new(py, &serialize(&allocator, puzzle).map_err(map_pyerr)?),
        PyBytes::new(py, &serialize(&allocator, solution).map_err(map_pyerr)?),
    ))
}

/// Borrow the bytes out of a Python buffer (bytes, bytearray, memoryview,
/// ...) for the lifetime of `buf`. Non-contiguous buffers (e.g. a strided
/// memoryview) are a `ValueError`.
fn generator_as_slice(buf: &PyBuffer<u8>) -> PyResult<&[u8]> {
    if !buf.is_c_contiguous() {
        return Err(PyValueError::new_err("generator buffer must be contiguous"));
    }
    // SAFETY: `buf` is a C-contiguous Python buffer of `u8`, and the slice
    // borrows from `buf`, so it can't outlive it.
    Ok(unsafe { std::slice::from_raw_parts(buf.buf_ptr().cast(), buf.len_bytes()) })
}

/// Shared tail of `get_puzzle_and_solution_for_coin2`: produce the spend list
/// wrapper (running the classic generator against `args`, or taking the
/// already-parsed serde_2026 blob directly), find `find_coin`'s puzzle
/// reveal and solution in it, and serialize both.
fn run_generator_and_find_coin(
    py: Python<'_>,
    allocator: &mut clvmr::Allocator,
    generator: NodePtr,
    args: NodePtr,
    max_cost: Cost,
    find_coin: &Coin,
    flags: ConsensusFlags,
) -> PyResult<(Program, Program)> {
    let dialect = &ChiaDialect::new(flags.to_clvm_flags());
    let interned_generator = flags.contains(ConsensusFlags::INTERNED_SPEND_LIST);

    let (puzzle, solution) = py
        .detach(|| -> Result<(Vec<u8>, Vec<u8>), EvalErr> {
            let result = if interned_generator {
                // the generator field is the serialized spend list wrapper, in
                // the shape run_program() would produce for the classic path.
                generator
            } else {
                let Reduction(_cost, result) =
                    run_program(allocator, dialect, generator, args, max_cost)?;
                result
            };
            let (puzzle, solution) = match parse_puzzle_solution(allocator, result, find_coin) {
                Err(ValidationErr::Err(_)) => Err(EvalErr::InvalidOpArg(
                    NodePtr::NIL,
                    "coin not found".to_string(),
                )),
                Err(ValidationErr::Eval(e)) => Err(e),
                Ok(pair) => Ok(pair),
            }?;
            Ok((
                node_to_bytes(allocator, puzzle)?,
                node_to_bytes(allocator, solution)?,
            ))
        })
        .map_err(map_pyerr)?;

    Ok((puzzle.into(), solution.into()))
}

// This is a new version of get_puzzle_and_solution_for_coin() which uses the
// right types for generator, blocks_refs and the return value.
// The old version was written when Program was a python type had to be
// serialized to bytes through rust boundary.
#[allow(clippy::too_many_arguments)]
#[pyfunction]
pub fn get_puzzle_and_solution_for_coin2(
    py: Python<'_>,
    // the serialized generator; `flags` decides classic vs serde_2026 decoding
    generator: PyBuffer<u8>,
    block_refs: &Bound<'_, PySequence>,
    max_cost: Cost,
    find_coin: &Coin,
    flags: ConsensusFlags,
) -> PyResult<(Program, Program)> {
    let mut allocator = make_allocator(ConsensusFlags::LIMIT_HEAP);

    let block_ref_buffers = extract_buffers(block_refs)?;
    let refs: Vec<&[u8]> = block_ref_buffers.iter().map(py_to_slice).collect();

    let generator_bytes = generator_as_slice(&generator)?;
    let interned_generator = flags.contains(ConsensusFlags::INTERNED_SPEND_LIST);
    let generator = if interned_generator {
        node_from_bytes_2026_trusted(&mut allocator, generator_bytes).map_err(map_pyerr)?
    } else {
        node_from_bytes_backrefs(&mut allocator, generator_bytes).map_err(map_pyerr)?
    };
    // INTERNED_SPEND_LIST disables generator references.
    if interned_generator && !refs.is_empty() {
        return Err(ValidationErr::Err(ErrorCode::TooManyGeneratorRefs).into());
    }
    let args = setup_generator_args(&mut allocator, refs, flags)?;

    run_generator_and_find_coin(
        py,
        &mut allocator,
        generator,
        args,
        max_cost,
        find_coin,
        flags,
    )
}

// this is like a CoinSpend but with references to the puzzle and solution,
// rather than owning them
type CoinSpendRef = (Coin, PyBackedBytes, PyBackedBytes);

fn convert_list_of_tuples(spends: &Bound<'_, PyAny>) -> PyResult<Vec<CoinSpendRef>> {
    let mut native_spends = Vec::<CoinSpendRef>::new();
    for s in spends.try_iter()? {
        let s = s?;
        let tuple = s.cast::<PyTuple>()?;
        let coin = tuple.get_item(0)?.extract::<Coin>()?;
        let puzzle = tuple.get_item(1)?.extract::<PyBackedBytes>()?;
        let solution = tuple.get_item(2)?.extract::<PyBackedBytes>()?;
        native_spends.push((coin, puzzle, solution));
    }
    Ok(native_spends)
}

#[pyfunction]
fn solution_generator<'p>(
    py: Python<'p>,
    spends: &Bound<'_, PyAny>,
) -> PyResult<Bound<'p, PyBytes>> {
    let spends = convert_list_of_tuples(spends)?;
    Ok(PyBytes::new(py, &native_solution_generator(spends)?))
}

#[pyfunction]
fn solution_generator_backrefs<'p>(
    py: Python<'p>,
    spends: &Bound<'_, PyAny>,
) -> PyResult<Bound<'p, PyBytes>> {
    let spends = convert_list_of_tuples(spends)?;
    Ok(PyBytes::new(
        py,
        &native_solution_generator_backrefs(spends)?,
    ))
}

#[pyfunction]
fn solution_generator_2026<'p>(
    py: Python<'p>,
    spends: &Bound<'_, PyAny>,
) -> PyResult<Bound<'p, PyBytes>> {
    let spends = convert_list_of_tuples(spends)?;
    Ok(PyBytes::new(py, &native_solution_generator_2026(spends)?))
}

#[pyclass]
struct AugSchemeMPL {}

#[pymethods]
impl AugSchemeMPL {
    #[staticmethod]
    #[pyo3(signature = (pk,msg,prepend_pk=None))]
    pub fn sign(pk: &SecretKey, msg: &[u8], prepend_pk: Option<&PublicKey>) -> Signature {
        match prepend_pk {
            Some(prefix) => {
                let mut aug_msg = prefix.to_bytes().to_vec();
                aug_msg.extend_from_slice(msg);
                chia_bls::sign_raw(pk, aug_msg)
            }
            None => chia_bls::sign(pk, msg),
        }
    }

    #[staticmethod]
    pub fn aggregate(sigs: &Bound<'_, PyList>) -> PyResult<Signature> {
        let mut ret = Signature::default();
        for p2 in sigs {
            ret += &p2.extract::<Signature>()?;
        }
        Ok(ret)
    }

    #[staticmethod]
    pub fn verify(py: Python<'_>, pk: &PublicKey, msg: &[u8], sig: &Signature) -> bool {
        py.detach(|| chia_bls::verify(sig, pk, msg))
    }

    #[staticmethod]
    pub fn aggregate_verify(
        py: Python<'_>,
        pks: &Bound<'_, PyList>,
        msgs: &Bound<'_, PyList>,
        sig: &Signature,
    ) -> PyResult<bool> {
        let mut data = Vec::<(PublicKey, Vec<u8>)>::new();
        if pks.len() != msgs.len() {
            return Err(PyRuntimeError::new_err(
                "aggregate_verify expects the same number of public keys as messages",
            ));
        }
        for (pk, msg) in zip(pks, msgs) {
            let pk = pk.extract::<PublicKey>()?;
            let msg = msg.extract::<Vec<u8>>()?;
            data.push((pk, msg));
        }

        py.detach(|| Ok(chia_bls::aggregate_verify(sig, data)))
    }

    #[staticmethod]
    pub fn g2_from_message(msg: &[u8]) -> Signature {
        native_hash_to_g2(msg)
    }

    #[staticmethod]
    pub fn derive_child_sk(sk: &SecretKey, index: u32) -> SecretKey {
        sk.derive_hardened(index)
    }

    #[staticmethod]
    pub fn derive_child_sk_unhardened(sk: &SecretKey, index: u32) -> SecretKey {
        sk.derive_unhardened(index)
    }

    #[staticmethod]
    pub fn derive_child_pk_unhardened(pk: &PublicKey, index: u32) -> PublicKey {
        pk.derive_unhardened(index)
    }

    #[staticmethod]
    pub fn key_gen(seed: &[u8]) -> PyResult<SecretKey> {
        if seed.len() < 32 {
            return Err(PyRuntimeError::new_err(
                "Seed size must be at leat 32 bytes",
            ));
        }
        Ok(SecretKey::from_seed(seed))
    }
}

#[pyfunction]
fn supports_fast_forward(spend: &CoinSpend) -> bool {
    // the test function just attempts the rebase onto a dummy parent coin
    let new_parent = Coin {
        parent_coin_info: [0_u8; 32].into(),
        puzzle_hash: spend.coin.puzzle_hash,
        amount: spend.coin.amount,
    };
    let new_coin = Coin {
        parent_coin_info: new_parent.coin_id(),
        puzzle_hash: spend.coin.puzzle_hash,
        amount: spend.coin.amount,
    };

    let mut a = make_allocator(ConsensusFlags::LIMIT_HEAP);
    let Ok(puzzle) = node_from_bytes(&mut a, spend.puzzle_reveal.as_slice()) else {
        return false;
    };
    let Ok(solution) = node_from_bytes(&mut a, spend.solution.as_slice()) else {
        return false;
    };

    if !chia_consensus::fast_forward::supports_fast_forward(&a, puzzle, solution) {
        return false;
    }

    native_ff(
        &mut a,
        puzzle,
        solution,
        &spend.coin,
        &new_coin,
        &new_parent,
    )
    .is_ok()
}

#[pyfunction]
fn fast_forward_singleton<'p>(
    py: Python<'p>,
    spend: &CoinSpend,
    new_coin: &Coin,
    new_parent: &Coin,
) -> PyResult<Bound<'p, PyBytes>> {
    let mut a = make_allocator(ConsensusFlags::LIMIT_HEAP);
    let puzzle = node_from_bytes(&mut a, spend.puzzle_reveal.as_slice()).map_err(map_pyerr)?;
    let solution = node_from_bytes(&mut a, spend.solution.as_slice()).map_err(map_pyerr)?;

    let new_solution = native_ff(&mut a, puzzle, solution, &spend.coin, new_coin, new_parent)?;
    Ok(PyBytes::new(
        py,
        node_to_bytes(&a, new_solution)
            .map_err(map_pyerr)?
            .as_slice(),
    ))
}

#[pyfunction]
#[pyo3(name = "validate_clvm_and_signature")]
#[pyo3(signature = (new_spend, max_cost, constants, flags, timeout=f64::INFINITY))]
#[allow(clippy::type_complexity)]
pub fn py_validate_clvm_and_signature(
    py: Python<'_>,
    new_spend: &SpendBundle,
    max_cost: u64,
    constants: &ConsensusConstants,
    flags: ConsensusFlags,
    timeout: f64,
) -> PyResult<(OwnedSpendBundleConditions, Vec<([u8; 32], GTElement)>, f64)> {
    let timeout = if timeout.is_nan() || timeout < 0.0 {
        return Err(PyValueError::new_err(
            "timeout must be a non-negative number of seconds",
        ));
    } else {
        // Overflow and +inf are clamped to Duration::MAX instead of panicking.
        Duration::try_from_secs_f64(timeout).unwrap_or(Duration::MAX)
    };
    let start_time = Instant::now();
    let (owned_conditions, additions) =
        py.detach(|| validate_clvm_and_signature(new_spend, max_cost, constants, flags, timeout))?;
    let duration = start_time.elapsed();
    Ok((owned_conditions, additions, duration.as_secs_f64()))
}

#[pyfunction]
#[pyo3(name = "get_conditions_from_spendbundle")]
pub fn py_get_conditions_from_spendbundle(
    spend_bundle: &SpendBundle,
    max_cost: u64,
    constants: &ConsensusConstants,
    prev_tx_height: u32,
) -> PyResult<OwnedSpendBundleConditions> {
    use chia_consensus::allocator::make_allocator;
    use chia_consensus::owned_conditions::OwnedSpendBundleConditions;
    let mut a = make_allocator(ConsensusFlags::LIMIT_HEAP);
    let conditions =
        get_conditions_from_spendbundle(&mut a, spend_bundle, max_cost, prev_tx_height, constants)?;
    Ok(OwnedSpendBundleConditions::from(&a, conditions))
}

#[pyfunction]
#[pyo3(name = "get_flags_for_height_and_constants")]
pub fn py_get_flags_for_height_and_constants(
    prev_tx_height: u32,
    constants: &ConsensusConstants,
) -> u32 {
    get_flags_for_height_and_constants(prev_tx_height, constants).bits()
}

#[pyo3::pyfunction]
#[pyo3(name = "is_overflow_block")]
pub fn py_is_overflow_block(
    constants: &ConsensusConstants,
    signage_point_index: u8,
) -> pyo3::PyResult<bool> {
    Ok(is_overflow_block(
        constants.num_sps_sub_slot,
        constants.num_sp_intervals_extra,
        signage_point_index,
    )?)
}

#[pyo3::pyfunction]
#[pyo3(name = "calculate_sp_interval_iters")]
pub fn py_calculate_sp_interval_iters(
    constants: &ConsensusConstants,
    sub_slot_iters: u64,
) -> pyo3::PyResult<u64> {
    Ok(calculate_sp_interval_iters(
        constants.num_sps_sub_slot,
        sub_slot_iters,
    )?)
}

#[pyo3::pyfunction]
#[pyo3(name = "calculate_sp_iters")]
pub fn py_calculate_sp_iters(
    constants: &ConsensusConstants,
    sub_slot_iters: u64,
    signage_point_index: u8,
) -> pyo3::PyResult<u64> {
    Ok(calculate_sp_iters(
        constants.num_sps_sub_slot,
        sub_slot_iters,
        signage_point_index,
    )?)
}

#[pyo3::pyfunction]
#[pyo3(name = "calculate_ip_iters")]
pub fn py_calculate_ip_iters(
    constants: &ConsensusConstants,
    sub_slot_iters: u64,
    signage_point_index: u8,
    required_iters: u64,
) -> pyo3::PyResult<u64> {
    Ok(calculate_ip_iters(
        constants.num_sps_sub_slot,
        constants.num_sp_intervals_extra,
        sub_slot_iters,
        signage_point_index,
        required_iters,
    )?)
}

#[pyo3::pyfunction]
pub fn get_spends_for_trusted_block(
    py: Python<'_>,
    constants: &ConsensusConstants,
    // the serialized generator; `flags` decides classic vs serde_2026 decoding
    generator: PyBuffer<u8>,
    block_refs: &Bound<'_, PySequence>,
    flags: ConsensusFlags,
) -> pyo3::PyResult<Py<PyAny>> {
    let block_ref_buffers = extract_buffers(block_refs)?;
    let refs: Vec<&[u8]> = block_ref_buffers.iter().map(py_to_slice).collect();

    let generator_bytes = generator_as_slice(&generator)?;
    let output =
        py.detach(|| get_coinspends_for_trusted_block(constants, generator_bytes, &refs, flags))?;

    let dict = PyDict::new(py);
    dict.set_item("block_spends", output)?;
    Ok(dict.into_any().unbind())
}

#[pyo3::pyfunction]
pub fn get_spends_for_trusted_block_with_conditions<'a>(
    py: Python<'a>,
    constants: &ConsensusConstants,
    // the serialized generator; `flags` decides classic vs serde_2026 decoding
    generator: PyBuffer<u8>,
    block_refs: &Bound<'a, PySequence>,
    flags: ConsensusFlags,
) -> pyo3::PyResult<Py<PyAny>> {
    let block_ref_buffers = extract_buffers(block_refs)?;
    let refs: Vec<&[u8]> = block_ref_buffers.iter().map(py_to_slice).collect();

    let generator_bytes = generator_as_slice(&generator)?;
    let output = py.detach(|| {
        get_coinspends_with_conditions_for_trusted_block(constants, generator_bytes, &refs, flags)
    })?;

    let pylist = PyList::empty(py);
    for (coinspend, cond_output) in output {
        let dict = PyDict::new(py);
        dict.set_item("coin_spend", coinspend)?;
        let cond_list = PyList::empty(py);
        for (opcode, bytes_vec) in cond_output {
            let arg_list = PyList::empty(py);
            for bytes in bytes_vec {
                let pybytes = PyBytes::new(py, bytes.as_slice());
                arg_list.append(pybytes)?;
            }

            let tuple = (opcode, arg_list);
            cond_list.append(tuple)?;
        }

        dict.set_item("conditions", cond_list)?;
        pylist.append(dict)?;
    }
    Ok(pylist.into_any().unbind())
}

#[pyo3::pyfunction]
#[pyo3(name = "is_canonical_serialization")]
pub fn py_is_canonical_serialization(buf: &[u8]) -> bool {
    is_canonical_serialization(buf)
}

#[allow(clippy::too_many_arguments)]
#[pyo3::pyfunction]
pub fn create_v2_single_plot_group(
    filename: &str,
    k: u8,
    strength: u8,
    plot_group_id: Bytes32,
    plot_index: u16,
    meta_group: u8,
    memo: &[u8],
) -> PyResult<()> {
    Ok(chia_pos2::create_v2_single_plot_group(
        Path::new(filename),
        k,
        strength,
        &plot_group_id.to_bytes(),
        plot_index,
        meta_group,
        memo,
    )?)
}

#[pyclass(get_all)]
pub struct PlotQualityChain {
    pub chain: PartialProof,
    pub plot_index: u16,
}

#[pyclass]
pub struct Prover(chia_pos2::Prover);

#[pymethods]
impl Prover {
    #[new]
    pub fn new(plot_path: &str) -> PyResult<Self> {
        Ok(Self(chia_pos2::Prover::new(Path::new(plot_path))?))
    }

    pub fn get_qualities_for_challenge(
        &self,
        py: Python<'_>,
        challenge: Bytes32,
    ) -> PyResult<Vec<PlotQualityChain>> {
        let qualities = py.detach(|| self.0.get_qualities_for_challenge(&challenge.to_bytes()))?;
        Ok(qualities
            .into_iter()
            .map(|q| PlotQualityChain {
                chain: PartialProof {
                    fragments: q.chain.chain_links,
                },
                plot_index: q.plot_index,
            })
            .collect())
    }

    pub fn size(&self) -> u8 {
        self.0.size()
    }

    pub fn plot_group_id(&self) -> Bytes32 {
        self.0.plot_group_id().into()
    }

    pub fn plot_id_for_index(&self, plot_index: u16) -> Bytes32 {
        self.0.plot_id_for_index(plot_index).into()
    }

    pub fn get_strength(&self) -> u8 {
        self.0.get_strength()
    }

    pub fn get_filename(&self) -> String {
        self.0.get_filename()
    }

    pub fn get_memo(&self) -> Vec<u8> {
        self.0.get_memo().to_vec()
    }

    pub fn get_meta_group(&self) -> u8 {
        self.0.get_meta_group()
    }

    pub fn get_group_size(&self) -> u16 {
        self.0.get_group_size()
    }

    pub fn to_bytes(&self) -> PyResult<Vec<u8>> {
        bincode::serialize(&self.0)
            .map_err(|m| PyRuntimeError::new_err(format!("failed to serialize Prover {m:?}")))
    }

    #[staticmethod]
    pub fn from_bytes(b: &[u8]) -> PyResult<Self> {
        Ok(Self(bincode::deserialize::<chia_pos2::Prover>(b).map_err(
            |m| PyRuntimeError::new_err(format!("failed to deserialize Prover {m:?}")),
        )?))
    }
}

#[pyo3::pyfunction]
pub fn validate_proof_v2(
    plot_group_id: Bytes32,
    plot_index: u16,
    size: u8,
    plot_strength: u8,
    meta_group: u8,
    challenge: Bytes32,
    proof: &[u8],
) -> Option<Bytes32> {
    chia_pos2::validate_proof_v2(
        &plot_group_id.to_bytes(),
        plot_index,
        size,
        plot_strength,
        meta_group,
        &challenge.to_bytes(),
        proof,
    )
    .map(|quality| -> Bytes32 {
        let mut sha256 = Sha256::new();
        sha256.update(chia_pos2::serialize_quality(
            &quality.chain_links,
            plot_strength,
        ));
        sha256.finalize().into()
    })
}

#[pyo3::pyfunction]
pub fn solve_proof(
    py: Python<'_>,
    fragments: &PartialProof,
    plot_id: Bytes32,
    strength: u8,
    k: u8,
) -> Vec<u8> {
    py.detach(|| {
        chia_pos2::solve_proof(
            &chia_pos2::QualityChain {
                chain_links: fragments.fragments,
            },
            &plot_id.to_bytes(),
            k,
            strength,
        )
    })
}

/// Converts full proof bytes to quality string (does not validate the proof).
/// Returns the serialized quality string, or None if proof format is invalid.
#[pyo3::pyfunction]
pub fn quality_string_from_proof(
    plot_id: Bytes32,
    size: u8,
    plot_strength: u8,
    proof: &[u8],
) -> Option<Bytes32> {
    chia_pos2::quality_string_from_proof(&plot_id.to_bytes(), size, plot_strength, proof).map(
        |quality| -> Bytes32 {
            let mut sha256 = Sha256::new();
            sha256.update(chia_pos2::serialize_quality(
                &quality.chain_links,
                plot_strength,
            ));
            sha256.finalize().into()
        },
    )
}

#[pyfunction]
fn create_vdf_discriminant(
    py: Python<'_>,
    challenge: Bytes32,
    size_bits: u16,
) -> Option<chia_protocol::Bytes> {
    py.detach(|| vdf::create_vdf_discriminant(&challenge, size_bits).map(Into::into))
}

#[pyfunction]
fn verify_vdf(
    py: Python<'_>,
    discriminant: chia_protocol::Bytes,
    input: &ClassgroupElement,
    output_and_witness: chia_protocol::Bytes,
    iterations: u64,
    witness_type: u8,
) -> bool {
    py.detach(|| {
        vdf::verify_vdf(
            discriminant.as_ref(),
            input,
            output_and_witness.as_ref(),
            iterations,
            witness_type,
        )
    })
}

#[pymodule]
pub fn chia_rs(py: Python<'_>, m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(create_vdf_discriminant, m)?)?;
    m.add_function(wrap_pyfunction!(verify_vdf, m)?)?;

    // generator functions
    m.add_function(wrap_pyfunction!(run_block_generator, m)?)?;
    m.add_function(wrap_pyfunction!(run_block_generator2, m)?)?;
    m.add_function(wrap_pyfunction!(generator_interned_vbytes_trusted, m)?)?;
    m.add_function(wrap_pyfunction!(additions_and_removals, m)?)?;
    m.add_function(wrap_pyfunction!(solution_generator, m)?)?;
    m.add_function(wrap_pyfunction!(solution_generator_backrefs, m)?)?;
    m.add_function(wrap_pyfunction!(solution_generator_2026, m)?)?;
    m.add_function(wrap_pyfunction!(supports_fast_forward, m)?)?;
    m.add_function(wrap_pyfunction!(fast_forward_singleton, m)?)?;
    m.add_class::<OwnedSpendBundleConditions>()?;
    m.add_class::<BlockBuilder>()?;
    m.add_class::<InternedBlockBuilder>()?;
    m.add(
        "ELIGIBLE_FOR_DEDUP",
        chia_consensus::conditions::ELIGIBLE_FOR_DEDUP,
    )?;
    m.add(
        "ELIGIBLE_FOR_FF",
        chia_consensus::conditions::ELIGIBLE_FOR_FF,
    )?;
    m.add_class::<OwnedSpendConditions>()?;

    // pot functions
    m.add_function(wrap_pyfunction!(py_calculate_sp_interval_iters, m)?)?;
    m.add_function(wrap_pyfunction!(py_calculate_sp_iters, m)?)?;
    m.add_function(wrap_pyfunction!(py_calculate_ip_iters, m)?)?;
    m.add_function(wrap_pyfunction!(py_is_overflow_block, m)?)?;
    m.add_function(wrap_pyfunction!(py_expected_plot_size, m)?)?;

    // pos2 functions
    m.add_function(wrap_pyfunction!(create_v2_single_plot_group, m)?)?;
    m.add_function(wrap_pyfunction!(validate_proof_v2, m)?)?;
    m.add_function(wrap_pyfunction!(solve_proof, m)?)?;
    m.add_function(wrap_pyfunction!(quality_string_from_proof, m)?)?;
    m.add_class::<Prover>()?;
    m.add_class::<PartialProof>()?;
    m.add_class::<PlotQualityChain>()?;

    // check time lock
    m.add_function(wrap_pyfunction!(py_check_time_locks, m)?)?;

    // CLVM validation
    m.add_function(wrap_pyfunction!(py_is_canonical_serialization, m)?)?;

    // constants
    m.add_class::<ConsensusConstants>()?;

    // merkle tree
    m.add_class::<MerkleSet>()?;
    m.add_function(wrap_pyfunction!(confirm_included_already_hashed, m)?)?;
    m.add_function(wrap_pyfunction!(confirm_not_included_already_hashed, m)?)?;

    // spendbundle validation
    m.add_function(wrap_pyfunction!(py_validate_clvm_and_signature, m)?)?;
    m.add_function(wrap_pyfunction!(py_get_conditions_from_spendbundle, m)?)?;
    m.add_function(wrap_pyfunction!(py_get_flags_for_height_and_constants, m)?)?;

    // get spends for generator
    m.add_function(wrap_pyfunction!(get_spends_for_trusted_block, m)?)?;
    m.add_function(wrap_pyfunction!(
        get_spends_for_trusted_block_with_conditions,
        m
    )?)?;

    m.add_function(wrap_pyfunction!(compute_plot_id_v1, m)?)?;
    m.add_function(wrap_pyfunction!(compute_plot_id_v2, m)?)?;
    m.add_function(wrap_pyfunction!(compute_plot_group_id_v2, m)?)?;

    // flags affecting consensus
    m.add("NO_UNKNOWN_CONDS", ConsensusFlags::NO_UNKNOWN_CONDS.bits())?;
    m.add(
        "STRICT_ARGS_COUNT",
        ConsensusFlags::STRICT_ARGS_COUNT.bits(),
    )?;
    m.add("MEMPOOL_MODE", MEMPOOL_MODE.bits())?;
    m.add(
        "DONT_VALIDATE_SIGNATURE",
        ConsensusFlags::DONT_VALIDATE_SIGNATURE.bits(),
    )?;
    m.add(
        "COMPUTE_FINGERPRINT",
        ConsensusFlags::COMPUTE_FINGERPRINT.bits(),
    )?;
    m.add("COST_CONDITIONS", ConsensusFlags::COST_CONDITIONS.bits())?;
    m.add("SIMPLE_GENERATOR", ConsensusFlags::SIMPLE_GENERATOR.bits())?;
    m.add("LIMIT_SPENDS", ConsensusFlags::LIMIT_SPENDS.bits())?;
    m.add(
        "INTERNED_SPEND_LIST",
        ConsensusFlags::INTERNED_SPEND_LIST.bits(),
    )?;
    m.add(
        "SERDE_2026_MAGIC_PREFIX",
        PyBytes::new(py, &SERDE_2026_MAGIC_PREFIX),
    )?;

    // flags from clvm_rs, affecting execution
    m.add_function(wrap_pyfunction!(run_chia_program, m)?)?;
    m.add("CANONICAL_INTS", ConsensusFlags::CANONICAL_INTS.bits())?;
    m.add("NO_UNKNOWN_OPS", ConsensusFlags::NO_UNKNOWN_OPS.bits())?;
    m.add("LIMIT_HEAP", ConsensusFlags::LIMIT_HEAP.bits())?;
    m.add("RELAXED_BLS", ConsensusFlags::RELAXED_BLS.bits())?;
    m.add("ENABLE_GC", ConsensusFlags::ENABLE_GC.bits())?;
    m.add(
        "ENABLE_KECCAK_OPS_OUTSIDE_GUARD",
        ConsensusFlags::ENABLE_KECCAK_OPS_OUTSIDE_GUARD.bits(),
    )?;
    m.add("DISABLE_OP", ConsensusFlags::DISABLE_OP.bits())?;
    m.add(
        "ENABLE_SHA256_TREE",
        ConsensusFlags::ENABLE_SHA256_TREE.bits(),
    )?;
    m.add("ENABLE_SECP_OPS", ConsensusFlags::ENABLE_SECP_OPS.bits())?;
    m.add("MALACHITE", ConsensusFlags::MALACHITE.bits())?;
    m.add(
        "SOFTFORK_ACCOUNTING",
        ConsensusFlags::SOFTFORK_ACCOUNTING.bits(),
    )?;

    m.add_class::<PyPlotParam>()?;

    // Chia classes
    m.add_class::<Coin>()?;
    m.add_class::<CoinRecord>()?;
    m.add_class::<PoolTarget>()?;
    m.add_class::<ClassgroupElement>()?;
    m.add_class::<EndOfSubSlotBundle>()?;
    m.add_class::<TransactionsInfo>()?;
    m.add_class::<FoliageTransactionBlock>()?;
    m.add_class::<FoliageBlockData>()?;
    m.add_class::<Foliage>()?;
    m.add_class::<ProofOfSpace>()?;
    m.add_class::<RewardChainBlockUnfinished>()?;
    m.add_class::<RewardChainBlock>()?;
    m.add_class::<ChallengeBlockInfo>()?;
    m.add_class::<ChallengeChainSubSlot>()?;
    m.add_class::<InfusedChallengeChainSubSlot>()?;
    m.add_class::<RewardChainSubSlot>()?;
    m.add_class::<SubSlotProofs>()?;
    m.add_class::<SpendBundle>()?;
    m.add_class::<Program>()?;
    m.add_class::<CoinSpend>()?;
    m.add_class::<VDFInfo>()?;
    m.add_class::<VDFProof>()?;
    m.add_class::<SubSlotData>()?;
    m.add_class::<SubEpochData>()?;
    m.add_class::<SubEpochChallengeSegment>()?;
    m.add_class::<SubEpochSegments>()?;
    m.add_class::<SubEpochSummary>()?;
    m.add_class::<UnfinishedBlock>()?;
    m.add_class::<FullBlock>()?;
    m.add_class::<BlockRecord>()?;
    m.add_class::<WeightProof>()?;
    m.add_class::<RecentChainData>()?;
    m.add_class::<ProofBlockHeader>()?;
    m.add_class::<TimestampedPeerInfo>()?;

    // wallet protocol
    m.add_class::<RequestPuzzleSolution>()?;
    m.add_class::<PuzzleSolutionResponse>()?;
    m.add_class::<RespondPuzzleSolution>()?;
    m.add_class::<RejectPuzzleSolution>()?;
    m.add_class::<SendTransaction>()?;
    m.add_class::<TransactionAck>()?;
    m.add_class::<NewPeakWallet>()?;
    m.add_class::<RequestBlockHeader>()?;
    m.add_class::<RespondBlockHeader>()?;
    m.add_class::<RejectHeaderRequest>()?;
    m.add_class::<RequestRemovals>()?;
    m.add_class::<RespondRemovals>()?;
    m.add_class::<RejectRemovalsRequest>()?;
    m.add_class::<RequestAdditions>()?;
    m.add_class::<RespondAdditions>()?;
    m.add_class::<RejectAdditionsRequest>()?;
    m.add_class::<RespondBlockHeaders>()?;
    m.add_class::<RejectBlockHeaders>()?;
    m.add_class::<RequestBlockHeaders>()?;
    m.add_class::<RequestHeaderBlocks>()?;
    m.add_class::<RejectHeaderBlocks>()?;
    m.add_class::<RespondHeaderBlocks>()?;
    m.add_class::<HeaderBlock>()?;
    m.add_class::<UnfinishedHeaderBlock>()?;
    m.add_class::<CoinState>()?;
    m.add_class::<RegisterForPhUpdates>()?;
    m.add_class::<RespondToPhUpdates>()?;
    m.add_class::<RegisterForCoinUpdates>()?;
    m.add_class::<RespondToCoinUpdates>()?;
    m.add_class::<CoinStateUpdate>()?;
    m.add_class::<RequestChildren>()?;
    m.add_class::<RespondChildren>()?;
    m.add_class::<RequestSesInfo>()?;
    m.add_class::<RespondSesInfo>()?;
    m.add_class::<RequestFeeEstimates>()?;
    m.add_class::<RespondFeeEstimates>()?;
    m.add_class::<RequestRemovePuzzleSubscriptions>()?;
    m.add_class::<RespondRemovePuzzleSubscriptions>()?;
    m.add_class::<RequestRemoveCoinSubscriptions>()?;
    m.add_class::<RespondRemoveCoinSubscriptions>()?;
    m.add_class::<CoinStateFilters>()?;
    m.add_class::<RequestPuzzleState>()?;
    m.add_class::<RespondPuzzleState>()?;
    m.add_class::<RejectPuzzleState>()?;
    m.add_class::<RequestCoinState>()?;
    m.add_class::<RespondCoinState>()?;
    m.add_class::<RejectCoinState>()?;
    m.add_class::<MempoolItemsAdded>()?;
    m.add_class::<MempoolItemsRemoved>()?;
    m.add_class::<RemovedMempoolItem>()?;
    m.add_class::<RequestCostInfo>()?;
    m.add_class::<RespondCostInfo>()?;

    // full node protocol
    m.add_class::<NewPeak>()?;
    m.add_class::<NewTransaction>()?;
    m.add_class::<RequestTransaction>()?;
    m.add_class::<RespondTransaction>()?;
    m.add_class::<RequestProofOfWeight>()?;
    m.add_class::<RespondProofOfWeight>()?;
    m.add_class::<RequestBlock>()?;
    m.add_class::<RejectBlock>()?;
    m.add_class::<RequestBlocks>()?;
    m.add_class::<RespondBlocks>()?;
    m.add_class::<RejectBlocks>()?;
    m.add_class::<RespondBlock>()?;
    m.add_class::<NewUnfinishedBlock>()?;
    m.add_class::<RequestUnfinishedBlock>()?;
    m.add_class::<RespondUnfinishedBlock>()?;
    m.add_class::<NewSignagePointOrEndOfSubSlot>()?;
    m.add_class::<RequestSignagePointOrEndOfSubSlot>()?;
    m.add_class::<RespondSignagePoint>()?;
    m.add_class::<RespondEndOfSubSlot>()?;
    m.add_class::<RequestMempoolTransactions>()?;
    m.add_class::<NewCompactVDF>()?;
    m.add_class::<RequestCompactVDF>()?;
    m.add_class::<RespondCompactVDF>()?;
    m.add_class::<RequestPeers>()?;
    m.add_class::<RespondPeers>()?;
    m.add_class::<NewUnfinishedBlock2>()?;
    m.add_class::<RequestUnfinishedBlock2>()?;
    m.add_class::<Handshake>()?;
    m.add_class::<FeeEstimate>()?;
    m.add_class::<FeeEstimateGroup>()?;
    m.add_class::<FeeRate>()?;
    m.add_class::<LazyNode>()?;
    m.add_class::<Message>()?;

    m.add_function(wrap_pyfunction!(serialized_length, m)?)?;
    m.add_function(wrap_pyfunction!(serialized_length_trusted, m)?)?;
    m.add_function(wrap_pyfunction!(compute_merkle_set_root, m)?)?;
    m.add_function(wrap_pyfunction!(tree_hash, m)?)?;
    m.add_function(wrap_pyfunction!(tree_hash_2026, m)?)?;
    m.add_function(wrap_pyfunction!(max_canonical_blob_size, m)?)?;
    m.add_function(wrap_pyfunction!(reencode_2026, m)?)?;
    m.add_function(wrap_pyfunction!(get_puzzle_and_solution_for_coin, m)?)?;
    m.add_function(wrap_pyfunction!(get_puzzle_and_solution_for_coin2, m)?)?;

    // facilities from chia-bls

    m.add_class::<PublicKey>()?;
    m.add_class::<Signature>()?;
    m.add_class::<GTElement>()?;
    m.add_class::<SecretKey>()?;
    m.add_class::<AugSchemeMPL>()?;
    m.add_class::<BlsCache>()?;

    add_datalayer_submodule(py, m)?;

    Ok(())
}

pub fn add_datalayer_submodule(py: Python<'_>, parent: &Bound<'_, PyModule>) -> PyResult<()> {
    use chia_datalayer::*;

    let datalayer = PyModule::new(py, "datalayer")?;
    parent.add_submodule(&datalayer)?;

    datalayer.add_class::<BlockStatusCache>()?;
    datalayer.add_class::<DeltaReader>()?;
    datalayer.add_class::<MerkleBlob>()?;
    datalayer.add_class::<InternalNode>()?;
    datalayer.add_class::<LeafNode>()?;
    datalayer.add_class::<KeyId>()?;
    datalayer.add_class::<ValueId>()?;
    datalayer.add_class::<TreeIndex>()?;
    datalayer.add_class::<ProofOfInclusionLayer>()?;
    datalayer.add_class::<ProofOfInclusion>()?;
    datalayer.add_class::<DeltaFileCache>()?;

    datalayer.add("BLOCK_SIZE", BLOCK_SIZE)?;
    datalayer.add("DATA_SIZE", DATA_SIZE)?;
    datalayer.add("METADATA_SIZE", METADATA_SIZE)?;

    python_exceptions::add_to_module(py, &datalayer)?;

    // https://github.com/PyO3/pyo3/issues/1517#issuecomment-808664021
    // https://github.com/PyO3/pyo3/issues/759
    py.import("sys")?
        .getattr("modules")?
        .set_item("chia_rs.datalayer", datalayer)?;

    Ok(())
}
