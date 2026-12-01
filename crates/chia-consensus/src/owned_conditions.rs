use crate::conditions::ELIGIBLE_FOR_DEDUP;
use chia_bls::PublicKey;
use chia_protocol::{Bytes, Bytes32};
use chia_streamable_macro::Streamable;
use clvmr::{Allocator, NodePtr};

use super::conditions::{SpendBundleConditions, SpendConditions};

#[cfg(feature = "py-bindings")]
use chia_py_streamable_macro::{PyJsonDict, PyStreamable};

#[cfg(feature = "py-bindings")]
use pyo3::exceptions::PyNotImplementedError;
#[cfg(feature = "py-bindings")]
use pyo3::prelude::*;
#[cfg(feature = "py-bindings")]
use pyo3::types::PyType;

#[derive(Streamable, Hash, Debug, Clone, Eq, PartialEq, Default)]
#[cfg_attr(
    feature = "py-bindings",
    pyo3::pyclass(name = "SpendConditions", from_py_object),
    derive(PyJsonDict, PyStreamable, chia_py_streamable_macro::PyGetters)
)]
pub struct OwnedSpendConditions {
    pub coin_id: Bytes32,
    pub parent_id: Bytes32,
    pub puzzle_hash: Bytes32,
    pub coin_amount: u64,
    pub height_relative: Option<u32>,
    pub seconds_relative: Option<u64>,
    pub before_height_relative: Option<u32>,
    pub before_seconds_relative: Option<u64>,
    pub birth_height: Option<u32>,
    pub birth_seconds: Option<u64>,
    pub create_coin: Vec<(Bytes32, u64, Option<Bytes>)>,
    pub agg_sig_me: Vec<(PublicKey, Bytes)>,
    pub agg_sig_parent: Vec<(PublicKey, Bytes)>,
    pub agg_sig_puzzle: Vec<(PublicKey, Bytes)>,
    pub agg_sig_amount: Vec<(PublicKey, Bytes)>,
    pub agg_sig_puzzle_amount: Vec<(PublicKey, Bytes)>,
    pub agg_sig_parent_amount: Vec<(PublicKey, Bytes)>,
    pub agg_sig_parent_puzzle: Vec<(PublicKey, Bytes)>,
    pub flags: u32,
    /// per-spend execution and condition cost
    pub execution_cost: u64,
    pub condition_cost: u64,
    /// the number of atoms and pairs allocated by running this puzzle
    pub atom_count: u64,
    pub pair_count: u64,
    pub fingerprint: Bytes,
}

#[derive(Streamable, Hash, Debug, Clone, Eq, PartialEq, Default)]
#[cfg_attr(
    feature = "py-bindings",
    pyo3::pyclass(name = "SpendBundleConditions", from_py_object),
    derive(PyJsonDict, PyStreamable, chia_py_streamable_macro::PyGetters)
)]
pub struct OwnedSpendBundleConditions {
    pub spends: Vec<OwnedSpendConditions>,
    pub reserve_fee: u64,
    /// the highest height/time conditions (i.e. most strict)
    pub height_absolute: u32,
    pub seconds_absolute: u64,
    /// when set, this is the lowest (i.e. most restrictive) of all
    /// ASSERT_BEFORE_HEIGHT_ABSOLUTE conditions
    pub before_height_absolute: Option<u32>,
    /// ASSERT_BEFORE_SECONDS_ABSOLUTE conditions
    pub before_seconds_absolute: Option<u64>,
    /// Unsafe Agg Sig conditions (i.e. not tied to the spend generating it)
    pub agg_sig_unsafe: Vec<(PublicKey, Bytes)>,
    pub cost: u64,
    /// the sum of all values of all spent coins
    pub removal_amount: u128,
    /// the sum of all amounts of CREATE_COIN conditions
    pub addition_amount: u128,
    /// set if the aggregate signature of the block/spend bundle was
    /// successfully validated
    pub validated_signature: bool,
    pub execution_cost: u64,
    pub condition_cost: u64,
    /// the number of atoms and pairs allocated by the spend bundle
    pub num_atoms: u32,
    pub num_pairs: u32,
    pub heap_size: u32,
    /// Peak atom and pair counts, including ghost allocations, while validating
    /// the spend bundle. These are not reset when allocations are reclaimed.
    pub peak_atoms: u32,
    pub peak_pairs: u32,
}

impl OwnedSpendConditions {
    pub fn from(a: &Allocator, spend: SpendConditions) -> Self {
        let mut create_coin =
            Vec::<(Bytes32, u64, Option<Bytes>)>::with_capacity(spend.create_coin.len());
        for c in spend.create_coin {
            create_coin.push((
                c.puzzle_hash,
                c.amount,
                if c.hint == a.nil() {
                    None
                } else {
                    Some(a.atom(c.hint).as_ref().into())
                },
            ));
        }

        let fingerprint = if (spend.flags & ELIGIBLE_FOR_DEDUP) != 0 {
            Bytes::from(spend.fingerprint.to_vec())
        } else {
            Bytes::default()
        };

        Self {
            coin_id: *spend.coin_id,
            parent_id: a
                .atom(spend.parent_id)
                .as_ref()
                .try_into()
                .expect("OwnedSpend internal error (parent_id)"),
            puzzle_hash: a
                .atom(spend.puzzle_hash)
                .as_ref()
                .try_into()
                .expect("OwnedSpend internal error (puzzle_hash)"),
            coin_amount: spend.coin_amount,
            height_relative: spend.height_relative,
            seconds_relative: spend.seconds_relative,
            before_height_relative: spend.before_height_relative,
            before_seconds_relative: spend.before_seconds_relative,
            birth_height: spend.birth_height,
            birth_seconds: spend.birth_seconds,
            create_coin,
            agg_sig_me: convert_agg_sigs(a, &spend.agg_sig_me),
            agg_sig_parent: convert_agg_sigs(a, &spend.agg_sig_parent),
            agg_sig_puzzle: convert_agg_sigs(a, &spend.agg_sig_puzzle),
            agg_sig_amount: convert_agg_sigs(a, &spend.agg_sig_amount),
            agg_sig_puzzle_amount: convert_agg_sigs(a, &spend.agg_sig_puzzle_amount),
            agg_sig_parent_amount: convert_agg_sigs(a, &spend.agg_sig_parent_amount),
            agg_sig_parent_puzzle: convert_agg_sigs(a, &spend.agg_sig_parent_puzzle),
            flags: spend.flags,
            execution_cost: spend.execution_cost,
            condition_cost: spend.condition_cost,
            atom_count: spend.atom_count,
            pair_count: spend.pair_count,
            fingerprint,
        }
    }
}

impl OwnedSpendBundleConditions {
    pub fn from(a: &Allocator, sb: SpendBundleConditions) -> Self {
        let mut spends = Vec::<OwnedSpendConditions>::new();
        for s in sb.spends {
            spends.push(OwnedSpendConditions::from(a, s));
        }

        let mut agg_sigs = Vec::<(PublicKey, Bytes)>::with_capacity(sb.agg_sig_unsafe.len());
        for (pk, msg) in sb.agg_sig_unsafe {
            agg_sigs.push((pk, a.atom(msg).as_ref().into()));
        }

        Self {
            spends,
            reserve_fee: sb.reserve_fee,
            height_absolute: sb.height_absolute,
            seconds_absolute: sb.seconds_absolute,
            before_height_absolute: sb.before_height_absolute,
            before_seconds_absolute: sb.before_seconds_absolute,
            agg_sig_unsafe: agg_sigs,
            cost: sb.cost,
            removal_amount: sb.removal_amount,
            addition_amount: sb.addition_amount,
            validated_signature: sb.validated_signature,
            execution_cost: sb.execution_cost,
            condition_cost: sb.condition_cost,
            num_atoms: a.atom_count() as u32,
            num_pairs: a.pair_count() as u32,
            heap_size: a.allocated_heap_size() as u32,
            peak_atoms: sb.peak_atoms,
            peak_pairs: sb.peak_pairs,
        }
    }
}

fn convert_agg_sigs(a: &Allocator, agg_sigs: &[(PublicKey, NodePtr)]) -> Vec<(PublicKey, Bytes)> {
    let mut ret = Vec::<(PublicKey, Bytes)>::new();
    for (pk, msg) in agg_sigs {
        ret.push((*pk, a.atom(*msg).as_ref().into()));
    }
    ret
}

#[cfg(feature = "py-bindings")]
#[pymethods]
impl OwnedSpendConditions {
    #[classmethod]
    #[pyo3(name = "from_parent")]
    pub fn from_parent(_cls: &Bound<'_, PyType>, _instance: &Self) -> PyResult<Py<PyAny>> {
        Err(PyNotImplementedError::new_err(
            "OwnedSpendConditions does not support from_parent().",
        ))
    }
}

#[cfg(feature = "py-bindings")]
#[pymethods]
impl OwnedSpendBundleConditions {
    #[classmethod]
    #[pyo3(name = "from_parent")]
    pub fn from_parent(_cls: &Bound<'_, PyType>, _instance: &Self) -> PyResult<Py<PyAny>> {
        Err(PyNotImplementedError::new_err(
            "OwnedSpendBundleConditions does not support from_parent().",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;

    #[rstest]
    #[case::ordinary_reuse(false, false, (3, 1, 16), (4, 2))]
    #[case::transparent_reuse(true, false, (5, 3, 16), (5, 3))]
    #[case::ordinary_growth(false, true, (4, 1, 40), (4, 2))]
    #[case::transparent_growth(true, true, (6, 3, 40), (6, 3))]
    fn test_peak_allocations_survive_restore(
        #[case] transparent: bool,
        #[case] grow_again: bool,
        #[case] counts: (u32, u32, u32),
        #[case] peaks: (u32, u32),
    ) {
        let mut a = Allocator::new();
        let checkpoint = a.checkpoint();
        let transparent_checkpoint = a.transparent_checkpoint();

        // Peak counters include small atoms and the initial nil and one atoms.
        a.new_small_number(42).unwrap();
        let atom = a.new_atom(&[0xff; 32]).unwrap();
        a.new_pair(atom, a.nil()).unwrap();
        a.new_pair(atom, atom).unwrap();

        if transparent {
            a.restore_transparent_checkpoint(&transparent_checkpoint);
        } else {
            a.restore_checkpoint(&checkpoint);
        }
        assert_eq!(a.allocated_atom_count(), 0);
        assert_eq!(a.allocated_pair_count(), 0);
        assert_eq!(a.allocated_heap_size(), 0);

        // Reusing freed storage preserves peaks and existing ghost accounting.
        let atom = a.new_atom(&[0xff; 16]).unwrap();
        a.new_pair(atom, a.nil()).unwrap();
        // Later allocations can raise the atom peak while the pair peak stays fixed.
        if grow_again {
            a.new_atom(&[0xff; 24]).unwrap();
        }
        let conditions = OwnedSpendBundleConditions::from(
            &a,
            SpendBundleConditions {
                peak_atoms: a.peak_atom_count() as u32,
                peak_pairs: a.peak_pair_count() as u32,
                ..Default::default()
            },
        );
        assert_eq!(
            (
                conditions.num_atoms,
                conditions.num_pairs,
                conditions.heap_size
            ),
            counts
        );
        assert_eq!((conditions.peak_atoms, conditions.peak_pairs), peaks);
    }

    #[test]
    fn test_conversion_preserves_recorded_peaks() {
        let mut a = Allocator::new();
        let sb = SpendBundleConditions {
            peak_atoms: a.peak_atom_count() as u32,
            peak_pairs: a.peak_pair_count() as u32,
            ..Default::default()
        };
        // Allocations made after validation must not change the recorded peaks.
        let atom = a.new_atom(&[0xff; 32]).unwrap();
        a.new_pair(atom, a.nil()).unwrap();
        let conditions = OwnedSpendBundleConditions::from(&a, sb);
        assert_eq!(conditions.peak_atoms, 2);
        assert_eq!(conditions.peak_pairs, 0);
    }
}
