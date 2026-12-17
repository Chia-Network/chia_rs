use chia_traits::{Error, Result, Streamable};

/// Format version for an individual protocol object.
#[repr(u8)]
#[derive(chia_streamable_macro::Streamable, Default, Hash, Debug, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))]
#[cfg_attr(
    feature = "py-bindings",
    derive(
        chia_py_streamable_macro::PyJsonDict,
        chia_py_streamable_macro::PyStreamable
    )
)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "u8", into = "u8")
)]
pub enum ProtocolVersion {
    #[default]
    V0 = 0,
    V1 = 1,
}

impl TryFrom<u8> for ProtocolVersion {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        Self::from_bytes(&[value])
    }
}

impl From<ProtocolVersion> for u8 {
    fn from(version: ProtocolVersion) -> Self {
        version as u8
    }
}

#[cfg(feature = "py-bindings")]
impl chia_traits::ChiaToPython for ProtocolVersion {
    fn to_python<'a>(&self, py: pyo3::Python<'a>) -> pyo3::PyResult<pyo3::Bound<'a, pyo3::PyAny>> {
        u8::from(*self).to_python(py)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unknown_protocol_versions() {
        for version in 2..=u8::MAX {
            assert_eq!(ProtocolVersion::try_from(version), Err(Error::InvalidEnum));
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn serde_protocol_version_is_a_validated_byte() {
        for version in [ProtocolVersion::V0, ProtocolVersion::V1] {
            let byte = u8::from(version);
            assert_eq!(serde_json::to_value(version).unwrap(), byte);
            assert_eq!(bincode::serialize(&version).unwrap(), [byte]);
        }
        assert!(serde_json::from_str::<ProtocolVersion>("2").is_err());
        assert!(bincode::deserialize::<ProtocolVersion>(&[255]).is_err());
    }
}
