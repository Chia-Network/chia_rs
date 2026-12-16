import pytest

from chia_rs import ShrincsSignature, ShrincsSigner
from chia_rs.sized_bytes import bytes16, bytes32


@pytest.mark.parametrize(
    "levels, index, expected_key",
    [
        (1, 255, "efd16dbd0c62a84ac363460e39ad59f42ffb3b74204e4cce61f4f80fe019bdbe"),
        (2, 65535, "b11464d27b6f5381f02a5daecf70ac744d6840672fee85b8e4d0cd649a5a9c4d"),
    ],
)
def test_sign_and_verify(levels: int, index: int, expected_key: str) -> None:
    seed = bytes16(range(16))
    signer = ShrincsSigner(seed)
    assert signer.seed == seed
    key = signer.public_key(levels)
    assert isinstance(key, bytes32)
    assert key == bytes.fromhex(expected_key)

    message = b"plot\x00message"
    signature = signer.sign(levels, index, message)
    assert signature.verify(key, message)
    wire = bytes(signature)
    assert wire[: 1 + levels] == bytes([levels]) + index.to_bytes(levels, "big")
    assert ShrincsSignature.from_bytes(wire).verify(key, message)

    assert not signature.verify(key, message[:-1])
    assert not signature.verify(key[:-1] + bytes([key[-1] ^ 1]), message)
    tampered = wire[:-1] + bytes([wire[-1] ^ 1])
    assert not ShrincsSignature.from_bytes(tampered).verify(key, message)
    with pytest.raises(ValueError, match="32 bytes"):
        signature.verify(key[:-1], message)


@pytest.mark.parametrize("levels, index", [(1, 42), (2, 0x1234)])
def test_generate_sign_and_verify(levels: int, index: int) -> None:
    signer = ShrincsSigner.generate()
    public_key = signer.public_key(levels)
    message = b"plot signature"
    signature = signer.sign(levels, index, message)

    assert signature.verify(public_key, message)
    assert not signature.verify(public_key, b"different message")
    other_key = ShrincsSigner.generate().public_key(levels)
    assert not signature.verify(other_key, message)


def test_restore_generated_signer() -> None:
    signer = ShrincsSigner.generate()
    assert isinstance(signer.seed, bytes16)
    restored = ShrincsSigner(signer.seed)
    key = signer.public_key(1)
    assert restored.public_key(1) == key
    assert restored.sign(1, 0, b"").verify(key, b"")


def test_invalid_signer_parameters() -> None:
    for size in (15, 17):
        with pytest.raises(ValueError):
            bytes16(bytes(size))
        with pytest.raises(ValueError, match="16 bytes"):
            ShrincsSigner(bytes(size))  # type: ignore[arg-type]

    signer = ShrincsSigner(bytes16.zeros)
    for levels in (0, 3):
        with pytest.raises(ValueError, match="levels"):
            signer.public_key(levels)
        with pytest.raises(ValueError, match="levels"):
            signer.sign(levels, 0, b"abc")
    with pytest.raises(ValueError, match="index"):
        signer.sign(1, 256, b"abc")
    for index in (-1, 65536):
        with pytest.raises(OverflowError):
            signer.sign(2, index, b"abc")
