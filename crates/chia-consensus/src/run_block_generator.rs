use crate::allocator::make_allocator;
use crate::condition_sanitizers::parse_amount;
use crate::conditions::{
    EmptyVisitor, MAX_SPENDS_PER_BLOCK, ParseState, SpendBundleConditions, parse_spends,
    process_single_spend, validate_conditions, validate_signature,
};
use crate::consensus_constants::ConsensusConstants;
use crate::flags::ConsensusFlags;
use crate::generator_cost::interned_vbytes;
use crate::opcodes::{
    AGG_SIG_AMOUNT, AGG_SIG_ME, AGG_SIG_PARENT, AGG_SIG_PARENT_AMOUNT, AGG_SIG_PARENT_PUZZLE,
    AGG_SIG_PUZZLE, AGG_SIG_PUZZLE_AMOUNT, AGG_SIG_UNSAFE, CREATE_COIN,
};
use crate::serde_2026::{
    max_canonical_blob_size, node_from_bytes_2026, node_from_bytes_2026_trusted,
};
use crate::validation_error::{ErrorCode, ValidationErr, first};
use chia_bls::{BlsCache, Signature};
use chia_protocol::{BytesImpl, Coin, CoinSpend, Program};
use chia_puzzles::{CHIALISP_DESERIALISATION, ROM_BOOTSTRAP_GENERATOR};
use clvm_traits::FromClvm;
use clvm_traits::MatchByte;
use clvm_utils::{TreeCache, tree_hash_cached};
use clvmr::SExp;
use clvmr::allocator::{Allocator, NodePtr};
use clvmr::chia_dialect::ChiaDialect;
use clvmr::cost::Cost;
use clvmr::reduction::Reduction;
use clvmr::run_program::run_program;
use clvmr::serde::{InternedTree, intern_tree_limited, node_from_bytes, node_from_bytes_backrefs};

pub fn subtract_cost(cost_left: &mut Cost, subtract: Cost) -> Result<(), ValidationErr> {
    if subtract > *cost_left {
        Err(ValidationErr::Err(ErrorCode::CostExceeded))
    } else {
        *cost_left -= subtract;
        Ok(())
    }
}

/// Prepares the arguments passed to the block generator. They are in the form:
/// (DESERIALIZER_MOD (block1 block2 block3 ...))
pub fn setup_generator_args<GenBuf: AsRef<[u8]>, I: IntoIterator<Item = GenBuf>>(
    a: &mut Allocator,
    block_refs: I,
    flags: ConsensusFlags,
) -> Result<NodePtr, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    // once we have soft-forked in requiring simple generators, we no longer
    // need to pass in the deserialization program
    if flags.contains(ConsensusFlags::SIMPLE_GENERATOR) {
        if block_refs.into_iter().next().is_some() {
            return Err(ValidationErr::Err(ErrorCode::TooManyGeneratorRefs));
        }
        return Ok(a.nil());
    }
    let clvm_deserializer = node_from_bytes(a, &CHIALISP_DESERIALISATION)?;

    // iterate in reverse order since we're building a linked list from
    // the tail
    let mut blocks = NodePtr::NIL;
    for g in block_refs.into_iter().rev() {
        let ref_gen = a.new_atom(g.as_ref())?;
        blocks = a.new_pair(ref_gen, blocks)?;
    }

    // the first argument to the generator is the serializer, followed by a list
    // of the blocks it requested.
    let args = a.new_pair(blocks, NodePtr::NIL)?;
    Ok(a.new_pair(clvm_deserializer, args)?)
}

/// Runs the generator ROM and passes in the program (transactions generator).
/// The program is expected to return a list of spends. Each item being:
///
/// (parent-coin-id puzzle-reveal amount solution)
///
/// The puzzle-reveals are then executed with the corresponding solution being
/// passed as the argument. The output from those puzzles are lists of
/// conditions. The conditions are parsed and returned in the
/// SpendBundleConditions. Some conditions are validated, and if invalid may
/// cause the function to return an error.
///
/// Creates an allocator internally based on the consensus flags (using
/// `make_allocator(flags)`). The returned conditions own their data.
#[allow(clippy::too_many_arguments)]
pub fn run_block_generator<GenBuf: AsRef<[u8]>, I: IntoIterator<Item = GenBuf>>(
    program: &[u8],
    block_refs: I,
    max_cost: u64,
    flags: ConsensusFlags,
    signature: &Signature,
    bls_cache: Option<&BlsCache>,
    constants: &ConsensusConstants,
) -> Result<SpendBundleConditions, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    check_generator_quote(program, flags)?;
    let mut a = make_allocator(flags);
    let mut cost_left = max_cost;
    let byte_cost = program.len() as u64 * constants.cost_per_byte;

    subtract_cost(&mut cost_left, byte_cost)?;

    let rom_generator = node_from_bytes(&mut a, &ROM_BOOTSTRAP_GENERATOR)?;
    let program = node_from_bytes_backrefs(&mut a, program)?;
    check_generator_node(&a, program, flags)?;

    // this is setting up the arguments to be passed to the generator ROM,
    // not the actual generator (the ROM does that).
    // iterate in reverse order since we're building a linked list from
    // the tail
    let mut args = a.nil();
    for g in block_refs.into_iter().rev() {
        let ref_gen = a.new_atom(g.as_ref())?;
        args = a.new_pair(ref_gen, args)?;
    }

    args = a.new_pair(args, a.nil())?;
    let args = a.new_pair(args, a.nil())?;
    let args = a.new_pair(program, args)?;

    let dialect = ChiaDialect::new(flags.to_clvm_flags());
    let Reduction(clvm_cost, generator_output) =
        run_program(&mut a, &dialect, rom_generator, args, cost_left)?;

    subtract_cost(&mut cost_left, clvm_cost)?;

    // we pass in what's left of max_cost here, to fail early in case the
    // cost of a condition brings us over the cost limit
    let mut result = parse_spends::<EmptyVisitor>(
        &a,
        generator_output,
        cost_left,
        0, // clvm_cost is not known per puzzle pre-hard fork
        flags,
        signature,
        bls_cache,
        constants,
    )?;
    result.cost += max_cost - cost_left;
    result.execution_cost = clvm_cost;
    Ok(result)
}

fn extract_n<const N: usize>(
    a: &Allocator,
    mut n: NodePtr,
    e: ErrorCode,
) -> Result<[NodePtr; N], ValidationErr> {
    let mut ret: [NodePtr; N] = [NodePtr::NIL; N];
    let mut counter = 0;
    assert!(N > 0);
    while let Some((item, rest)) = a.next(n) {
        if counter == N - 1 {
            break;
        }
        n = rest;
        ret[counter] = item;
        counter += 1;
    }
    if counter != N - 1 {
        return Err(ValidationErr::Err(e));
    }
    ret[counter] = n;
    Ok(ret)
}

// this function checks if the generator start with a quote
// this is required after the SIMPLE_GENERATOR fork is active
#[inline]
pub fn check_generator_quote(program: &[u8], flags: ConsensusFlags) -> Result<(), ValidationErr> {
    if flags.contains(ConsensusFlags::INTERNED_SPEND_LIST) {
        // nothing to check at the byte level: serde_2026 (the only legal
        // encoding, enforced by node_from_bytes_2026 at parse time) can't be
        // examined for the quote shape; quote enforcement happens
        // post-deserialization in check_generator_node() instead
        return Ok(());
    }
    if !flags.contains(ConsensusFlags::SIMPLE_GENERATOR) || program.starts_with(&[0xff, 0x01]) {
        Ok(())
    } else {
        Err(ValidationErr::Err(ErrorCode::ComplexGeneratorReceived))
    }
}

// this function is mostly the same as above but is a double check in case of
// discrepancies in serialized vs deserialized forms
//
// INTERNED_SPEND_LIST always implies the quote requirement too: serde_2026
// generators can't be quote-checked at the byte level (see
// check_generator_quote() above), so this is their only enforcement point. In
// practice SIMPLE_GENERATOR (soft_fork9) is always active by the time
// INTERNED_SPEND_LIST (hard_fork2) is, but callers can construct flags
// directly (tests, wheel bindings), so don't rely on that coupling here.
#[inline]
pub fn check_generator_node(
    a: &Allocator,
    program: NodePtr,
    flags: ConsensusFlags,
) -> Result<(), ValidationErr> {
    if !flags.intersects(ConsensusFlags::SIMPLE_GENERATOR | ConsensusFlags::INTERNED_SPEND_LIST) {
        return Ok(());
    }
    // this expects an atom with a single byte value of 1 as the first value in the list
    match <(MatchByte<1>, NodePtr)>::from_clvm(a, program) {
        Err(..) => Err(ValidationErr::Err(ErrorCode::ComplexGeneratorReceived)),
        _ => Ok(()),
    }
}

/// This has the same behavior as run_block_generator() but implements the
/// generator ROM in rust instead of using the CLVM implementation.
/// it is not backwards compatible in the CLVM cost computation (in this version
/// you only pay cost for the generator, the puzzles and the conditions).
/// it also does not apply the stack depth or object allocation limits the same,
/// as each puzzle run in its own environment.
///
/// Creates an allocator internally based on the consensus flags (using
/// `make_allocator(flags)`). The returned conditions own their data.
/// ISOLATE_PUZZLES restores the allocator to its post-generator checkpoint
/// before each puzzle. Generator allocations remain charged, while allocations
/// from earlier puzzles no longer count toward the allocation limits.
#[allow(clippy::too_many_arguments)]
pub fn run_block_generator2<GenBuf: AsRef<[u8]>, I: IntoIterator<Item = GenBuf>>(
    program: &[u8],
    block_refs: I,
    max_cost: u64,
    flags: ConsensusFlags,
    signature: &Signature,
    bls_cache: Option<&BlsCache>,
    constants: &ConsensusConstants,
) -> Result<SpendBundleConditions, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    let interned_generator = flags.contains(ConsensusFlags::INTERNED_SPEND_LIST);

    if !interned_generator {
        check_generator_quote(program, flags)?;
    }

    let (mut a, base_cost, program) = if interned_generator {
        let mut decode_allocator = Allocator::new();
        // a sanity bound on the wire size, admitting the level-0 encoding of
        // every generator whose total cost fits `max_cost`; the exact cost is
        // charged after interning
        let max_blob_size = max_canonical_blob_size(max_cost, constants.cost_per_byte);
        let program_node = node_from_bytes_2026(&mut decode_allocator, program, max_blob_size)?;
        let interned = intern_tree_limited(&decode_allocator, program_node, u32::MAX as usize)
            .map_err(|_| ValidationErr::Err(ErrorCode::GeneratorRuntimeError))?;
        let cost = interned_vbytes(&interned) * constants.cost_per_byte;
        let InternedTree {
            allocator, root, ..
        } = interned;
        drop(decode_allocator);
        (allocator, cost, root)
    } else {
        let mut a = make_allocator(flags);
        let byte_cost = program.len() as u64 * constants.cost_per_byte;
        let program = node_from_bytes_backrefs(&mut a, program)?;
        (a, byte_cost, program)
    };

    let mut cost_left = max_cost;
    subtract_cost(&mut cost_left, base_cost)?;

    if !interned_generator {
        check_generator_node(&a, program, flags)?;
    }

    let dialect = ChiaDialect::new(flags.to_clvm_flags());
    let (spend_list_wrapper, top_level_cost) = if interned_generator {
        // the generator field is the serialized spend list wrapper, in the
        // shape run_program() would produce for the classic path.
        // INTERNED_SPEND_LIST disables generator references.
        if block_refs.into_iter().next().is_some() {
            return Err(ValidationErr::Err(ErrorCode::TooManyGeneratorRefs));
        }
        (program, 0)
    } else {
        let args = setup_generator_args(&mut a, block_refs, flags)?;
        let Reduction(clvm_cost, spend_list_wrapper) =
            run_program(&mut a, &dialect, program, args, cost_left)?;
        subtract_cost(&mut cost_left, clvm_cost)?;
        (spend_list_wrapper, clvm_cost)
    };
    // Keep the generator and every spend's inputs alive while allowing each
    // puzzle's allocations (including ghost allocations) to be reclaimed.
    let checkpoint = flags
        .contains(ConsensusFlags::ISOLATE_PUZZLES)
        .then(|| a.checkpoint());
    let all_spends = first(&a, spend_list_wrapper)?;

    let mut ret = SpendBundleConditions::default();
    ret.execution_cost += top_level_cost;

    // at this point all_spends is a list of:
    // (parent-coin-id puzzle-reveal amount solution . extra)
    // where extra may be nil, or additional extension data

    let mut state = ParseState::default();
    let mut cache = TreeCache::default();

    // first iterate over all puzzle reveals to find duplicate nodes, to know
    // what to memoize during tree hash computations. This is managed by
    // TreeCache
    let mut iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        let [_, puzzle, _] = extract_n::<3>(&a, spend, ErrorCode::InvalidCondition)?;
        cache.visit_tree(&a, puzzle);
    }

    let mut spends_left: usize = if flags.contains(ConsensusFlags::LIMIT_SPENDS) {
        MAX_SPENDS_PER_BLOCK
    } else {
        usize::MAX
    };

    let mut iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        if spends_left == 0 {
            return Err(ValidationErr::Err(ErrorCode::TooManySpends));
        }
        spends_left -= 1;
        if let Some(checkpoint) = &checkpoint {
            a.restore_checkpoint(checkpoint);
        }
        // process the spend
        let [parent_id, puzzle, amount, solution, _spend_level_extra] =
            extract_n::<5>(&a, spend, ErrorCode::InvalidCondition)?;

        let atoms_before = a.atom_count();
        let pairs_before = a.pair_count();
        let Reduction(clvm_cost, conditions) =
            run_program(&mut a, &dialect, puzzle, solution, cost_left)?;

        subtract_cost(&mut cost_left, clvm_cost)?;
        ret.execution_cost += clvm_cost;
        let atom_count = (a.atom_count() - atoms_before) as u64;
        let pair_count = (a.pair_count() - pairs_before) as u64;

        let buf = tree_hash_cached(&a, puzzle, &mut cache);
        let puzzle_hash = a.new_atom(&buf)?;

        process_single_spend::<EmptyVisitor>(
            &a,
            &mut ret,
            &mut state,
            parent_id,
            puzzle_hash,
            amount,
            conditions,
            flags,
            &mut cost_left,
            clvm_cost,
            atom_count,
            pair_count,
            constants,
        )?;
    }
    if a.atom_len(iter) != 0 {
        return Err(ValidationErr::Err(ErrorCode::GeneratorRuntimeError));
    }

    validate_conditions(&a, &ret, &state, flags)?;
    validate_signature(&state, signature, flags, bls_cache)?;
    ret.validated_signature = !flags.contains(ConsensusFlags::DONT_VALIDATE_SIGNATURE);

    ret.cost = max_cost - cost_left;
    ret.add_allocator_stats(&a);
    Ok(ret)
}

// Returns the spend list wrapper of a trusted block generator: the spend
// list in an outer list whose rest is reserved for extension data. With
// INTERNED_SPEND_LIST, the generator is a serde_2026 blob holding the spend
// list wrapper directly; generator references are disabled and rejected.
// Otherwise the classic quoted generator is checked and executed. The CLVM
// cost is discarded; only consensus paths account for it.
pub(crate) fn spend_list_wrapper_for_trusted_block<
    GenBuf: AsRef<[u8]>,
    I: IntoIterator<Item = GenBuf>,
>(
    a: &mut Allocator,
    generator: &[u8],
    refs: I,
    flags: ConsensusFlags,
    max_cost: u64,
) -> Result<NodePtr, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    if flags.contains(ConsensusFlags::INTERNED_SPEND_LIST) {
        // the generator field is the serialized spend list wrapper, in the
        // shape run_program() would produce for the classic path.
        // INTERNED_SPEND_LIST disables generator references.
        if refs.into_iter().next().is_some() {
            return Err(ValidationErr::Err(ErrorCode::TooManyGeneratorRefs));
        }
        Ok(node_from_bytes_2026_trusted(a, generator)?)
    } else {
        check_generator_quote(generator, flags)?;
        let program = node_from_bytes_backrefs(a, generator)?;
        check_generator_node(a, program, flags)?;
        let args = setup_generator_args(a, refs, flags)?;
        let dialect = ChiaDialect::new(flags.to_clvm_flags());
        let Reduction(_clvm_cost, spend_list_wrapper) =
            run_program(a, &dialect, program, args, max_cost)
                .map_err(|_| ValidationErr::Err(ErrorCode::GeneratorRuntimeError))?;
        Ok(spend_list_wrapper)
    }
}

// this function is less capable of handling problematic generators as they are
// returning serialized puzzles, which may not be possible. They will simply ignore many of the bad cases.
pub fn get_coinspends_for_trusted_block<GenBuf: AsRef<[u8]>, I: IntoIterator<Item = GenBuf>>(
    constants: &ConsensusConstants,
    generator: &[u8],
    refs: I,
    flags: ConsensusFlags,
) -> Result<Vec<CoinSpend>, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    let mut a = make_allocator(flags);
    let mut output = Vec::<CoinSpend>::new();
    let spend_list_wrapper = spend_list_wrapper_for_trusted_block(
        &mut a,
        generator,
        refs,
        flags,
        constants.max_block_cost_clvm,
    )?;
    let all_spends = first(&a, spend_list_wrapper)?;
    let mut cache = TreeCache::default();
    let mut iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        let Ok([_, puzzle, _]) = extract_n::<3>(&a, spend, ErrorCode::InvalidCondition) else {
            continue;
        };
        cache.visit_tree(&a, puzzle);
    }
    iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        let Ok([parent_id, puzzle, amount, solution, _spend_level_extra]) =
            extract_n::<5>(&a, spend, ErrorCode::InvalidCondition)
        else {
            continue; // if we fail at this step then maybe the generator was malicious - try other spends
        };
        let puzhash = tree_hash_cached(&a, puzzle, &mut cache);
        let parent_id = BytesImpl::<32>::from_clvm(&a, parent_id)
            .map_err(|_| ValidationErr::Err(ErrorCode::InvalidParentId))?;
        let coin = Coin::new(
            parent_id,
            puzhash.into(),
            parse_amount(&a, amount, ErrorCode::InvalidCoinAmount)?,
        );
        // This may fail for malicious generators, where the puzzle reveal or
        // solution reuses CLVM subtrees such that a plain serialization becomes
        // very large. from_clvm() fails if the resulting buffer is greater than
        // 2 MB
        let puzzle_program = Program::from_clvm(&a, puzzle).unwrap_or_default();
        let solution_program = Program::from_clvm(&a, solution).unwrap_or_default();
        let coinspend = CoinSpend::new(coin, puzzle_program, solution_program);
        output.push(coinspend);
    }
    Ok(output)
}

/// Maximum number of conditions per spend before we start dropping conditions
/// to keep JSON and other serialized output bounded. Only AGG_SIG_* and
/// CREATE_COIN conditions are added after this limit is reached.
const MAX_CONDITIONS_PER_SPEND: usize = 1024;

/// Returns true for condition opcodes that are safe to include even after
/// exceeding the soft limit. These conditions have cost associated with them, so
/// are already restricted.
fn is_high_priority_condition(op: u32) -> bool {
    u16::try_from(op).is_ok()
        && matches!(
            op as u16,
            AGG_SIG_PARENT
                | AGG_SIG_PUZZLE
                | AGG_SIG_AMOUNT
                | AGG_SIG_PUZZLE_AMOUNT
                | AGG_SIG_PARENT_AMOUNT
                | AGG_SIG_PARENT_PUZZLE
                | AGG_SIG_UNSAFE
                | AGG_SIG_ME
                | CREATE_COIN
        )
}

// this function returns a list of tuples (coinspend, conditions)
// conditions are formatted as a vec of tuples of (condition_opcode, args)
// this function is less capable of handling problematic generators as they are
// returning serialized puzzles, which may not be possible. They will simply
// ignore many of the bad cases.
#[allow(clippy::type_complexity)]
pub fn get_coinspends_with_conditions_for_trusted_block<
    GenBuf: AsRef<[u8]>,
    I: IntoIterator<Item = GenBuf>,
>(
    constants: &ConsensusConstants,
    generator: &[u8],
    refs: I,
    flags: ConsensusFlags,
) -> Result<Vec<(CoinSpend, Vec<(u32, Vec<Vec<u8>>)>)>, ValidationErr>
where
    <I as IntoIterator>::IntoIter: DoubleEndedIterator,
{
    let mut a = make_allocator(flags);
    let mut output = Vec::<(CoinSpend, Vec<(u32, Vec<Vec<u8>>)>)>::new();
    let dialect = ChiaDialect::new(flags.to_clvm_flags());
    let spend_list_wrapper = spend_list_wrapper_for_trusted_block(
        &mut a,
        generator,
        refs,
        flags,
        constants.max_block_cost_clvm,
    )?;
    let all_spends = first(&a, spend_list_wrapper)?;
    let mut cache = TreeCache::default();
    let mut iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        let [_, puzzle, _] = extract_n::<3>(&a, spend, ErrorCode::InvalidCondition)?;
        cache.visit_tree(&a, puzzle);
    }
    iter = all_spends;
    while let Some((spend, rest)) = a.next(iter) {
        iter = rest;
        let mut cond_output = Vec::<(u32, Vec<Vec<u8>>)>::new();
        let Ok([parent_id, puzzle, amount, solution, _spend_level_extra]) =
            extract_n::<5>(&a, spend, ErrorCode::InvalidCondition)
        else {
            continue; // if we fail at this step then maybe the generator was malicious - try other spends
        };
        let puzhash = tree_hash_cached(&a, puzzle, &mut cache);
        let parent_id = BytesImpl::<32>::from_clvm(&a, parent_id)
            .map_err(|_| ValidationErr::Err(ErrorCode::InvalidParentId))?;
        let coin = Coin::new(
            parent_id,
            puzhash.into(),
            parse_amount(&a, amount, ErrorCode::InvalidCoinAmount)?,
        );
        let puzzle_program = Program::from_clvm(&a, puzzle).unwrap_or_default();
        let solution_program = Program::from_clvm(&a, solution).unwrap_or_default();

        let Reduction(_clvm_cost, res) = run_program(
            &mut a,
            &dialect,
            puzzle,
            solution,
            constants.max_block_cost_clvm,
        )
        .map_err(|_| ValidationErr::Err(ErrorCode::GeneratorRuntimeError))?;
        // conditions_list is the full returned output of puzzle ran with solution
        // ((51 0xcafef00d 100) (51 0x1234 200) ...)

        // condition is each grouped list
        // (51 0xcafef00d 100)
        let mut iter_two = res;
        'outer: while let Some((condition, rest_two)) = a.next(iter_two) {
            iter_two = rest_two;
            let mut iter_three = condition;
            let Some((condition_values, rest_three)) = a.next(iter_three) else {
                continue;
            };
            iter_three = rest_three;
            let Some(opcode) = a.small_number(condition_values) else {
                continue;
            };
            let mut bytes_vec = Vec::<Vec<u8>>::new();
            'inner: while let Some((condition_values, rest_three)) = a.next(iter_three) {
                iter_three = rest_three;
                if bytes_vec.len() < 6 {
                    if let SExp::Atom = a.sexp(condition_values) {
                        // a reasonable max length of an atom is 1,024 bytes
                        if a.atom_len(condition_values) >= 1024 {
                            // skip this condition
                            continue 'outer;
                        }
                        let bytes = a.atom(condition_values).to_vec();
                        bytes_vec.push(bytes);
                    }
                } else {
                    break 'inner; // we only care about the first 5 condition arguments
                }
            }

            // When over the per-spend limit, drop low-priority conditions first (REMARK,
            // announcements, SOFTFORK, SEND_MESSAGE, RECEIVE_MESSAGE) to keep output bounded.
            if cond_output.len() >= MAX_CONDITIONS_PER_SPEND && !is_high_priority_condition(opcode)
            {
                continue 'outer;
            }
            cond_output.push((opcode, bytes_vec));
        }
        output.push((
            CoinSpend::new(coin, puzzle_program, solution_program),
            cond_output,
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conditions::MAX_SPENDS_PER_BLOCK;
    use crate::consensus_constants::TEST_CONSTANTS;
    use crate::opcodes::{CREATE_COIN, CREATE_COIN_COST, NEW_CREATE_COIN_COST, SPEND_COST};
    use crate::solution_generator::solution_generator;
    use chia_protocol::Bytes32;
    use clvm_traits::ToClvm;
    use clvm_utils::tree_hash_atom;
    use clvmr::serde::{SERDE_2026_MAGIC_PREFIX, node_to_bytes};
    use rstest::rstest;

    const IDENTITY_PUZZLE: &[u8] = &[1];

    fn make_generator(num_spends: usize) -> Vec<u8> {
        let puzzle_hash = tree_hash_atom(&[1]).to_bytes();
        let empty_solution: &[u8] = &[0x80]; // serialized nil

        let spends = (0..num_spends).map(|i| {
            let mut parent = [0u8; 32];
            parent[0..4].copy_from_slice(&(i as u32).to_be_bytes());
            (
                Coin::new(parent.into(), puzzle_hash.into(), 0),
                IDENTITY_PUZZLE,
                empty_solution,
            )
        });

        solution_generator(spends).expect("solution_generator")
    }

    fn make_generator_with_create_coins(num_spends: usize, coins_per_spend: usize) -> Vec<u8> {
        let puzzle_hash = Bytes32::from(tree_hash_atom(&[1]).to_bytes());

        let mut a = Allocator::new();
        let mut conds = a.nil();
        for i in 0..coins_per_spend {
            let cond = (CREATE_COIN, (puzzle_hash, (i as u64, 0)))
                .to_clvm(&mut a)
                .unwrap();
            conds = a.new_pair(cond, conds).unwrap();
        }
        let solution_bytes = node_to_bytes(&a, conds).unwrap();

        let total_amount: u64 = (0..coins_per_spend as u64).sum();
        let spends = (0..num_spends).map(|i| {
            let mut parent = [0u8; 32];
            parent[0..4].copy_from_slice(&(i as u32).to_be_bytes());
            (
                Coin::new(parent.into(), puzzle_hash, total_amount),
                IDENTITY_PUZZLE,
                solution_bytes.as_slice(),
            )
        });

        solution_generator(spends).expect("solution_generator")
    }

    // Build a puzzle that allocates both its output hash and hint at runtime.
    // Repeated spends share the same puzzle in back-reference/interned encodings.
    fn allocating_generator(num_spends: usize, interned: bool) -> Vec<u8> {
        use crate::solution_generator::{solution_generator_2026, solution_generator_backrefs};

        fn call(a: &mut Allocator, op: u32, args: &[NodePtr]) -> NodePtr {
            let mut list = vec![a.new_small_number(op).unwrap()];
            list.extend_from_slice(args);
            list.to_clvm(a).unwrap()
        }
        fn sha256(a: &mut Allocator, data: &[u8]) -> NodePtr {
            let data = a.new_atom(data).unwrap();
            let quoted = a.new_pair(a.one(), data).unwrap();
            call(a, 11, &[quoted])
        }

        let mut a = Allocator::new();
        let nil = a.new_pair(a.one(), a.nil()).unwrap();
        let ph = sha256(&mut a, b"output puzzle hash");
        let hint = sha256(&mut a, b"output hint");
        let hint_list = call(&mut a, 4, &[hint, nil]);
        let op = a.new_small_number(u32::from(CREATE_COIN)).unwrap();
        let quoted_op = a.new_pair(a.one(), op).unwrap();
        let mut condition = nil;
        for arg in [hint_list, nil, ph, quoted_op] {
            condition = call(&mut a, 4, &[arg, condition]);
        }
        let puzzle = call(&mut a, 4, &[condition, nil]);
        let puzzle_hash = clvm_utils::tree_hash(&a, puzzle);
        let puzzle = node_to_bytes(&a, puzzle).unwrap();
        let spends = (0..num_spends).map(|i| {
            let mut parent = [0; 32];
            parent[..4].copy_from_slice(&u32::try_from(i).unwrap().to_be_bytes());
            (
                Coin::new(parent.into(), puzzle_hash.into(), 0),
                puzzle.as_slice(),
                &[0x80][..],
            )
        });
        if interned {
            solution_generator_2026(spends).unwrap()
        } else {
            solution_generator_backrefs(spends).unwrap()
        }
    }

    #[rstest]
    fn test_isolate_puzzles(
        #[values(false, true)] interned: bool,
        #[values(1, 3)] num_spends: usize,
    ) {
        use crate::owned_conditions::OwnedSpendBundleConditions;
        use chia_sha2::Sha256;

        let program = allocating_generator(num_spends, interned);
        let mut flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::LIMIT_HEAP;
        if interned {
            flags |= ConsensusFlags::INTERNED_SPEND_LIST;
        }
        let run = |flags| {
            run_block_generator2::<&[u8], _>(
                &program,
                [],
                11_000_000_000,
                flags,
                &Signature::default(),
                None,
                &TEST_CONSTANTS,
            )
            .unwrap()
        };
        let shared = run(flags);
        let isolated = run(flags | ConsensusFlags::ISOLATE_PUZZLES);
        assert_eq!(shared.cost, isolated.cost);
        assert_eq!(shared.execution_cost, isolated.execution_cost);
        assert_eq!(shared.condition_cost, isolated.condition_cost);
        if num_spends > 1 {
            // Physical and logical allocations from earlier puzzles are gone;
            // transparent restores would keep charging ghost allocations.
            assert!(isolated.heap_size < shared.heap_size);
            assert!(isolated.allocated_pairs < shared.allocated_pairs);
            assert!(isolated.num_atoms < shared.num_atoms);
            assert!(isolated.num_pairs < shared.num_pairs);
            assert!(isolated.peak_atoms < shared.peak_atoms);
            assert!(isolated.peak_pairs < shared.peak_pairs);
        } else {
            assert_eq!(shared.heap_size, isolated.heap_size);
            assert_eq!(shared.peak_atoms, isolated.peak_atoms);
            assert_eq!(shared.peak_pairs, isolated.peak_pairs);
        }
        let shared = OwnedSpendBundleConditions::from(shared);
        let isolated = OwnedSpendBundleConditions::from(isolated);
        assert_eq!(shared.spends, isolated.spends);
        assert_eq!(isolated.spends.len(), num_spends);
        let mut hash = Sha256::new();
        hash.update(b"output puzzle hash");
        let expected_ph: Bytes32 = hash.finalize().into();
        let mut hash = Sha256::new();
        hash.update(b"output hint");
        let expected_hint = hash.finalize().to_vec();
        for spend in isolated.spends {
            assert_eq!(spend.create_coin.len(), 1);
            let (ph, amount, hint) = &spend.create_coin[0];
            assert_eq!(*ph, expected_ph);
            assert_eq!(*amount, 0);
            assert_eq!(hint.as_ref().unwrap().as_slice(), expected_hint);
        }
    }

    #[test]
    fn test_isolate_puzzles_leaves_legacy_generator_unchanged() {
        use crate::owned_conditions::OwnedSpendBundleConditions;

        let program = allocating_generator(3, false);
        let flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::LIMIT_HEAP;
        let run = |flags| {
            OwnedSpendBundleConditions::from(
                run_block_generator::<&[u8], _>(
                    &program,
                    [],
                    11_000_000_000,
                    flags,
                    &Signature::default(),
                    None,
                    &TEST_CONSTANTS,
                )
                .unwrap(),
            )
        };
        assert_eq!(run(flags), run(flags | ConsensusFlags::ISOLATE_PUZZLES));
    }

    #[rstest]
    #[case(MAX_SPENDS_PER_BLOCK, ConsensusFlags::LIMIT_SPENDS, None)]
    #[case(MAX_SPENDS_PER_BLOCK + 1, ConsensusFlags::LIMIT_SPENDS, Some(ErrorCode::TooManySpends))]
    #[case(MAX_SPENDS_PER_BLOCK + 1, ConsensusFlags::empty(), None)]
    fn test_limit_spends_run_block_generator2(
        #[case] num_spends: usize,
        #[case] extra_flags: ConsensusFlags,
        #[case] expected_err: Option<ErrorCode>,
    ) {
        let program = make_generator(num_spends);
        let flags = extra_flags | ConsensusFlags::DONT_VALIDATE_SIGNATURE;
        let blocks: &[&[u8]] = &[];
        let result = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            flags,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        match (expected_err, result) {
            (Some(err), Err(e)) => {
                assert_eq!(e.error_code(), err);
            }
            (None, Ok(conds)) => {
                assert_eq!(conds.spends.len(), num_spends);
            }
            _ => {
                panic!("mismatch");
            }
        }
    }

    #[rstest]
    #[case(1, 1)]
    #[case(3, 1)]
    #[case(1, 3)]
    #[case(5, 5)]
    fn test_cost_conditions_with_create_coin(
        #[case] num_spends: usize,
        #[case] coins_per_spend: usize,
    ) {
        let program = make_generator_with_create_coins(num_spends, coins_per_spend);
        let blocks: &[&[u8]] = &[];
        let num_coins = (num_spends * coins_per_spend) as u64;

        let without = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            ConsensusFlags::DONT_VALIDATE_SIGNATURE,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        )
        .expect("without COST_CONDITIONS");

        let with = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::COST_CONDITIONS,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        )
        .expect("with COST_CONDITIONS");

        assert_eq!(without.spends.len(), num_spends);
        assert_eq!(with.spends.len(), num_spends);

        assert_eq!(without.condition_cost, CREATE_COIN_COST * num_coins);
        assert_eq!(
            with.condition_cost,
            SPEND_COST * num_spends as u64 + NEW_CREATE_COIN_COST * num_coins
        );

        assert_eq!(without.execution_cost, with.execution_cost);
    }

    #[test]
    fn test_check_generator_quote_interned_defers_to_parse_and_node_checks() {
        // with INTERNED_SPEND_LIST set, there is nothing to check at the byte
        // level: encoding is enforced by node_from_bytes_2026 at parse time
        // and the quote shape by check_generator_node() after decode
        let flags = ConsensusFlags::SIMPLE_GENERATOR | ConsensusFlags::INTERNED_SPEND_LIST;
        assert!(check_generator_quote(&SERDE_2026_MAGIC_PREFIX, flags).is_ok());
        assert!(check_generator_quote(&[0xff, 0x01, 0x80], flags).is_ok());
        assert!(check_generator_quote(&[0x80], flags).is_ok());
    }

    #[test]
    fn test_serde_2026_blob_rejected_without_interned_flag() {
        // Without INTERNED_SPEND_LIST, a serde_2026-prefixed blob must fail the
        // same way as on deployed nodes: the magic prefix starts with 0xfd,
        // which is an invalid header byte in classic CLVM serialization, so
        // node_from_bytes_backrefs() fails and maps to GeneratorRuntimeError.
        let mut blob = SERDE_2026_MAGIC_PREFIX.to_vec();
        blob.push(0x80);
        let blocks: &[&[u8]] = &[];

        // Pre-fork (no flags at all)
        let result = run_block_generator2(
            &blob,
            blocks,
            u64::MAX,
            ConsensusFlags::DONT_VALIDATE_SIGNATURE,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        assert_eq!(
            result.unwrap_err().error_code(),
            ErrorCode::GeneratorRuntimeError,
        );

        // SIMPLE_GENERATOR active but INTERNED_SPEND_LIST not yet: the blob
        // fails the quote check first (it doesn't start with [0xff, 0x01]),
        // exactly as on deployed nodes.
        let result = run_block_generator2(
            &blob,
            blocks,
            u64::MAX,
            ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::SIMPLE_GENERATOR,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        assert_eq!(
            result.unwrap_err().error_code(),
            ErrorCode::ComplexGeneratorReceived,
        );
    }

    #[test]
    fn test_check_generator_node_enforced_with_interned_flag() {
        // The node-level check is the quote enforcement point for serde_2026
        // blobs (whose byte encoding can't be checked for the quote shape),
        // so it must NOT be bypassed when INTERNED_SPEND_LIST is set.
        let flags = ConsensusFlags::SIMPLE_GENERATOR | ConsensusFlags::INTERNED_SPEND_LIST;
        let mut a = Allocator::new();
        let atom = a.new_atom(&[42]).unwrap();
        assert_eq!(
            check_generator_node(&a, atom, flags)
                .unwrap_err()
                .error_code(),
            ErrorCode::ComplexGeneratorReceived,
        );
        let one = a.new_atom(&[1]).unwrap();
        let nil = a.nil();
        let pair = a.new_pair(one, nil).unwrap();
        assert!(check_generator_node(&a, pair, flags).is_ok());
    }

    #[test]
    fn test_check_generator_node_enforced_with_interned_flag_alone() {
        // Quote enforcement must not depend on SIMPLE_GENERATOR also being
        // set: on deployed nodes it always is by the time INTERNED_SPEND_LIST
        // is (hard_fork2_height >= soft_fork9_height), but callers can pass
        // flags directly (tests, wheel bindings) without that coupling.
        let flags = ConsensusFlags::INTERNED_SPEND_LIST;
        let mut a = Allocator::new();
        let atom = a.new_atom(&[42]).unwrap();
        assert_eq!(
            check_generator_node(&a, atom, flags)
                .unwrap_err()
                .error_code(),
            ErrorCode::ComplexGeneratorReceived,
        );
        let one = a.new_atom(&[1]).unwrap();
        let nil = a.nil();
        let pair = a.new_pair(one, nil).unwrap();
        assert!(check_generator_node(&a, pair, flags).is_ok());
    }

    #[test]
    fn test_serde_2026_quote_enforcement_end_to_end() {
        use crate::solution_generator::solution_generator_2026;
        use clvmr::serde::serialize_2026;

        let flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE
            | ConsensusFlags::SIMPLE_GENERATOR
            | ConsensusFlags::INTERNED_SPEND_LIST;
        let blocks: &[&[u8]] = &[];

        // a quoted spend list in serde_2026 encoding is accepted
        let puzzle_hash = tree_hash_atom(&[1]).to_bytes();
        let empty_solution: &[u8] = &[0x80];
        let spends = [(
            Coin::new([0u8; 32].into(), puzzle_hash.into(), 0),
            IDENTITY_PUZZLE,
            empty_solution,
        )];
        let program = solution_generator_2026(spends).expect("solution_generator_2026");
        assert!(program.starts_with(&SERDE_2026_MAGIC_PREFIX));
        let conds = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            flags,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        )
        .expect("run_block_generator2");
        assert_eq!(conds.spends.len(), 1);

        // a non-quoted serde_2026 blob that isn't a valid spend list is
        // rejected when parsing the spend list
        let mut a = Allocator::new();
        let atom = a.new_atom(&[42]).unwrap();
        let blob = serialize_2026(&a, atom, 0).expect("serialize_2026");
        assert!(blob.starts_with(&SERDE_2026_MAGIC_PREFIX));
        let result = run_block_generator2(
            &blob,
            blocks,
            u64::MAX,
            flags,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        assert_eq!(
            result.unwrap_err().error_code(),
            ErrorCode::InvalidCondition,
        );
    }

    #[test]
    fn test_trusted_block_interned_spend_list_parity() {
        use crate::solution_generator::solution_generator_2026;

        let base_flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::SIMPLE_GENERATOR;
        let interned_flags = base_flags | ConsensusFlags::INTERNED_SPEND_LIST;
        let blocks: &[&[u8]] = &[];

        let puzzle_hash = tree_hash_atom(&[1]).to_bytes();
        let empty_solution: &[u8] = &[0x80];
        let spends = [(
            Coin::new([0u8; 32].into(), puzzle_hash.into(), 0),
            IDENTITY_PUZZLE,
            empty_solution,
        )];
        let classic = solution_generator(spends).expect("solution_generator");
        let interned = solution_generator_2026(spends).expect("solution_generator_2026");

        let expected =
            get_coinspends_for_trusted_block(&TEST_CONSTANTS, &classic, blocks, base_flags)
                .expect("classic get_coinspends_for_trusted_block");
        let actual =
            get_coinspends_for_trusted_block(&TEST_CONSTANTS, &interned, blocks, interned_flags)
                .expect("interned get_coinspends_for_trusted_block");
        assert_eq!(actual.len(), 1);
        assert_eq!(expected, actual);

        let expected = get_coinspends_with_conditions_for_trusted_block(
            &TEST_CONSTANTS,
            &classic,
            blocks,
            base_flags,
        )
        .expect("classic get_coinspends_with_conditions_for_trusted_block");
        let actual = get_coinspends_with_conditions_for_trusted_block(
            &TEST_CONSTANTS,
            &interned,
            blocks,
            interned_flags,
        )
        .expect("interned get_coinspends_with_conditions_for_trusted_block");
        assert_eq!(actual.len(), 1);
        assert_eq!(expected, actual);
    }

    #[test]
    fn test_additions_and_removals_interned_parity() {
        use crate::additions_and_removals::additions_and_removals;
        use crate::solution_generator::solution_generator_2026;

        let base_flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::SIMPLE_GENERATOR;
        let interned_flags = base_flags | ConsensusFlags::INTERNED_SPEND_LIST;
        let blocks: &[&[u8]] = &[];

        // a spend whose identity puzzle emits CREATE_COIN with a hint, so the
        // additions path (not just removals) is exercised
        let puzzle_hash = Bytes32::from(tree_hash_atom(&[1]).to_bytes());
        let mut a = Allocator::new();
        let hint = a.new_atom(b"hint").unwrap();
        // the memos list's first element must itself be a list wrapping the
        // hint atom — (51 ph amount ((hint))) — a bare atom memo is ignored
        let cond = (CREATE_COIN, (puzzle_hash, (100u64, ((hint, 0), 0))))
            .to_clvm(&mut a)
            .unwrap();
        let conds = a.new_pair(cond, a.nil()).unwrap();
        let solution_bytes = node_to_bytes(&a, conds).unwrap();

        let coin = Coin::new([0u8; 32].into(), puzzle_hash, 100);
        let spends = [(coin, IDENTITY_PUZZLE, solution_bytes.as_slice())];
        let classic = solution_generator(spends).expect("solution_generator");
        let interned = solution_generator_2026(spends).expect("solution_generator_2026");

        let expected = additions_and_removals(&classic, blocks, base_flags, &TEST_CONSTANTS)
            .expect("classic additions_and_removals");
        let actual = additions_and_removals(&interned, blocks, interned_flags, &TEST_CONSTANTS)
            .expect("interned additions_and_removals");
        assert_eq!(expected, actual);

        // the parity assert above is only meaningful if this case actually
        // produced an addition carrying the hint
        let (additions, removals) = &actual;
        assert_eq!(removals.len(), 1);
        assert_eq!(removals[0].0, coin.coin_id());
        assert_eq!(additions.len(), 1);
        let (addition, addition_hint) = &additions[0];
        assert_eq!(addition.parent_coin_info, coin.coin_id());
        assert_eq!(addition.puzzle_hash, puzzle_hash);
        assert_eq!(addition.amount, 100);
        assert_eq!(
            addition_hint.as_ref().map(AsRef::as_ref),
            Some(&b"hint"[..])
        );
    }

    #[test]
    fn test_interned_spend_list_rejects_block_refs() {
        use crate::additions_and_removals::additions_and_removals;
        use crate::solution_generator::solution_generator_2026;

        let interned_flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE
            | ConsensusFlags::SIMPLE_GENERATOR
            | ConsensusFlags::INTERNED_SPEND_LIST;
        let refs: &[&[u8]] = &[&[1]];

        let puzzle_hash = tree_hash_atom(&[1]).to_bytes();
        let empty_solution: &[u8] = &[0x80];
        let spends = [(
            Coin::new([0u8; 32].into(), puzzle_hash.into(), 0),
            IDENTITY_PUZZLE,
            empty_solution,
        )];
        let program = solution_generator_2026(spends).expect("solution_generator_2026");

        // INTERNED_SPEND_LIST disables generator references, with or without
        // SIMPLE_GENERATOR
        for flags in [
            interned_flags,
            ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::INTERNED_SPEND_LIST,
        ] {
            let result = run_block_generator2(
                &program,
                refs,
                u64::MAX,
                flags,
                &Signature::default(),
                None,
                &TEST_CONSTANTS,
            );
            assert_eq!(
                result.unwrap_err().error_code(),
                ErrorCode::TooManyGeneratorRefs
            );

            let result = get_coinspends_for_trusted_block(&TEST_CONSTANTS, &program, refs, flags);
            assert_eq!(
                result.unwrap_err().error_code(),
                ErrorCode::TooManyGeneratorRefs
            );

            let result = get_coinspends_with_conditions_for_trusted_block(
                &TEST_CONSTANTS,
                &program,
                refs,
                flags,
            );
            assert_eq!(
                result.unwrap_err().error_code(),
                ErrorCode::TooManyGeneratorRefs
            );

            let result = additions_and_removals(&program, refs, flags, &TEST_CONSTANTS);
            assert_eq!(
                result.unwrap_err().error_code(),
                ErrorCode::TooManyGeneratorRefs
            );
        }
    }

    #[test]
    fn test_old_serialization_rejected_with_interned_flag() {
        // with INTERNED_SPEND_LIST active, an otherwise-valid generator in the
        // old (classic/backrefs) serialization is a consensus failure
        let program = make_generator(1);
        assert!(program.starts_with(&[0xff, 0x01]));
        let blocks: &[&[u8]] = &[];

        let flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::SIMPLE_GENERATOR;
        let result = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            flags,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        assert!(result.is_ok(), "sanity: valid without INTERNED_SPEND_LIST");

        let flags = flags | ConsensusFlags::INTERNED_SPEND_LIST;
        let result = run_block_generator2(
            &program,
            blocks,
            u64::MAX,
            flags,
            &Signature::default(),
            None,
            &TEST_CONSTANTS,
        );
        assert_eq!(
            result.unwrap_err(),
            ValidationErr::Eval(clvmr::error::EvalErr::SerializationError),
        );
    }

    /// One spend whose solution is a list of `len` distinct pairs of shared
    /// `(atom_i . nil)` pairs.
    fn shared_pairs_generator(num_base: usize, len: usize) -> Vec<u8> {
        use crate::solution_generator::solution_generator_2026;
        let mut a = Allocator::new();
        let nil = a.nil();
        let base: Vec<NodePtr> = (0..num_base)
            .map(|i| {
                let atom = a.new_atom(&(i as u16).to_be_bytes()).unwrap();
                a.new_pair(atom, nil).unwrap()
            })
            .collect();
        let mut list = nil;
        for k in 0..len {
            let item = a
                .new_pair(base[k % num_base], base[(k / num_base + k) % num_base])
                .unwrap();
            list = a.new_pair(item, list).unwrap();
        }
        let solution = node_to_bytes(&a, list).unwrap();
        let puzzle: &[u8] = &[0xff, 0x01, 0x80]; // (q): no conditions
        let coin = Coin::new([0u8; 32].into(), [1u8; 32].into(), 1);
        solution_generator_2026([(coin, puzzle, solution.as_slice())]).unwrap()
    }

    #[rstest]
    #[case(9000, 60_000)]
    #[case(20_000, 100_000)]
    fn test_interned_generator_valid_at_declared_cost(#[case] num_base: usize, #[case] len: usize) {
        // Consensus validates a block at its declared cost, so the size cap
        // derived from that cost must admit the level-0 encoding of every
        // tree that fits it.
        let blob = shared_pairs_generator(num_base, len);
        let flags = ConsensusFlags::DONT_VALIDATE_SIGNATURE | ConsensusFlags::INTERNED_SPEND_LIST;
        let blocks: &[&[u8]] = &[];
        let run = |max_cost| {
            run_block_generator2(
                &blob,
                blocks,
                max_cost,
                flags,
                &Signature::default(),
                None,
                &TEST_CONSTANTS,
            )
        };
        let cost = run(TEST_CONSTANTS.max_block_cost_clvm)
            .expect("valid at max block cost")
            .cost;
        assert!(blob.len() > (cost / TEST_CONSTANTS.cost_per_byte) as usize + 11);
        let declared = run(cost).expect("valid at its own declared cost");
        assert_eq!(declared.cost, cost);
        // one unit less is a cost failure, not a size failure
        assert_eq!(
            run(cost - 1).unwrap_err().error_code(),
            ErrorCode::CostExceeded
        );
    }
}
