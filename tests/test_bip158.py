from hashlib import sha256

import pytest

from chia_rs import PyBIP158


def sha256_digest(data: bytes) -> bytearray:
    return bytearray(sha256(data).digest())


def test_get_encoded_and_match() -> None:
    elements = [sha256_digest(b"abc"), sha256_digest(b"xyz"), sha256_digest(b"123")]
    encoded_filter = PyBIP158(elements)
    encoded = encoded_filter.GetEncoded()
    assert isinstance(encoded, list)
    assert encoded == [3, 174, 90, 204, 224, 219, 7, 253, 91]
    for element in elements:
        assert encoded_filter.Match(element)
    assert encoded_filter.MatchAny(elements)
    assert not encoded_filter.MatchAny([])


def test_many_elements() -> None:
    elements = [sha256(i.to_bytes(4, "big")).digest() for i in range(1000)]
    encoded_filter = PyBIP158(elements)
    for element in elements:
        assert encoded_filter.Match(element)


def test_empty_inputs() -> None:
    assert PyBIP158([]).GetEncoded() == [0]
    assert PyBIP158([bytearray()]).GetEncoded() == [1, 15, 73, 32]


def test_duplicates() -> None:
    a = sha256_digest(b"abc")
    b = sha256_digest(b"xyz")
    assert PyBIP158([a, a, b]).GetEncoded() == PyBIP158([a, b]).GetEncoded()


def test_decode_round_trip() -> None:
    encoded = PyBIP158([sha256_digest(b"abc")]).GetEncoded()
    assert PyBIP158(bytearray(encoded)).GetEncoded() == encoded
    assert PyBIP158(bytes(encoded)).GetEncoded() == encoded


@pytest.mark.parametrize(
    "malformed",
    [
        bytearray([3, 174, 90]),
        bytearray([1]),
        bytearray(PyBIP158([sha256_digest(b"abc")]).GetEncoded() + [0]),
        bytearray([253, 1, 0]),
        bytearray([254, 0, 0, 0, 3]),
    ],
)
def test_malformed_raises_runtime_error(malformed: bytearray) -> None:
    with pytest.raises(RuntimeError):
        PyBIP158(malformed)


def test_incompatible_arguments() -> None:
    with pytest.raises(TypeError):
        PyBIP158("abc")  # type: ignore[arg-type]
    with pytest.raises(TypeError):
        PyBIP158([256])
    with pytest.raises(TypeError):
        PyBIP158(5)  # type: ignore[arg-type]


def test_returned_list_is_a_copy() -> None:
    encoded_filter = PyBIP158([sha256_digest(b"abc")])
    original = encoded_filter.GetEncoded()
    encoded = encoded_filter.GetEncoded()
    encoded[0] = 255
    assert encoded_filter.GetEncoded() == original
    assert encoded_filter.GetEncoded() != encoded
    assert encoded_filter.Match(sha256_digest(b"abc"))
