use chia_protocol::*;

/// Whether any serialized field of this value is omitted or replaced when hashing it.
pub trait HasWitness {
    fn has_witness(&self) -> bool {
        false
    }
}

macro_rules! without_witness {
    ($($ty:ty),+ $(,)?) => { $(impl HasWitness for $ty {})+ };
}

without_witness!(
    Program,
    Message,
    ClassgroupElement,
    Coin,
    CoinSpend,
    CoinState,
    EndOfSubSlotBundle,
    FeeRate,
    FeeEstimate,
    FeeEstimateGroup,
    TransactionsInfo,
    FoliageTransactionBlock,
    FoliageBlockData,
    Foliage,
    BlockRecord,
    PoolTarget,
    ChallengeChainSubSlot,
    InfusedChallengeChainSubSlot,
    RewardChainSubSlot,
    SubSlotProofs,
    SpendBundle,
    VDFInfo,
    VDFProof,
    PuzzleSolutionResponse,
    SubEpochSummary,
    TimestampedPeerInfo,
    SubEpochData,
    Handshake,
    RequestPuzzleSolution,
    RespondPuzzleSolution,
    RejectPuzzleSolution,
    SendTransaction,
    TransactionAck,
    NewPeakWallet,
    RequestBlockHeader,
    RejectHeaderRequest,
    RequestRemovals,
    RespondRemovals,
    RejectRemovalsRequest,
    RequestAdditions,
    RespondAdditions,
    RejectAdditionsRequest,
    RejectBlockHeaders,
    RequestBlockHeaders,
    RequestHeaderBlocks,
    RejectHeaderBlocks,
    RegisterForPhUpdates,
    RespondToPhUpdates,
    RegisterForCoinUpdates,
    RespondToCoinUpdates,
    CoinStateUpdate,
    RequestChildren,
    RespondChildren,
    RequestSesInfo,
    RespondSesInfo,
    RequestFeeEstimates,
    RespondFeeEstimates,
    NewPeak,
    NewTransaction,
    RequestTransaction,
    RespondTransaction,
    RequestProofOfWeight,
    RequestBlock,
    RejectBlock,
    RequestBlocks,
    RejectBlocks,
    NewUnfinishedBlock,
    RequestUnfinishedBlock,
    NewSignagePointOrEndOfSubSlot,
    RequestSignagePointOrEndOfSubSlot,
    RespondSignagePoint,
    RespondEndOfSubSlot,
    RequestMempoolTransactions,
    NewCompactVDF,
    RequestCompactVDF,
    RespondCompactVDF,
    RequestPeers,
    RespondPeers,
);

impl<T: HasWitness> HasWitness for Option<T> {
    fn has_witness(&self) -> bool {
        self.as_ref().is_some_and(HasWitness::has_witness)
    }
}

impl<T: HasWitness> HasWitness for Box<T> {
    fn has_witness(&self) -> bool {
        self.as_ref().has_witness()
    }
}

impl<T: HasWitness> HasWitness for Vec<T> {
    fn has_witness(&self) -> bool {
        self.iter().any(HasWitness::has_witness)
    }
}

impl HasWitness for ProofOfSpace {
    fn has_witness(&self) -> bool {
        self.version == ProtocolVersion::V1
    }
}

// Propagate the query through the fields that can carry a witness.
macro_rules! witness_fields {
    ($ty:ty, $first:ident $(, $rest:ident)*) => {
        impl HasWitness for $ty {
            fn has_witness(&self) -> bool {
                self.$first.has_witness() $(|| self.$rest.has_witness())*
            }
        }
    };
}

witness_fields!(RewardChainBlockUnfinished, proof_of_space);
witness_fields!(RewardChainBlock, proof_of_space);
witness_fields!(ChallengeBlockInfo, proof_of_space);
witness_fields!(FullBlock, reward_chain_block);
witness_fields!(UnfinishedBlock, reward_chain_block);
witness_fields!(HeaderBlock, reward_chain_block);
witness_fields!(SubSlotData, proof_of_space);
witness_fields!(SubEpochChallengeSegment, sub_slots);
witness_fields!(SubEpochSegments, challenge_segments);
witness_fields!(RecentChainData, recent_chain_data);
witness_fields!(ProofBlockHeader, reward_chain_block);
witness_fields!(WeightProof, sub_epoch_segments, recent_chain_data);
witness_fields!(RespondProofOfWeight, wp);
witness_fields!(RespondBlock, block);
witness_fields!(RespondBlocks, blocks);
witness_fields!(RespondUnfinishedBlock, unfinished_block);
witness_fields!(RespondBlockHeader, header_block);
witness_fields!(RespondBlockHeaders, header_blocks);
witness_fields!(RespondHeaderBlocks, header_blocks);

#[cfg(test)]
mod tests {
    use super::*;
    use arbitrary::{Arbitrary, Unstructured};

    #[test]
    fn block_messages_detect_nested_witnesses() {
        let block = FullBlock::arbitrary(&mut Unstructured::new(&[0; 4096])).unwrap();
        let mut blocks = RespondBlocks::new(0, 1, vec![block.clone(), block]);
        blocks.blocks[1].version = ProtocolVersion::V1;
        assert!(!blocks.has_witness());

        blocks.blocks[1].reward_chain_block.proof_of_space.version = ProtocolVersion::V1;
        assert!(blocks.has_witness());
        blocks.blocks[1].reward_chain_block.proof_of_space.version = ProtocolVersion::V0;
        assert!(!blocks.has_witness());
    }
}
