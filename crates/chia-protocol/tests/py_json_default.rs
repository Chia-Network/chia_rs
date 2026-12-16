#![cfg(feature = "py-bindings")]

use chia_py_streamable_macro::{PyJsonDict, PyStreamable};
use chia_streamable_macro::Streamable;
use chia_traits::FromJsonDict;
use pyo3::prelude::*;
use pyo3::types::PyDict;

// Shadow the prelude trait to exercise name resolution in the generated decoder.
pub struct Default;

#[pyclass(from_py_object)]
#[derive(Debug, Clone, PartialEq, Eq, Hash, Streamable, PyJsonDict, PyStreamable)]
struct Record {
    required: u8,
    #[py_json_default]
    version: u8,
    #[py_json_default]
    extra: Option<u8>,
}

#[test]
fn defaults_apply_only_to_missing_keys() {
    Python::initialize();
    Python::attach(|py| {
        let dict = PyDict::new(py);
        let decode = <Record as FromJsonDict>::from_json_dict;
        assert!(
            decode(dict.as_any())
                .unwrap_err()
                .is_instance_of::<pyo3::exceptions::PyKeyError>(py)
        );
        dict.set_item("required", 42).unwrap();
        let record = decode(dict.as_any()).unwrap();
        assert_eq!(
            (record.required, record.version, record.extra),
            (42, 0, None)
        );

        dict.set_item("version", 1).unwrap();
        dict.set_item("extra", 7).unwrap();
        let record = decode(dict.as_any()).unwrap();
        assert_eq!((record.version, record.extra), (1, Some(7)));

        dict.set_item("version", "invalid").unwrap();
        assert!(decode(dict.as_any()).is_err());
    });
}

#[test]
fn python_json_defaults() -> PyResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let tests = PyModule::from_code(
            py,
            pyo3::ffi::c_str!(include_str!("py_json_default.py")),
            c"py_json_default.py",
            c"py_json_default",
        )?;
        tests.call_method1("test_missing_fields", (py.get_type::<Record>(),))?;
        Ok(())
    })
}
