#![no_main]
use arbitrary::{Arbitrary, Unstructured};
use chia_protocol::*;
use chia_sha2::Sha256;
use chia_traits::Streamable;
use libfuzzer_sys::fuzz_target;

fn test_streamable<T: Streamable + std::fmt::Debug + PartialEq>(obj: &T, has_witness: bool) {
    let bytes = match obj.to_bytes() {
        // Arbitrary can produce incompatible foliage versions and signature fields.
        Err(chia_traits::Error::InvalidOptional) => return,
        result => result.unwrap(),
    };
    let Ok(obj2) = T::from_bytes(&bytes) else {
        panic!(
            "failed to parse input: {}, from object: {:?}",
            hex::encode(&bytes),
            obj
        )
    };
    assert_eq!(obj, &obj2);

    let obj3 = T::from_bytes_unchecked(&bytes).unwrap();
    assert_eq!(obj, &obj3);

    let mut digest = Sha256::new();
    digest.update(&bytes);
    let wire_hash = digest.finalize();
    if has_witness {
        assert_ne!(obj.hash(), wire_hash);
    } else {
        assert_eq!(obj.hash(), wire_hash);
    }

    // make sure input too large is an error
    let mut corrupt_bytes = bytes.clone();
    corrupt_bytes.push(0);
    assert_eq!(
        T::from_bytes_unchecked(&corrupt_bytes),
        Err(chia_traits::Error::InputTooLarge)
    );

    if !bytes.is_empty() {
        // make sure input too short is an error
        corrupt_bytes.truncate(bytes.len() - 1);
        assert_eq!(
            T::from_bytes_unchecked(&corrupt_bytes),
            Err(chia_traits::Error::EndOfBuffer)
        );
    }
}

fn test<'a, T: Arbitrary<'a> + Streamable + std::fmt::Debug + PartialEq>(data: &'a [u8]) {
    test_with_witness::<T>(data, |_| false);
}

fn test_with_witness<'a, T: Arbitrary<'a> + Streamable + std::fmt::Debug + PartialEq>(
    data: &'a [u8],
    has_witness: impl Fn(&T) -> bool,
) {
    let mut u = Unstructured::new(data);
    let obj = <T as Arbitrary<'a>>::arbitrary(&mut u).unwrap();
    test_streamable(&obj, has_witness(&obj));

    // ensure parsing from garbage bytes doesn't crash or panic
    if let Ok(obj) = T::from_bytes(data) {
        let _ = obj.hash();
    }
}

// These are the two formats whose digest omits or replaces witness bytes.
fn foliage_has_witness(f: &Foliage) -> bool {
    f.foliage_block_data.version == 1
}

fn proof_has_witness(p: &ProofOfSpace) -> bool {
    p.version == 1
}

fn header_has_witness(b: &HeaderBlock) -> bool {
    foliage_has_witness(&b.foliage) || proof_has_witness(&b.reward_chain_block.proof_of_space)
}

fn block_has_witness(b: &FullBlock) -> bool {
    foliage_has_witness(&b.foliage) || proof_has_witness(&b.reward_chain_block.proof_of_space)
}

fn sub_slot_has_witness(slot: &SubSlotData) -> bool {
    slot.proof_of_space
        .as_deref()
        .is_some_and(proof_has_witness)
}

fn segment_has_witness(segment: &SubEpochChallengeSegment) -> bool {
    segment.sub_slots.iter().any(sub_slot_has_witness)
}

fn weight_proof_has_witness(wp: &WeightProof) -> bool {
    wp.sub_epoch_segments.iter().any(segment_has_witness)
        || wp.recent_chain_data.iter().any(header_has_witness)
}

fuzz_target!(|data: &[u8]| {
    test::<Program>(data);
    test::<Message>(data);
    test::<ClassgroupElement>(data);
    test::<Coin>(data);
    test::<CoinSpend>(data);
    test::<CoinState>(data);
    test::<EndOfSubSlotBundle>(data);
    test::<FeeRate>(data);
    test::<FeeEstimate>(data);
    test::<FeeEstimateGroup>(data);
    test::<TransactionsInfo>(data);
    test::<FoliageTransactionBlock>(data);
    test::<FoliageBlockData>(data);
    test_with_witness::<Foliage>(data, foliage_has_witness);
    test_with_witness::<FullBlock>(data, block_has_witness);
    test::<BlockRecord>(data);
    test_with_witness::<UnfinishedBlock>(data, |b| {
        foliage_has_witness(&b.foliage) || proof_has_witness(&b.reward_chain_block.proof_of_space)
    });
    test_with_witness::<HeaderBlock>(data, header_has_witness);
    test::<PoolTarget>(data);
    test_with_witness::<ProofOfSpace>(data, proof_has_witness);
    test_with_witness::<RewardChainBlockUnfinished>(data, |b| proof_has_witness(&b.proof_of_space));
    test_with_witness::<RewardChainBlock>(data, |b| proof_has_witness(&b.proof_of_space));
    test_with_witness::<ChallengeBlockInfo>(data, |b| proof_has_witness(&b.proof_of_space));
    test::<ChallengeChainSubSlot>(data);
    test::<InfusedChallengeChainSubSlot>(data);
    test::<RewardChainSubSlot>(data);
    test::<SubSlotProofs>(data);
    test::<SpendBundle>(data);
    test::<VDFInfo>(data);
    test::<VDFProof>(data);
    test::<PuzzleSolutionResponse>(data);
    test_with_witness::<SubSlotData>(data, sub_slot_has_witness);
    test_with_witness::<SubEpochChallengeSegment>(data, segment_has_witness);
    test_with_witness::<SubEpochSegments>(data, |s| {
        s.challenge_segments.iter().any(segment_has_witness)
    });
    test::<SubEpochSummary>(data);
    test_with_witness::<WeightProof>(data, weight_proof_has_witness);
    test::<TimestampedPeerInfo>(data);
    test_with_witness::<RecentChainData>(data, |r| {
        r.recent_chain_data.iter().any(header_has_witness)
    });
    test_with_witness::<ProofBlockHeader>(data, |b| {
        proof_has_witness(&b.reward_chain_block.proof_of_space)
    });
    test::<SubEpochData>(data);

    test::<Handshake>(data);

    // Wallet Protocol
    test::<RequestPuzzleSolution>(data);
    test::<RespondPuzzleSolution>(data);
    test::<RejectPuzzleSolution>(data);
    test::<SendTransaction>(data);
    test::<TransactionAck>(data);
    test::<NewPeakWallet>(data);
    test::<RequestBlockHeader>(data);
    test_with_witness::<RespondBlockHeader>(data, |r| header_has_witness(&r.header_block));
    test::<RejectHeaderRequest>(data);
    test::<RequestRemovals>(data);
    test::<RespondRemovals>(data);
    test::<RejectRemovalsRequest>(data);
    test::<RequestAdditions>(data);
    test::<RespondAdditions>(data);
    test::<RejectAdditionsRequest>(data);
    test_with_witness::<RespondBlockHeaders>(data, |r| {
        r.header_blocks.iter().any(header_has_witness)
    });
    test::<RejectBlockHeaders>(data);
    test::<RequestBlockHeaders>(data);
    test::<RequestHeaderBlocks>(data);
    test::<RejectHeaderBlocks>(data);
    test_with_witness::<RespondHeaderBlocks>(data, |r| {
        r.header_blocks.iter().any(header_has_witness)
    });
    test::<RegisterForPhUpdates>(data);
    test::<RespondToPhUpdates>(data);
    test::<RegisterForCoinUpdates>(data);
    test::<RespondToCoinUpdates>(data);
    test::<CoinStateUpdate>(data);
    test::<RequestChildren>(data);
    test::<RespondChildren>(data);
    test::<RequestSesInfo>(data);
    test::<RespondSesInfo>(data);
    test::<RequestFeeEstimates>(data);
    test::<RespondFeeEstimates>(data);

    // Full Node Protocol
    test::<NewPeak>(data);
    test::<NewTransaction>(data);
    test::<RequestTransaction>(data);
    test::<RespondTransaction>(data);
    test::<RequestProofOfWeight>(data);
    test_with_witness::<RespondProofOfWeight>(data, |r| weight_proof_has_witness(&r.wp));
    test::<RequestBlock>(data);
    test::<RejectBlock>(data);
    test::<RequestBlocks>(data);
    test_with_witness::<RespondBlocks>(data, |r| r.blocks.iter().any(block_has_witness));
    test::<RejectBlocks>(data);
    test_with_witness::<RespondBlock>(data, |r| block_has_witness(&r.block));
    test::<NewUnfinishedBlock>(data);
    test::<RequestUnfinishedBlock>(data);
    test::<RespondUnfinishedBlock>(data);
    test::<NewSignagePointOrEndOfSubSlot>(data);
    test::<RequestSignagePointOrEndOfSubSlot>(data);
    test::<RespondSignagePoint>(data);
    test::<RespondEndOfSubSlot>(data);
    test::<RequestMempoolTransactions>(data);
    test::<NewCompactVDF>(data);
    test::<RequestCompactVDF>(data);
    test::<RespondCompactVDF>(data);
    test::<RequestPeers>(data);
    test::<RespondPeers>(data);
});
