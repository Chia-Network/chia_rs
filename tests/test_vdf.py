import pytest

from chia_rs import create_vdf_discriminant


@pytest.mark.parametrize("size_bits", [-1, 1 << 16])
def test_create_vdf_discriminant_rejects_u16_overflow(size_bits: int) -> None:
    with pytest.raises(OverflowError):
        create_vdf_discriminant(bytes(32), size_bits)


@pytest.mark.parametrize("size_bits", [0, (1 << 16) - 1])
def test_create_vdf_discriminant_accepts_u16_boundary_arguments(size_bits: int) -> None:
    # Both arguments fit in u16 but are unsupported discriminant sizes.
    assert create_vdf_discriminant(bytes(32), size_bits) is None
