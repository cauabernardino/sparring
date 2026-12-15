//! The result of a run: what every connection did, as data, a readable summary
//! (`Display`) and JUnit XML.

use std::{fmt, fs, io, net::SocketAddr, path::Path, time::Duration};

use crate::junit;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub outcome: RunOutcome,
    pub duration: Duration,
    pub scenarios: Vec<ScenarioResult>,
}

/// How the run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// Every scenario had all its connections, and each of them ended.
    Finished,
    /// The run timeout expired first.
    TimedOut,
    /// Stopped by the embedder, or by Ctrl-C / SIGTERM in the CLI.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioResult {
    pub name: String,
    pub address: SocketAddr,
    /// Expected connections that arrived, in accept order.
    pub connections: Vec<ConnectionResult>,
    pub failures: Vec<ScenarioFailure>,
    /// Load-time warnings.
    pub warnings: Vec<Warning>,
    /// How many connections the scenario expected.
    pub expected_connections: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScenarioFailure {
    /// Connection `connection` of `of` never arrived before the run ended.
    NeverConnected { connection: usize, of: usize },
    /// A connection beyond the expected count; `number` is its accept order.
    UnexpectedConnection {
        number: usize,
        peer: Option<SocketAddr>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionResult {
    /// 1-based accept order within the scenario.
    pub number: usize,
    pub peer: Option<SocketAddr>,
    /// Every action of the scenario, in order.
    pub actions: Vec<ActionResult>,
    pub warnings: Vec<Warning>,
    /// Messages the FIX session handled by itself, in order. Not assertions.
    pub session: Vec<SessionMessage>,
}

/// A message the session received and answered, or sent by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMessage {
    /// Offset from the start of the run.
    pub started: Duration,
    pub direction: Direction,
    /// Message type by dictionary name, e.g. `Heartbeat`.
    pub message: String,
    /// The message as one line, `|` standing for SOH.
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From the client.
    In,
    /// From sparring.
    Out,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionResult {
    /// 1-based position in the scenario.
    pub index: usize,
    pub kind: ActionKind,
    /// The message, for `send` and `recv`.
    pub message: Option<String>,
    pub status: Status,
    /// Offset from the start of the run.
    pub started: Duration,
    pub duration: Duration,
    pub detail: Option<Detail>,
}

/// The kind of an action. New kinds can come in any release, so a `match`
/// on it needs a `_` arm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActionKind {
    Send,
    Recv,
    Pause,
    Close,
    ExpectClose,
    ExpectReconnect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Passed,
    /// The client didn't behave as the scenario expects.
    Failed,
    /// sparring couldn't perform the action.
    Error,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub kind: DetailKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    Mismatch,
    Timeout,
    Closed,
    UnexpectedData,
    RunTimeout,
    RunStopped,
    PreviousFailure,
    Io,
    /// A passing action with something worth knowing, e.g. a reset instead of a close.
    Note,
    /// Bytes that can't be read as a message of the protocol.
    Garbled,
    /// A header the session rejects: sequence number, CompIDs, BeginString.
    Session,
    /// A template reads a field its captured message doesn't have.
    Template,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub message: String,
    /// Extra lines, e.g. a hex dump.
    pub detail: Option<String>,
}

impl Report {
    /// No scenario failures, no failed or errored action, and no skipped assertion.
    pub fn passed(&self) -> bool {
        self.scenarios.iter().all(|scenario| {
            scenario.failures.is_empty()
                && scenario.connections.iter().all(|connection| {
                    connection.actions.iter().all(|action| match action.status {
                        Status::Passed => true,
                        Status::Skipped => !action.kind.is_assertion(),
                        Status::Failed | Status::Error => false,
                    })
                })
        })
    }

    /// Every warning in the run: load-time ones first, then per connection.
    pub fn warnings(&self) -> impl Iterator<Item = &Warning> {
        self.scenarios.iter().flat_map(|scenario| {
            scenario
                .warnings
                .iter()
                .chain(scenario.connections.iter().flat_map(|c| &c.warnings))
        })
    }

    pub fn junit(&self) -> String {
        junit::render(self)
    }

    pub fn write_junit(&self, path: impl AsRef<Path>) -> io::Result<()> {
        fs::write(path, self.junit())
    }
}

impl ScenarioResult {
    /// Suite name for a connection: `orders`, or `orders (connection 2)` when
    /// the scenario expects several.
    pub(crate) fn suite_name(&self, connection: usize) -> String {
        if self.expected_connections > 1 {
            format!("{} (connection {connection})", self.name)
        } else {
            self.name.clone()
        }
    }
}

impl ActionKind {
    pub fn is_assertion(self) -> bool {
        matches!(
            self,
            ActionKind::Recv | ActionKind::ExpectClose | ActionKind::ExpectReconnect
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ActionKind::Send => "send",
            ActionKind::Recv => "recv",
            ActionKind::Pause => "pause",
            ActionKind::Close => "close",
            ActionKind::ExpectClose => "expect_close",
            ActionKind::ExpectReconnect => "expect_reconnect",
        }
    }
}

impl ActionResult {
    /// `#3 recv 'ping'`: the index keeps repeated messages apart.
    pub fn label(&self) -> String {
        match &self.message {
            Some(message) => format!("#{} {} '{message}'", self.index, self.kind.as_str()),
            None => format!("#{} {}", self.index, self.kind.as_str()),
        }
    }
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Error => "error",
            Status::Skipped => "skipped",
        }
    }
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::In => "in",
            Direction::Out => "out",
        }
    }
}

impl fmt::Display for SessionMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "session {}: {} {}",
            self.direction.as_str(),
            self.message,
            self.text
        )
    }
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            RunOutcome::Finished => "finished",
            RunOutcome::TimedOut => "timed_out",
            RunOutcome::Stopped => "stopped",
        }
    }
}

impl DetailKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DetailKind::Mismatch => "mismatch",
            DetailKind::Timeout => "timeout",
            DetailKind::Closed => "closed",
            DetailKind::UnexpectedData => "unexpected_data",
            DetailKind::RunTimeout => "run_timeout",
            DetailKind::RunStopped => "run_stopped",
            DetailKind::PreviousFailure => "previous_failure",
            DetailKind::Io => "io",
            DetailKind::Note => "note",
            DetailKind::Garbled => "garbled",
            DetailKind::Session => "session",
            DetailKind::Template => "template",
        }
    }
}

impl Detail {
    pub(crate) fn new(kind: DetailKind, text: impl Into<String>) -> Detail {
        Detail {
            kind,
            text: text.into(),
        }
    }
}

impl Warning {
    pub(crate) fn new(message: impl Into<String>) -> Warning {
        Warning {
            message: message.into(),
            detail: None,
        }
    }

    pub(crate) fn with_detail(message: impl Into<String>, detail: impl Into<String>) -> Warning {
        Warning {
            message: message.into(),
            detail: Some(detail.into()),
        }
    }
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        if let Some(detail) = &self.detail {
            write!(f, "\n{detail}")?;
        }
        Ok(())
    }
}

impl fmt::Display for ScenarioFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ScenarioFailure::NeverConnected { connection, of } => {
                write!(
                    f,
                    "client never connected (connection {connection} of {of})"
                )
            }
            ScenarioFailure::UnexpectedConnection { number, peer } => {
                write!(f, "unexpected connection #{number}")?;
                if let Some(peer) = peer {
                    write!(f, " from {peer}")?;
                }
                Ok(())
            }
        }
    }
}

/// A summary meant for terminals and assertion messages: one line per scenario
/// and connection, then every failure with its detail, then warnings.
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verdict = if self.passed() { "PASSED" } else { "FAILED" };
        let ending = match self.outcome {
            RunOutcome::Finished => "finished",
            RunOutcome::TimedOut => "timed out",
            RunOutcome::Stopped => "was stopped",
        };
        writeln!(
            f,
            "{verdict}: run {ending} after {:.3}s",
            self.duration.as_secs_f64()
        )?;

        for scenario in &self.scenarios {
            writeln!(f, "{} ({})", scenario.name, scenario.address)?;
            for connection in &scenario.connections {
                let failing: Vec<_> = connection
                    .actions
                    .iter()
                    .filter(|a| matches!(a.status, Status::Failed | Status::Error))
                    .collect();
                let assertions = connection.actions.iter().filter(|a| a.kind.is_assertion());
                let passed = assertions
                    .clone()
                    .filter(|a| a.status == Status::Passed)
                    .count();
                writeln!(
                    f,
                    "  connection {}: {passed}/{} assertions passed",
                    connection.number,
                    assertions.count()
                )?;
                for action in failing {
                    write!(f, "    {} {}", action.label(), action.status.as_str())?;
                    match &action.detail {
                        Some(detail) => writeln!(f, ": {}", indent(&detail.text, "      "))?,
                        None => writeln!(f)?,
                    }
                }
            }
            for failure in &scenario.failures {
                writeln!(f, "  {failure}")?;
            }
        }

        let warnings: Vec<_> = self.warnings().collect();
        if !warnings.is_empty() {
            writeln!(f, "warnings:")?;
            for warning in warnings {
                writeln!(f, "  {}", indent(&warning.to_string(), "  "))?;
            }
        }
        Ok(())
    }
}

/// Indents every line after the first, so multi-line details stay aligned.
fn indent(text: &str, prefix: &str) -> String {
    text.replace('\n', &format!("\n{prefix}"))
}
