//! Runs: binding one listener per scenario, accepting the expected clients,
//! and ending when every scenario is done, on timeout, or when stopped.

use std::{
    collections::HashSet,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::{JoinError, JoinHandle, JoinSet},
    time::{self, Instant},
};
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::{
    engine,
    report::{ConnectionResult, Report, RunOutcome, ScenarioFailure, ScenarioResult},
    scenario::{Scenario, ScenarioError, is_identifier},
};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// A run in progress. Every listener is bound by the time it exists.
///
/// Dropping it without awaiting [`Run::finished`] stops the run and discards
/// the report.
#[derive(Debug)]
pub struct Run {
    addresses: Vec<(String, SocketAddr)>,
    task: JoinHandle<Report>,
    stop_on_drop: StopOnDrop,
}

/// Stops the run when the `Run` is dropped without being awaited. Once the run
/// has ended, stopping it changes nothing.
#[derive(Debug)]
struct StopOnDrop(RunEnd);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.trigger(RunOutcome::Stopped);
    }
}

#[derive(Debug)]
pub struct RunBuilder {
    scenarios: Vec<(Scenario, Option<u16>)>,
    host: IpAddr,
    timeout: Duration,
}

/// Where a scenario comes from: a file loaded when it's added, or a scenario
/// already loaded.
#[derive(Debug)]
pub enum ScenarioSource {
    File(PathBuf),
    Loaded(Scenario),
}

/// Asks a run to end early. Cloneable, and has no effect once the run ended.
#[derive(Debug, Clone)]
pub struct StopHandle {
    end: RunEnd,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("a run needs at least one scenario")]
    NoScenarios,
    #[error("an inline scenario has no name; add a 'name:' key or call Scenario::named")]
    MissingName,
    #[error(
        "scenario name '{0}' must start with a letter and use only letters, digits, '_' and '-' (max 64)"
    )]
    InvalidName(String),
    #[error("two scenarios are named '{0}'; scenario names must be unique in a run")]
    DuplicateName(String),
    #[error("the run timeout must be greater than zero")]
    ZeroTimeout,
    #[error("scenario '{scenario}' cannot listen on {addr}: {source}")]
    Bind {
        scenario: String,
        addr: SocketAddr,
        #[source]
        source: io::Error,
    },
}

impl Run {
    pub fn builder() -> RunBuilder {
        RunBuilder {
            scenarios: Vec::new(),
            host: IpAddr::V4(Ipv4Addr::LOCALHOST),
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// The address a scenario listens on.
    pub fn address(&self, scenario: &str) -> Option<SocketAddr> {
        self.addresses
            .iter()
            .find(|(name, _)| name == scenario)
            .map(|(_, addr)| *addr)
    }

    /// Every scenario's name and address, in the order they were added.
    pub fn addresses(&self) -> impl Iterator<Item = (&str, SocketAddr)> {
        self.addresses
            .iter()
            .map(|(name, addr)| (name.as_str(), *addr))
    }

    pub fn stop_handle(&self) -> StopHandle {
        StopHandle {
            end: self.stop_on_drop.0.clone(),
        }
    }

    /// Waits for the run to end and returns its report.
    pub async fn finished(self) -> Report {
        let Run {
            task, stop_on_drop, ..
        } = self;
        let report = joined(task.await).unwrap_or_else(|| Report {
            // Only when the runtime is shutting down under the run.
            outcome: RunOutcome::Stopped,
            duration: Duration::ZERO,
            scenarios: Vec::new(),
        });
        drop(stop_on_drop);
        report
    }
}

impl StopHandle {
    pub fn stop(&self) {
        self.end.trigger(RunOutcome::Stopped);
    }
}

impl RunBuilder {
    /// Adds a scenario listening on a free port.
    pub fn scenario(self, source: impl Into<ScenarioSource>) -> Result<RunBuilder, ScenarioError> {
        self.add(source.into(), None)
    }

    /// Adds a scenario listening on a fixed port.
    pub fn scenario_on(
        self,
        source: impl Into<ScenarioSource>,
        port: u16,
    ) -> Result<RunBuilder, ScenarioError> {
        self.add(source.into(), Some(port))
    }

    /// The local interface every scenario listens on. Default `127.0.0.1`.
    #[must_use]
    pub fn host(mut self, host: IpAddr) -> RunBuilder {
        self.host = host;
        self
    }

    /// How long the run may take before it ends as timed out. Default 60 s.
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> RunBuilder {
        self.timeout = timeout;
        self
    }

    /// Binds every scenario's listener and starts accepting clients. Returns
    /// once all addresses are known.
    pub async fn start(self) -> Result<Run, StartError> {
        if self.timeout.is_zero() {
            return Err(StartError::ZeroTimeout);
        }
        let names = self.scenario_names()?;

        // Binding stops at the first failure; listeners bound so far are
        // released when `bound` is dropped.
        let mut bound = Vec::with_capacity(self.scenarios.len());
        for ((scenario, port), name) in self.scenarios.into_iter().zip(names) {
            bound.push(
                Bound::new(
                    scenario,
                    name,
                    SocketAddr::new(self.host, port.unwrap_or(0)),
                )
                .await?,
            );
        }

        let addresses = bound.iter().map(|b| (b.name.clone(), b.addr)).collect();
        let end = RunEnd::default();
        let task = tokio::spawn(drive(bound, self.timeout, end.clone()));
        Ok(Run {
            addresses,
            task,
            stop_on_drop: StopOnDrop(end),
        })
    }

    /// Every scenario's name, checked to be present, valid and unique.
    fn scenario_names(&self) -> Result<Vec<String>, StartError> {
        if self.scenarios.is_empty() {
            return Err(StartError::NoScenarios);
        }
        let mut seen = HashSet::new();
        self.scenarios
            .iter()
            .map(|(scenario, _)| {
                let name = scenario.name().ok_or(StartError::MissingName)?;
                if !is_identifier(name) {
                    return Err(StartError::InvalidName(name.to_owned()));
                }
                if !seen.insert(name) {
                    return Err(StartError::DuplicateName(name.to_owned()));
                }
                Ok(name.to_owned())
            })
            .collect()
    }

    fn add(
        mut self,
        source: ScenarioSource,
        port: Option<u16>,
    ) -> Result<RunBuilder, ScenarioError> {
        let scenario = match source {
            ScenarioSource::File(path) => Scenario::from_file(path)?,
            ScenarioSource::Loaded(scenario) => scenario,
        };
        self.scenarios.push((scenario, port));
        Ok(self)
    }
}

impl From<Scenario> for ScenarioSource {
    fn from(scenario: Scenario) -> Self {
        ScenarioSource::Loaded(scenario)
    }
}

impl From<PathBuf> for ScenarioSource {
    fn from(path: PathBuf) -> Self {
        ScenarioSource::File(path)
    }
}

impl From<&Path> for ScenarioSource {
    fn from(path: &Path) -> Self {
        ScenarioSource::File(path.to_owned())
    }
}

impl From<&str> for ScenarioSource {
    fn from(path: &str) -> Self {
        ScenarioSource::File(path.into())
    }
}

impl From<String> for ScenarioSource {
    fn from(path: String) -> Self {
        ScenarioSource::File(path.into())
    }
}

/// How a run ends: the first reason recorded wins, then everyone waiting is woken.
#[derive(Debug, Clone, Default)]
pub(crate) struct RunEnd {
    token: CancellationToken,
    outcome: Arc<OnceLock<RunOutcome>>,
}

impl RunEnd {
    pub(crate) fn trigger(&self, outcome: RunOutcome) {
        let _ = self.outcome.set(outcome);
        self.token.cancel();
    }

    pub(crate) async fn wait(&self) -> RunOutcome {
        self.token.cancelled().await;
        self.outcome()
    }

    /// The recorded outcome. It is always set before the token is cancelled;
    /// "stopped" is only a fallback for a run read before it ended.
    fn outcome(&self) -> RunOutcome {
        self.outcome.get().copied().unwrap_or(RunOutcome::Stopped)
    }
}

/// A finished task's value. A panic inside sparring's own tasks is a bug and is
/// re-raised here; `None` means the task was cancelled because the runtime is
/// shutting down.
fn joined<T>(result: Result<T, JoinError>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(err) => match err.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => None,
        },
    }
}

struct Bound {
    scenario: Arc<Scenario>,
    name: String,
    addr: SocketAddr,
    listener: TcpListener,
}

impl Bound {
    /// Listens on `addr` for `scenario`; port 0 picks a free one.
    async fn new(scenario: Scenario, name: String, addr: SocketAddr) -> Result<Bound, StartError> {
        let bind_error = |source| StartError::Bind {
            scenario: name.clone(),
            addr,
            source,
        };
        let listener = TcpListener::bind(addr).await.map_err(bind_error)?;
        let addr = listener.local_addr().map_err(bind_error)?;
        debug!("{name} listening on {addr}");
        Ok(Bound {
            scenario: Arc::new(scenario),
            name,
            addr,
            listener,
        })
    }
}

async fn drive(bound: Vec<Bound>, timeout: Duration, end: RunEnd) -> Report {
    let started = Instant::now();
    let unfinished = Arc::new(AtomicUsize::new(bound.len()));
    let serving: Vec<_> = bound
        .into_iter()
        .map(|b| tokio::spawn(serve(b, started, end.clone(), unfinished.clone())))
        .collect();

    tokio::select! {
        () = time::sleep(timeout) => {
            info!("run timed out");
            end.trigger(RunOutcome::TimedOut);
        }
        _ = end.wait() => {}
    }

    let mut scenarios = Vec::with_capacity(serving.len());
    for task in serving {
        scenarios.extend(joined(task.await));
    }
    Report {
        outcome: end.outcome(),
        duration: started.elapsed(),
        scenarios,
    }
}

/// Accepts clients for one scenario until the run ends. Connections beyond the
/// expected count are closed and reported; when the expected ones have all
/// ended, the scenario counts as finished, and the last scenario to finish ends
/// the run.
async fn serve(
    bound: Bound,
    started: Instant,
    end: RunEnd,
    unfinished: Arc<AtomicUsize>,
) -> ScenarioResult {
    let Bound {
        scenario,
        name,
        addr,
        listener,
    } = bound;
    let (reconnect_requests, waits) = mpsc::unbounded_channel();
    let mut server = Server {
        expected: scenario.connections.get(),
        scenario,
        name,
        addr,
        started,
        end,
        playing: JoinSet::new(),
        accepted: 0,
        connections: Vec::new(),
        unexpected: Vec::new(),
        reconnect_requests,
        waits,
        waiting: None,
    };

    loop {
        // Accepts first, so a connection already waiting when the run ends is
        // still counted (and reported if it's an extra one).
        tokio::select! {
            biased;
            accept = listener.accept() => match accept {
                Ok((stream, peer)) => server.admit(stream, peer),
                Err(err) => {
                    if server.pause_after_failed_accept(&err).await.is_break() {
                        break;
                    }
                }
            },
            Some(result) = server.playing.join_next() => {
                server.record(result);
                if server.all_ended() && unfinished.fetch_sub(1, Ordering::SeqCst) == 1 {
                    server.end.trigger(RunOutcome::Finished);
                }
            }
            _ = server.end.wait() => break,
        }
    }
    drop(listener);
    server.finish().await
}

/// One scenario's accepted clients and what became of them.
struct Server {
    scenario: Arc<Scenario>,
    name: String,
    addr: SocketAddr,
    expected: usize,
    started: Instant,
    end: RunEnd,
    playing: JoinSet<ConnectionResult>,
    accepted: usize,
    connections: Vec<ConnectionResult>,
    unexpected: Vec<ScenarioFailure>,
    /// Each conversation gets a sender, to wait for its client to reconnect.
    reconnect_requests: mpsc::UnboundedSender<engine::ReconnectRequest>,
    waits: mpsc::UnboundedReceiver<engine::ReconnectRequest>,
    /// The conversation that waits for its client to connect again.
    waiting: Option<engine::ReconnectRequest>,
}

impl Server {
    /// Gives a reconnect to its conversation. Plays the scenario on an
    /// expected connection; closes and records an extra one.
    fn admit(&mut self, stream: TcpStream, peer: SocketAddr) {
        let Err(stream) = self.hand_over(stream, peer) else {
            return;
        };
        self.accepted += 1;
        let name = &self.name;
        if self.accepted > self.expected {
            warn!(
                "{name}: unexpected connection #{} from {peer}, closing it",
                self.accepted
            );
            drop(stream);
            self.unexpected.push(ScenarioFailure::UnexpectedConnection {
                number: self.accepted,
                peer: Some(peer),
            });
            return;
        }
        let label = format!("{name} connection {}", self.accepted);
        info!("{label} accepted from {peer}");
        self.playing.spawn(engine::play(
            self.scenario.clone(),
            label,
            self.accepted,
            stream,
            self.started,
            self.end.clone(),
            self.reconnect_requests.clone(),
        ));
    }

    /// Gives `stream` to the conversation that waits for a reconnect, if one
    /// does. Returns it otherwise, also when that conversation has ended.
    fn hand_over(&mut self, stream: TcpStream, peer: SocketAddr) -> Result<(), TcpStream> {
        while let Ok(wait) = self.waits.try_recv() {
            self.waiting = Some(wait);
        }
        match self.waiting.take() {
            Some(waiting) => waiting.send((stream, peer)).map_err(|(stream, _)| stream),
            None => Err(stream),
        }
    }

    /// Waits a moment after a failed accept, but never past the end of the
    /// run: accepts are polled first, so a persistent error must not hide it.
    async fn pause_after_failed_accept(&self, err: &io::Error) -> ControlFlow<()> {
        warn!("{}: accepting a connection failed: {err}", self.name);
        tokio::select! {
            () = time::sleep(Duration::from_millis(100)) => ControlFlow::Continue(()),
            _ = self.end.wait() => ControlFlow::Break(()),
        }
    }

    fn record(&mut self, ended: Result<ConnectionResult, JoinError>) {
        self.connections.extend(joined(ended));
    }

    /// Whether every expected connection has played its scenario.
    fn all_ended(&self) -> bool {
        self.connections.len() == self.expected
    }

    /// Waits for the connections still playing and builds the result.
    async fn finish(mut self) -> ScenarioResult {
        while let Some(result) = self.playing.join_next().await {
            self.connections.extend(joined(result));
        }
        self.connections.sort_by_key(|c| c.number);

        let mut failures: Vec<_> = (self.accepted.min(self.expected) + 1..=self.expected)
            .map(|connection| ScenarioFailure::NeverConnected {
                connection,
                of: self.expected,
            })
            .collect();
        failures.extend(self.unexpected);

        ScenarioResult {
            warnings: self.scenario.warnings().to_vec(),
            name: self.name,
            address: self.addr,
            connections: self.connections,
            failures,
            expected_connections: self.expected,
        }
    }
}
