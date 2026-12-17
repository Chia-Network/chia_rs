use crate::{Leaf, Levels, SignError, Signature, Signer, verify};
use chia_traits::{FromJsonDict, Streamable, ToJsonDict};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

fn parse_levels(levels: u8) -> PyResult<Levels> {
    match levels {
        1 => Ok(Levels::One),
        2 => Ok(Levels::Two),
        _ => Err(PyValueError::new_err("levels must be 1 or 2")),
    }
}

#[pymethods]
impl Signer {
    /// Restore a signer from its 16-byte private seed.
    #[new]
    fn py_new(seed: &[u8]) -> PyResult<Self> {
        Ok(Self::from_seed(seed.try_into().map_err(|_| {
            PyValueError::new_err("private seed must be 16 bytes")
        })?))
    }

    /// Generate a signer with a fresh private seed.
    #[staticmethod]
    #[pyo3(name = "generate")]
    fn py_generate() -> Self {
        Self::generate()
    }

    /// The 16-byte seed is the signer's complete private key. Keep it secret.
    ///
    /// Anyone with the seed can restore the signer with ShrincsSigner(seed) and sign
    /// messages. Store the leaf allocations for each depth alongside the seed.
    #[getter(seed)]
    fn py_seed<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        chia_traits::sized_bytes_to_python(py, self.seed())
    }

    /// Derive the 32-byte public key for the given tree depth.
    #[pyo3(name = "public_key")]
    fn py_public_key<'py>(&self, py: Python<'py>, levels: u8) -> PyResult<Bound<'py, PyAny>> {
        let levels = parse_levels(levels)?;
        let key = py.detach(|| self.public_key(levels));
        chia_traits::sized_bytes_to_python(py, &key)
    }

    /// Sign a message using an unused leaf index.
    ///
    /// Never reuse an index for the same seed and tree depth (levels), even for
    /// the same message. Each index selects a one-time signing key. Signing is
    /// randomized, so a second signature can reveal additional hash chain values
    /// and let an attacker forge signatures without knowing the seed.
    ///
    /// The signer does not track usage. Record the index as used before signing,
    /// across all signers and restarts. For retries, resend the saved signature.
    #[pyo3(name = "sign")]
    fn py_sign(
        &self,
        py: Python<'_>,
        levels: u8,
        index: u16,
        message: &[u8],
    ) -> PyResult<Signature> {
        let leaf =
            match parse_levels(levels)? {
                Levels::One => Leaf::One(index.try_into().map_err(|_| {
                    PyValueError::new_err("one-level leaf index must be in 0..=255")
                })?),
                Levels::Two => Leaf::Two(index),
            };
        py.detach(|| self.sign(leaf, message))
            .map_err(|err| match err {
                SignError::CounterExhausted => {
                    PyRuntimeError::new_err("SHRINCS signing counter exhausted")
                }
            })
    }
}

#[pymethods]
impl Signature {
    /// Construct a signature from its raw, untagged payload.
    #[new]
    fn py_new(payload: &[u8]) -> PyResult<Self> {
        Self::check_size(payload.len())?;
        Ok(Self(payload.to_vec()))
    }

    /// Verify the signed message against its 32-byte public key.
    fn verify(&self, py: Python<'_>, public_key: &[u8], message: &[u8]) -> PyResult<bool> {
        let key = public_key
            .try_into()
            .map_err(|_| PyValueError::new_err("public key must be 32 bytes"))?;
        Ok(py.detach(|| verify(key, message, self)))
    }
}

impl ToJsonDict for Signature {
    fn to_json_dict(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        format!("0x{}", hex::encode(self.to_bytes()?)).to_json_dict(py)
    }
}

impl FromJsonDict for Signature {
    fn from_json_dict(obj: &Bound<'_, PyAny>) -> PyResult<Self> {
        if let Ok(bytes) = obj.extract::<&[u8]>() {
            return Ok(Self::from_bytes(bytes)?);
        }
        Ok(Self::from_hex(obj.extract()?)?)
    }
}
