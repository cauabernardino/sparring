use pyo3::prelude::*;

/// Native half of the `sparring` package; the public API lives in Python.
#[pymodule]
mod _core {
    #[pymodule_export]
    #[allow(non_upper_case_globals)]
    const __version__: &str = sparring_core::VERSION;
}
