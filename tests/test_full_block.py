from __future__ import annotations

import struct
from typing import Optional

import pytest

from chia_rs.sized_ints import uint8, uint16, uint32, uint64, uint128
from chia_rs.sized_bytes import bytes32

from chia_rs import (
    ClassgroupElement,
    Foliage,
    FoliageBlockData,
    FullBlock,
    G1Element,
    G2Element,
    PoolTarget,
    ProofOfSpace,
    Program,
    RewardChainBlock,
    UnfinishedBlock,
    VDFInfo,
    VDFProof,
)

ZERO_32 = bytes(32)


def make_vdf_proof() -> VDFProof:
    return VDFProof(uint8(0), b"\x00", False)


def make_vdf_info() -> VDFInfo:
    return VDFInfo(ZERO_32, uint64(1), ClassgroupElement.get_default_element())


def make_proof_of_space() -> ProofOfSpace:
    return ProofOfSpace(
        ZERO_32,
        G1Element(),
        None,
        G1Element(),
        uint8(0),
        uint16(0),
        uint8(0),
        uint8(0),
        uint8(32),
        bytes.fromhex("80"),
    )


def make_reward_chain_block() -> RewardChainBlock:
    return RewardChainBlock(
        uint128(1),
        uint32(0),
        uint128(1),
        uint8(0),
        ZERO_32,
        make_proof_of_space(),
        None,
        G2Element(),
        make_vdf_info(),
        None,
        G2Element(),
        make_vdf_info(),
        None,
        None,
        False,
    )


def make_foliage() -> Foliage:
    pool_target = PoolTarget(ZERO_32, uint32(0))
    foliage_block_data = FoliageBlockData(
        ZERO_32, pool_target, G2Element(), ZERO_32, ZERO_32
    )
    return Foliage(ZERO_32, ZERO_32, foliage_block_data, G2Element(), None, None)


def make_full_block_v0(
    generator: Optional[Program] = None,
    ref_list: Optional[list[uint32]] = None,
) -> FullBlock:
    return FullBlock(
        [],
        make_reward_chain_block(),
        None,
        make_vdf_proof(),
        None,
        make_vdf_proof(),
        None,
        make_foliage(),
        None,
        None,
        generator,
        ref_list or [],
        None,
        uint8(0),
    )


def make_full_block_v1(
    generator_buffer: Optional[bytes] = None,
) -> FullBlock:
    return FullBlock(
        [],
        make_reward_chain_block(),
        None,
        make_vdf_proof(),
        None,
        make_vdf_proof(),
        None,
        make_foliage(),
        None,
        None,
        None,
        [],
        generator_buffer,
        uint8(1),
    )


def as_unfinished(block: FullBlock) -> UnfinishedBlock:
    return UnfinishedBlock(
        block.finished_sub_slots,
        block.reward_chain_block.get_unfinished(),
        block.challenge_chain_sp_proof,
        block.reward_chain_sp_proof,
        block.foliage,
        block.foliage_transaction_block,
        block.transactions_info,
        block.transactions_generator,
        block.transactions_generator_ref_list,
        block.transactions_generator_buffer,
        block.version,
    )


@pytest.mark.parametrize(
    ("block", "omitted"),
    [
        (
            make_full_block_v0(Program.fromhex("80"), [uint32(42)]),
            ("transactions_generator_buffer",),
        ),
        (
            make_full_block_v1(b"\x80"),
            ("transactions_generator", "transactions_generator_ref_list"),
        ),
    ],
)
def test_json_omitted_generator_fields(
    block: FullBlock, omitted: tuple[str, ...]
) -> None:
    fields = block.to_json_dict()
    for key in omitted:
        del fields[key]
    assert FullBlock.from_json_dict(fields) == block


def test_missing_json_versions_default_to_v0() -> None:
    block = make_full_block_v0()
    for obj in (block, as_unfinished(block), block.reward_chain_block.proof_of_space):
        fields = obj.to_json_dict()
        del fields["version"]
        proof = fields
        if isinstance(obj, (FullBlock, UnfinishedBlock)):
            proof = fields["reward_chain_block"]["proof_of_space"]
            del proof["version"]
        for key in ("plot_index", "meta_group", "strength"):
            del proof[key]
        assert type(obj).from_json_dict(fields) == obj
        with pytest.raises(TypeError):
            type(obj).from_json_dict({**fields, "version": None})


@pytest.mark.parametrize("version", [uint8(2), uint8(255)])
def test_reject_unknown_protocol_version(version: uint8) -> None:
    block = make_full_block_v0()
    proof = block.reward_chain_block.proof_of_space
    for obj in (block, as_unfinished(block), proof):
        fields = obj.to_json_dict()
        constructor_args = {key: getattr(obj, key) for key in fields}
        with pytest.raises(ValueError):
            type(obj)(**{**constructor_args, "version": version})
        with pytest.raises(ValueError):
            obj.replace(version=version)
        with pytest.raises(ValueError):
            type(obj).from_json_dict({**fields, "version": version})

    fields = block.to_json_dict()
    fields["reward_chain_block"]["proof_of_space"]["version"] = version
    with pytest.raises(ValueError):
        FullBlock.from_json_dict(fields)


@pytest.mark.parametrize("version", [None, 0])
def test_json_v0_rejects_generator_buffer(version: Optional[int]) -> None:
    block = make_full_block_v1(b"")
    for obj in (block, as_unfinished(block)):
        fields = obj.to_json_dict()
        del fields["transactions_generator"]
        del fields["transactions_generator_ref_list"]
        if version is None:
            del fields["version"]
        else:
            fields["version"] = version
        with pytest.raises(ValueError, match="transactions_generator_buffer"):
            type(obj).from_json_dict(fields)


@pytest.mark.parametrize("generator, refs", [("0x80", []), (None, [42])])
def test_json_v1_rejects_legacy_generator_fields(
    generator: Optional[str], refs: list[int]
) -> None:
    block = make_full_block_v1()
    for obj in (block, as_unfinished(block)):
        fields = obj.to_json_dict()
        fields.update(
            transactions_generator=generator, transactions_generator_ref_list=refs
        )
        with pytest.raises(ValueError, match="transactions_generator"):
            type(obj).from_json_dict(fields)


@pytest.mark.parametrize(
    "updates",
    [
        {"pool_public_key": None},
        {"plot_index": 1},
        {"meta_group": 1},
        {"strength": 1},
        {"version": 1, "size": 0, "pool_public_key": None},
        {"version": 1, "size": 0, "pool_contract_puzzle_hash": "0x" + "00" * 32},
        {"version": 1, "size": 0, "strength": 2},  # invalid proof length
        {"version": 1, "size": 0, "strength": 2, "proof": "0x" + "00" * 16},
    ],
)
def test_json_rejects_invalid_proof_fields(updates: dict[str, object]) -> None:
    fields = make_full_block_v0().to_json_dict()
    proof = fields["reward_chain_block"]["proof_of_space"]
    proof.update(updates)
    for key in ("pool_public_key", "pool_contract_puzzle_hash"):
        if proof[key] is None:
            del proof[key]
    with pytest.raises(ValueError, match="Invalid ProofOfSpace"):
        ProofOfSpace.from_json_dict(proof)
    with pytest.raises(ValueError, match="Invalid ProofOfSpace"):
        FullBlock.from_json_dict(fields)


def test_v0_no_generator_roundtrip() -> None:
    block = make_full_block_v0()
    buf = bytes(block)
    block2, consumed = FullBlock.parse_rust(buf)

    assert consumed == len(buf)
    assert block2.version == 0
    assert block2.transactions_generator is None
    assert block2.transactions_generator_ref_list == []
    assert block2.transactions_generator_buffer is None
    assert bytes(block2) == buf


def test_v0_with_generator_roundtrip() -> None:
    generator = Program.fromhex("ff0180")
    block = make_full_block_v0(generator=generator, ref_list=[uint32(100), uint32(200)])
    buf = bytes(block)
    block2, consumed = FullBlock.parse_rust(buf)

    assert consumed == len(buf)
    assert block2.version == 0
    assert block2.transactions_generator is not None
    assert bytes(block2.transactions_generator) == bytes(generator)
    assert block2.transactions_generator_ref_list == [100, 200]
    assert block2.transactions_generator_buffer is None
    assert bytes(block2) == buf


def test_v1_no_generator_roundtrip() -> None:
    block = make_full_block_v1()
    buf = bytes(block)
    block2, consumed = FullBlock.parse_rust(buf)

    assert consumed == len(buf)
    assert block2.version == 1
    assert block2.transactions_generator is None
    assert block2.transactions_generator_ref_list == []
    assert block2.transactions_generator_buffer is None
    assert bytes(block2) == buf


def test_v1_with_generator_buffer_roundtrip() -> None:
    raw_bytes = b"\xde\xad\xbe\xef" * 10
    block = make_full_block_v1(generator_buffer=raw_bytes)
    buf = bytes(block)
    block2, consumed = FullBlock.parse_rust(buf)

    assert consumed == len(buf)
    assert block2.version == 1
    assert block2.transactions_generator is None
    assert block2.transactions_generator_ref_list == []
    assert block2.transactions_generator_buffer is not None
    assert bytes(block2.transactions_generator_buffer) == raw_bytes
    assert bytes(block2) == buf


def test_v0_prefix_byte_is_standard_optional() -> None:
    """v0 blocks use standard Optional encoding: prefix byte is 0 or 1."""
    block_none = make_full_block_v0()
    buf_none = bytes(block_none)

    block_some = make_full_block_v0(generator=Program.fromhex("80"))
    buf_some = bytes(block_some)

    # Find the prefix byte for transactions_generator by serializing with and
    # without a generator. Everything before the generator field is identical.
    common_prefix_len = 0
    for i in range(min(len(buf_none), len(buf_some))):
        if buf_none[i] != buf_some[i]:
            common_prefix_len = i
            break

    assert buf_none[common_prefix_len] == 0
    assert buf_some[common_prefix_len] == 1


def test_v1_prefix_byte_has_version_bit() -> None:
    """v1 blocks set bit 1 (0b10) in the Optional prefix byte."""
    block_none = make_full_block_v1()
    buf_none = bytes(block_none)

    block_some = make_full_block_v1(generator_buffer=b"\x80")
    buf_some = bytes(block_some)

    common_prefix_len = 0
    for i in range(min(len(buf_none), len(buf_some))):
        if buf_none[i] != buf_some[i]:
            common_prefix_len = i
            break

    assert buf_none[common_prefix_len] == 0b10
    assert buf_some[common_prefix_len] == 0b11


def test_v1_generator_buffer_has_length_prefix() -> None:
    """v1 generator is serialized as a 4-byte length prefix + raw bytes."""
    raw_bytes = b"\xca\xfe\xba\xbe"
    block = make_full_block_v1(generator_buffer=raw_bytes)
    buf = bytes(block)

    # Find the prefix byte (0b11) by comparing against empty generator
    block_empty = make_full_block_v1()
    buf_empty = bytes(block_empty)

    prefix_offset = 0
    for i in range(min(len(buf), len(buf_empty))):
        if buf[i] != buf_empty[i]:
            prefix_offset = i
            break

    assert buf[prefix_offset] == 0b11
    length_bytes = buf[prefix_offset + 1 : prefix_offset + 5]
    assert struct.unpack("!I", length_bytes)[0] == len(raw_bytes)
    assert buf[prefix_offset + 5 : prefix_offset + 5 + len(raw_bytes)] == raw_bytes


def test_v0_no_trailing_data() -> None:
    """v0 serialization includes the ref_list; no data is lost."""
    block = make_full_block_v0(generator=Program.fromhex("80"), ref_list=[uint32(42)])
    buf = bytes(block)
    block2, consumed = FullBlock.parse_rust(buf)
    assert consumed == len(buf)
    assert block2.transactions_generator_ref_list == [42]


def test_v1_no_ref_list_serialized() -> None:
    """v1 serialization omits transactions_generator_ref_list entirely."""
    block_v0 = make_full_block_v0(
        generator=Program.fromhex("80"), ref_list=[uint32(42)]
    )
    buf_v0 = bytes(block_v0)

    block_v1 = make_full_block_v1(generator_buffer=b"\x80")
    buf_v1 = bytes(block_v1)

    # v1 should be shorter since it doesn't include ref_list but does include
    # a 4-byte length prefix for the generator buffer
    # v0: 1 (prefix) + 1 (program "80") + 4 (ref_list len) + 4 (one u32) = 10
    # v1: 1 (prefix) + 4 (length) + 1 (data) = 6
    assert len(buf_v1) < len(buf_v0)
