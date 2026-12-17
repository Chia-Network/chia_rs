use chia_bip158::Bip158Filter;
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyList;

#[pyclass(frozen, name = "PyBIP158", module = "chia_rs")]
pub struct PyBIP158 {
    filter: Bip158Filter,
}

#[pymethods]
impl PyBIP158 {
    #[new]
    #[pyo3(signature = (content, /))]
    fn new(content: &Bound<'_, PyAny>) -> PyResult<Self> {
        if let Ok(elements) = content.extract::<Vec<Vec<u8>>>() {
            let filter = Bip158Filter::new(elements)
                .map_err(|err| PyValueError::new_err(err.to_string()))?;
            return Ok(Self { filter });
        }

        if let Ok(bytes) = content.extract::<Vec<u8>>() {
            let filter = Bip158Filter::from_encoded(&bytes)
                .map_err(|err| PyRuntimeError::new_err(err.to_string()))?;
            return Ok(Self { filter });
        }

        Err(PyTypeError::new_err(
            "PyBIP158(): incompatible constructor arguments; expected a sequence of byte strings or an encoded filter",
        ))
    }

    #[pyo3(name = "GetEncoded")]
    fn get_encoded<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        PyList::new(py, self.filter.encoded().iter().copied())
    }

    #[pyo3(name = "Match", signature = (query, /))]
    fn py_match(&self, query: Vec<u8>) -> bool {
        self.filter.matches(&query)
    }

    #[pyo3(name = "MatchAny", signature = (queries, /))]
    fn match_any(&self, queries: Vec<Vec<u8>>) -> bool {
        self.filter.match_any(queries)
    }
}
