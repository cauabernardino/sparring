//! Native half of the `sparring` package. It only starts runs, waits for them
//! (with the GIL released) and hands the report over as plain data; the
//! public API (`sparring.Run`, `sparring.Report`) is written in Python on top.

use pyo3::{create_exception, exceptions::PyException, prelude::*};

create_exception!(
    sparring,
    SparringError,
    PyException,
    "Base class for sparring errors."
);
create_exception!(
    sparring,
    ScenarioError,
    SparringError,
    "A scenario could not be loaded."
);
create_exception!(
    sparring,
    StartError,
    SparringError,
    "A run could not start."
);

#[pymodule]
mod _core {
    use std::{
        net::{IpAddr, SocketAddr},
        path::PathBuf,
        sync::Arc,
        time::Duration,
    };

    use pyo3::{
        exceptions::{PyKeyError, PyRuntimeError, PyValueError},
        prelude::*,
        types::{PyDict, PyList},
    };
    use sparring_core as core;
    use tokio::sync::watch;

    #[pymodule_export]
    use super::{ScenarioError, SparringError, StartError};

    #[pymodule_export]
    #[allow(non_upper_case_globals)]
    const __version__: &str = core::VERSION;

    /// Parses a duration such as `"500ms"`, `"2s"` or `"1m"` into milliseconds.
    #[pyfunction]
    fn parse_duration_ms(text: &str) -> PyResult<u64> {
        let duration =
            core::parse_duration(text).map_err(|err| PyValueError::new_err(err.to_string()))?;
        Ok(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
    }

    #[pyclass(frozen, module = "sparring", name = "Scenario")]
    struct PyScenario {
        inner: core::Scenario,
    }

    #[pymethods]
    impl PyScenario {
        #[staticmethod]
        #[pyo3(signature = (path, name = None))]
        fn from_file(py: Python<'_>, path: PathBuf, name: Option<String>) -> PyResult<Self> {
            let scenario =
                core::Scenario::from_file(path).map_err(|err| scenario_error(py, &err))?;
            Ok(Self::named(scenario, name))
        }

        #[staticmethod]
        #[pyo3(signature = (text, name = None))]
        fn from_yaml(py: Python<'_>, text: &str, name: Option<String>) -> PyResult<Self> {
            let scenario =
                core::Scenario::from_yaml(text).map_err(|err| scenario_error(py, &err))?;
            Ok(Self::named(scenario, name))
        }

        #[getter]
        fn name(&self) -> Option<&str> {
            self.inner.name()
        }

        #[getter]
        fn warnings(&self) -> Vec<String> {
            self.inner
                .warnings()
                .iter()
                .map(ToString::to_string)
                .collect()
        }

        fn __repr__(&self) -> String {
            format!("Scenario(name={:?})", self.inner.name())
        }
    }

    impl PyScenario {
        fn named(scenario: core::Scenario, name: Option<String>) -> Self {
            let inner = match name {
                Some(name) => scenario.named(name),
                None => scenario,
            };
            PyScenario { inner }
        }
    }

    /// A started run: its addresses, a way to stop it, and its report once it ends.
    #[pyclass(frozen, module = "sparring._core")]
    struct RunHandle {
        addresses: Vec<(String, SocketAddr)>,
        stop: core::StopHandle,
        report: watch::Receiver<Option<Arc<core::Report>>>,
    }

    /// Binds every scenario and starts the run. Blocks only while binding.
    #[pyfunction]
    fn start(
        py: Python<'_>,
        scenarios: Vec<(PyRef<'_, PyScenario>, Option<u16>)>,
        host: &str,
        timeout_ms: u64,
    ) -> PyResult<RunHandle> {
        let host: IpAddr = host
            .parse()
            .map_err(|_| PyValueError::new_err(format!("host '{host}' is not an IP address")))?;
        let mut builder = core::Run::builder()
            .host(host)
            .timeout(Duration::from_millis(timeout_ms));
        for (scenario, port) in scenarios {
            let scenario = scenario.inner.clone();
            builder = match port {
                Some(port) => builder.scenario_on(scenario, port),
                None => builder.scenario(scenario),
            }
            .map_err(|err| scenario_error(py, &err))?;
        }

        let runtime = pyo3_async_runtimes::tokio::get_runtime();
        let run = py
            .detach(|| runtime.block_on(builder.start()))
            .map_err(|err| StartError::new_err(err.to_string()))?;

        let addresses = run
            .addresses()
            .map(|(name, addr)| (name.to_owned(), addr))
            .collect();
        let stop = run.stop_handle();
        let (sender, report) = watch::channel(None);
        runtime.spawn(async move {
            let _ = sender.send(Some(Arc::new(run.finished().await)));
        });
        Ok(RunHandle {
            addresses,
            stop,
            report,
        })
    }

    #[pymethods]
    impl RunHandle {
        fn address(&self, name: &str) -> PyResult<(String, u16)> {
            self.addresses
                .iter()
                .find(|(scenario, _)| scenario == name)
                .map(|(_, addr)| socket_address(*addr))
                .ok_or_else(|| PyKeyError::new_err(name.to_owned()))
        }

        /// Asks the run to end now. Never blocks.
        fn stop(&self) {
            self.stop.stop();
        }

        /// Waits up to `timeout` seconds (forever when `None`) for the run to
        /// end, without holding the GIL. Returns the report data, or `None`
        /// if the run is still going.
        #[pyo3(signature = (timeout = None))]
        fn wait<'py>(
            &self,
            py: Python<'py>,
            timeout: Option<f64>,
        ) -> PyResult<Option<Bound<'py, PyDict>>> {
            let receiver = self.report.clone();
            let runtime = pyo3_async_runtimes::tokio::get_runtime();
            let ended = py.detach(|| {
                runtime.block_on(async {
                    match timeout {
                        Some(seconds) => {
                            let limit = Duration::from_secs_f64(seconds.max(0.0));
                            tokio::time::timeout(limit, ended(receiver)).await.ok()
                        }
                        None => Some(ended(receiver).await),
                    }
                })
            });
            match ended {
                Some(report) => {
                    let report = report?;
                    report_data(py, &report).map(Some)
                }
                None => Ok(None),
            }
        }

        /// Awaitable `wait()` without a timeout.
        fn wait_async<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
            let receiver = self.report.clone();
            pyo3_async_runtimes::tokio::future_into_py(py, async move {
                let report = ended(receiver).await?;
                Python::attach(|py| report_data(py, &report).map(Bound::unbind))
            })
        }
    }

    /// An abandoned handle (never exited) stops its run, so fixed ports are
    /// released now rather than at the run timeout.
    impl Drop for RunHandle {
        fn drop(&mut self) {
            self.stop.stop();
        }
    }

    /// The report, once the run has ended. Fails if the run task died without
    /// one (a panic in sparring, or the runtime shutting down).
    async fn ended(
        mut receiver: watch::Receiver<Option<Arc<core::Report>>>,
    ) -> PyResult<Arc<core::Report>> {
        let ended = receiver
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|report| report.clone());
        ended.ok_or_else(|| PyRuntimeError::new_err("the run ended without a report"))
    }

    fn scenario_error(py: Python<'_>, err: &core::ScenarioError) -> PyErr {
        let error = ScenarioError::new_err(err.to_string());
        let first = err.diagnostics().first();
        let errors: Vec<(Option<usize>, Option<usize>, String)> = err
            .diagnostics()
            .iter()
            .map(|d| (d.line, d.column, d.message.clone()))
            .collect();
        let set = || -> PyResult<()> {
            let value = error.value(py);
            value.setattr("file", err.origin())?;
            value.setattr("line", first.and_then(|d| d.line))?;
            value.setattr("column", first.and_then(|d| d.column))?;
            value.setattr("errors", errors)?;
            Ok(())
        };
        // Raise whichever error happened: the scenario's, or setting its details.
        match set() {
            Ok(()) => error,
            Err(attribute_error) => attribute_error,
        }
    }

    /// The report as nested dicts and lists; Python turns it into dataclasses.
    fn report_data<'py>(py: Python<'py>, report: &core::Report) -> PyResult<Bound<'py, PyDict>> {
        let strings = |items: &[core::Warning]| -> Vec<String> {
            items.iter().map(ToString::to_string).collect()
        };

        let data = PyDict::new(py);
        data.set_item("outcome", report.outcome.as_str())?;
        data.set_item("duration", report.duration.as_secs_f64())?;
        data.set_item("passed", report.passed())?;
        data.set_item("summary", report.to_string())?;
        data.set_item("junit", report.junit())?;
        data.set_item(
            "warnings",
            report
                .warnings()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        )?;

        let scenarios = PyList::empty(py);
        for scenario in &report.scenarios {
            let item = PyDict::new(py);
            item.set_item("name", &scenario.name)?;
            item.set_item("address", socket_address(scenario.address))?;
            item.set_item("expected_connections", scenario.expected_connections)?;
            let failures: Vec<String> = scenario.failures.iter().map(ToString::to_string).collect();
            item.set_item("failures", failures)?;
            item.set_item("warnings", strings(&scenario.warnings))?;

            let connections = PyList::empty(py);
            for connection in &scenario.connections {
                let entry = PyDict::new(py);
                entry.set_item("number", connection.number)?;
                entry.set_item("peer", connection.peer.map(socket_address))?;
                entry.set_item("warnings", strings(&connection.warnings))?;
                let session = PyList::empty(py);
                for message in &connection.session {
                    let row = PyDict::new(py);
                    row.set_item("started", message.started.as_secs_f64())?;
                    row.set_item("direction", message.direction.as_str())?;
                    row.set_item("message", &message.message)?;
                    row.set_item("text", &message.text)?;
                    session.append(row)?;
                }
                entry.set_item("session", session)?;
                let actions = PyList::empty(py);
                for action in &connection.actions {
                    let row = PyDict::new(py);
                    row.set_item("index", action.index)?;
                    row.set_item("label", action.label())?;
                    row.set_item("is_assertion", action.kind.is_assertion())?;
                    row.set_item("kind", action.kind.as_str())?;
                    row.set_item("message", &action.message)?;
                    row.set_item("status", action.status.as_str())?;
                    row.set_item("started", action.started.as_secs_f64())?;
                    row.set_item("duration", action.duration.as_secs_f64())?;
                    let detail = action.detail.as_ref();
                    row.set_item("detail_kind", detail.map(|d| d.kind.as_str()))?;
                    row.set_item("detail", detail.map(|d| d.text.as_str()))?;
                    actions.append(row)?;
                }
                entry.set_item("actions", actions)?;
                connections.append(entry)?;
            }
            item.set_item("connections", connections)?;
            scenarios.append(item)?;
        }
        data.set_item("scenarios", scenarios)?;
        Ok(data)
    }

    fn socket_address(addr: SocketAddr) -> (String, u16) {
        (addr.ip().to_string(), addr.port())
    }
}
