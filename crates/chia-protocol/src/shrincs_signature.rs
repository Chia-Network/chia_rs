use crate::Bytes;
use chia_sha2::Sha256;
use chia_traits::{Error, Result, Streamable, read_bytes};
use std::io::Cursor;

/// Opaque SHRINCS signature payload. The v0.2.0 draft specifies stateful
/// signatures of 548 to 4,619 bytes and stateless signatures of 5,777 bytes.
#[derive(Debug, Default, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
pub struct ShrincsSignature(
    #[cfg_attr(
        feature = "serde",
        serde(
            deserialize_with = "chia_serde::de_bytes_with_limit::<_, _, { ShrincsSignature::MAX_SIZE }>"
        )
    )]
    Bytes,
);

impl ShrincsSignature {
    pub const MAX_SIZE: usize = 5_777;

    fn check_size(len: usize) -> Result<()> {
        if len > Self::MAX_SIZE {
            return Err(Error::SequenceTooLarge);
        }
        Ok(())
    }

    #[cfg(feature = "py-bindings")]
    fn from_hex(hex: &str) -> Result<Self> {
        Self::check_size(hex.len().div_ceil(2))?;
        let bytes = hex::decode(hex).map_err(|_| Error::Custom("invalid hex".into()))?;
        Ok(Self(bytes.into()))
    }
}

impl TryFrom<Vec<u8>> for ShrincsSignature {
    type Error = Error;

    fn try_from(bytes: Vec<u8>) -> Result<Self> {
        Self::check_size(bytes.len())?;
        Ok(Self(bytes.into()))
    }
}

impl TryFrom<&[u8]> for ShrincsSignature {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Self> {
        Self::check_size(bytes.len())?;
        Ok(Self(bytes.into()))
    }
}

impl AsRef<[u8]> for ShrincsSignature {
    fn as_ref(&self) -> &[u8] {
        self.0.as_ref()
    }
}

impl Streamable for ShrincsSignature {
    fn update_digest(&self, digest: &mut Sha256) {
        self.0.update_digest(digest);
    }

    fn stream(&self, out: &mut Vec<u8>) -> Result<()> {
        Self::check_size(self.0.len())?;
        self.0.stream(out)
    }

    fn parse<const TRUSTED: bool>(input: &mut Cursor<&[u8]>) -> Result<Self> {
        let len = u32::parse::<TRUSTED>(input)? as usize;
        Self::check_size(len)?;
        Ok(Self(read_bytes(input, len)?.into()))
    }
}

#[cfg(feature = "arbitrary")]
impl<'a> arbitrary::Arbitrary<'a> for ShrincsSignature {
    fn arbitrary(input: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let len = input.arbitrary_len::<u8>()?.min(Self::MAX_SIZE);
        Ok(Self(input.bytes(len)?.into()))
    }
}

#[cfg(feature = "py-bindings")]
mod python {
    use super::*;
    use chia_traits::{ChiaToPython, FromJsonDict, ToJsonDict};
    use pyo3::exceptions::PyValueError;
    use pyo3::prelude::*;
    use pyo3::types::PyBytes;

    impl ChiaToPython for ShrincsSignature {
        fn to_python<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
            self.0.to_python(py)
        }
    }

    impl<'a, 'py> FromPyObject<'a, 'py> for ShrincsSignature {
        type Error = PyErr;

        fn extract(obj: pyo3::Borrowed<'a, 'py, PyAny>) -> PyResult<Self> {
            Ok(obj.cast::<PyBytes>()?.as_bytes().try_into()?)
        }
    }

    impl ToJsonDict for ShrincsSignature {
        fn to_json_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
            self.0.to_json_dict(py)
        }
    }

    impl FromJsonDict for ShrincsSignature {
        fn from_json_dict(obj: &Bound<'_, PyAny>) -> PyResult<Self> {
            let hex: &str = obj.extract()?;
            if hex.is_empty() {
                return Ok(Self::default());
            }
            let hex = hex.strip_prefix("0x").ok_or_else(|| {
                PyValueError::new_err("bytes object is expected to start with 0x")
            })?;
            Ok(Self::from_hex(hex)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_wire_bounds() {
        for len in [0, 548, ShrincsSignature::MAX_SIZE] {
            let bytes = Bytes::new(vec![0xab; len]);
            let signature = ShrincsSignature::try_from(bytes.as_slice()).unwrap();
            let wire = bytes.to_bytes().unwrap();
            assert_eq!(signature.to_bytes().unwrap(), wire);
            assert_eq!(signature.hash(), bytes.hash());
            assert_eq!(ShrincsSignature::from_bytes(&wire).unwrap(), signature);
        }

        let len = ShrincsSignature::MAX_SIZE + 1;
        let prefix = (len as u32).to_be_bytes();
        assert_eq!(
            ShrincsSignature::from_bytes(&prefix),
            Err(Error::SequenceTooLarge)
        );
        assert_eq!(
            ShrincsSignature::from_bytes_unchecked(&prefix),
            Err(Error::SequenceTooLarge)
        );

        let bytes = vec![0; len];
        assert_eq!(
            ShrincsSignature::try_from(bytes.as_slice()),
            Err(Error::SequenceTooLarge)
        );
        let oversized = ShrincsSignature(bytes.into());
        let mut out = Vec::new();
        assert_eq!(oversized.stream(&mut out), Err(Error::SequenceTooLarge));
        assert!(out.is_empty());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn signature_serde_bounds() {
        let hex = "ab".repeat(ShrincsSignature::MAX_SIZE);
        let signature: ShrincsSignature =
            serde_json::from_value(format!("0x{hex}").into()).unwrap();
        assert_eq!(serde_json::to_value(signature).unwrap(), hex);
        assert!(serde_json::from_value::<ShrincsSignature>(format!("{hex}ab").into()).is_err());
    }
}
