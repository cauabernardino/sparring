//! Plays a scenario's actions on one connection.

mod fix;

use std::{
    io::{self, Read},
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};

use bytes::{Buf, BytesMut};
use socket2::SockRef;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{mpsc, oneshot},
    time::{self, Instant},
};
use tracing::{debug, info, trace};

use crate::{
    bytes_fmt::{first_difference, hex, mismatch},
    duration::format_duration,
    report::{
        ActionKind, ActionResult, ConnectionResult, Detail, DetailKind, RunOutcome, Status, Warning,
    },
    run::RunEnd,
    scenario::{Action, Protocol, RecvBody, Scenario, SendBody},
};

/// Most leftover bytes read when checking for data nothing expected.
const LEFTOVER_LIMIT: usize = 64 * 1024;

#[derive(Clone)]
struct Outcome {
    status: Status,
    detail: Option<Detail>,
}

impl Outcome {
    /// The client closed or reset the connection while an action read.
    fn client_gone(&self) -> bool {
        self.detail
            .as_ref()
            .is_some_and(|detail| detail.kind == DetailKind::Closed)
    }

    fn passed() -> Outcome {
        Outcome {
            status: Status::Passed,
            detail: None,
        }
    }

    fn with(status: Status, kind: DetailKind, text: impl Into<String>) -> Outcome {
        Outcome {
            status,
            detail: Some(Detail::new(kind, text)),
        }
    }
}

/// The socket of a reconnect, and the address of the client.
pub(crate) type NewConnection = (TcpStream, SocketAddr);

/// A conversation sends one of these to the accept loop when it waits for
/// its client to connect again. The accept loop sends the next socket on it.
pub(crate) type ReconnectRequest = oneshot::Sender<NewConnection>;

/// How a connection's actions ended.
enum Ending {
    /// Every action passed.
    Completed,
    /// Every action passed and the last one saw the client close.
    ClientClosed,
    /// An action didn't pass; the rest were skipped.
    Stopped,
}

/// Runs every action in order, stopping at the first failure or when the run
/// ends, then closes the connection unless the client already did.
pub(crate) async fn play(
    scenario: Arc<Scenario>,
    label: String,
    number: usize,
    stream: TcpStream,
    run_started: Instant,
    end: RunEnd,
    reconnect_requests: mpsc::UnboundedSender<ReconnectRequest>,
) -> ConnectionResult {
    let peer = stream.peer_addr().ok();
    let mut connection = Connection {
        stream,
        buffer: BytesMut::with_capacity(8 * 1024),
        label,
        run_started,
        end,
        reconnect_requests,
        pending_reconnect: None,
    };
    // Kept outside the action futures: a run that ends mid-action drops the
    // future, and the session traffic must survive it for the report.
    let mut fix = match &scenario.protocol {
        Protocol::Raw => None,
        Protocol::Fix(setup) => Some(fix::FixConnection::new(setup, run_started)),
    };

    let (actions, ending) = connection
        .play_actions(&scenario.actions, fix.as_mut())
        .await;
    let mut warnings = Vec::new();
    match ending {
        Ending::ClientClosed => {}
        Ending::Completed => {
            warnings.extend(match fix.as_mut() {
                Some(fix) => connection.leftover_fix(fix),
                None => connection.leftover(),
            });
            connection.close().await;
        }
        Ending::Stopped => connection.close().await,
    }
    info!("{} ended", connection.label);

    ConnectionResult {
        number,
        peer,
        actions,
        warnings,
        session: fix
            .map(fix::FixConnection::into_session_log)
            .unwrap_or_default(),
    }
}

/// Results for the actions from `from` on, skipped because of `stopped_by`.
fn skipped<'a>(
    actions: &'a [Action],
    from: usize,
    stopped_by: &Outcome,
    run_started: Instant,
) -> impl Iterator<Item = ActionResult> + 'a {
    let skipped = Outcome {
        status: Status::Skipped,
        detail: Some(skip_reason(stopped_by.detail.as_ref())),
    };
    let at = run_started.elapsed();
    actions
        .iter()
        .enumerate()
        .skip(from)
        .map(move |(index, action)| result(index, action, &skipped, at, Duration::ZERO))
}

/// Why the actions after one that didn't pass are skipped.
fn skip_reason(failure: Option<&Detail>) -> Detail {
    match failure.map(|detail| detail.kind) {
        Some(DetailKind::RunTimeout) => Detail::new(DetailKind::RunTimeout, "run timed out"),
        Some(DetailKind::RunStopped) => Detail::new(DetailKind::RunStopped, "run stopped"),
        _ => Detail::new(
            DetailKind::PreviousFailure,
            "skipped after an earlier failure",
        ),
    }
}

/// A FIX body in a raw scenario: loading only builds them for FIX protocols.
fn needs_fix(action: &Action) -> Outcome {
    Outcome::with(
        Status::Error,
        DetailKind::Io,
        format!("{action} needs a FIX protocol"),
    )
}

fn interrupted(outcome: RunOutcome, action: &Action) -> Outcome {
    match outcome {
        RunOutcome::TimedOut => Outcome::with(
            Status::Failed,
            DetailKind::RunTimeout,
            format!("run timed out during {action}"),
        ),
        RunOutcome::Stopped | RunOutcome::Finished => {
            Outcome::with(Status::Skipped, DetailKind::RunStopped, "run stopped")
        }
    }
}

fn result(
    index: usize,
    action: &Action,
    outcome: &Outcome,
    started: Duration,
    duration: Duration,
) -> ActionResult {
    let (kind, message) = match action {
        Action::Send { name, .. } => (ActionKind::Send, Some(name.clone())),
        Action::Recv { name, .. } => (ActionKind::Recv, Some(name.clone())),
        Action::Pause(_) => (ActionKind::Pause, None),
        Action::Close => (ActionKind::Close, None),
        Action::ExpectClose { .. } => (ActionKind::ExpectClose, None),
        Action::ExpectReconnect { .. } => (ActionKind::ExpectReconnect, None),
    };
    ActionResult {
        index: index + 1,
        kind,
        message,
        status: outcome.status,
        started,
        duration,
        detail: outcome.detail.clone(),
    }
}

struct Connection {
    stream: TcpStream,
    /// Bytes received and not yet consumed by an action.
    buffer: BytesMut,
    /// `orders connection 2`, for logs and warnings.
    label: String,
    run_started: Instant,
    end: RunEnd,
    /// Tells the accept loop that the next socket is for this conversation.
    reconnect_requests: mpsc::UnboundedSender<ReconnectRequest>,
    /// Gets the socket of a reconnect after the accept loop sends it.
    pending_reconnect: Option<oneshot::Receiver<NewConnection>>,
}

impl Connection {
    /// Plays `actions` until one doesn't pass or the run ends, recording a
    /// result for each, skipped ones included.
    async fn play_actions(
        &mut self,
        actions: &[Action],
        mut fix: Option<&mut fix::FixConnection>,
    ) -> (Vec<ActionResult>, Ending) {
        let (run_started, end) = (self.run_started, self.end.clone());
        let mut results = Vec::with_capacity(actions.len());
        for (index, action) in actions.iter().enumerate() {
            let started = Instant::now();
            let outcome = tokio::select! {
                biased;
                outcome = end.wait() => interrupted(outcome, action),
                outcome = self.perform(&actions[index..], fix.as_deref_mut()) => outcome,
            };
            debug!("{}: {action} {}", self.label, outcome.status.as_str());
            results.push(result(
                index,
                action,
                &outcome,
                started - run_started,
                started.elapsed(),
            ));

            if outcome.status != Status::Passed {
                results.extend(skipped(actions, index + 1, &outcome, run_started));
                return (results, Ending::Stopped);
            }
        }
        // Only `expect_reconnect` may follow `expect_close` (the parser
        // checks it), so the last action tells whether the client closed.
        let ending = match actions.last() {
            Some(Action::ExpectClose { .. }) => Ending::ClientClosed,
            _ => Ending::Completed,
        };
        (results, ending)
    }

    /// Performs the first of `upcoming`, the actions still to play; `fix` is
    /// the FIX state when the scenario has one.
    async fn perform(
        &mut self,
        upcoming: &[Action],
        fix: Option<&mut fix::FixConnection>,
    ) -> Outcome {
        let Some(action) = upcoming.first() else {
            return Outcome::passed();
        };
        // The client can connect again as soon as the old connection ends,
        // so the accept loop must know before then.
        if matches!(upcoming.get(1), Some(Action::ExpectReconnect { .. })) {
            self.pending_reconnect = Some(self.wait_for_reconnect());
        }
        match action {
            Action::Send { body, drop, .. } => match (body, fix) {
                (SendBody::Raw(bytes), Some(fix)) => self.send_raw_fix(fix, bytes).await,
                (SendBody::Raw(bytes), None) => self.send(bytes).await,
                (SendBody::Fix(outgoing), Some(fix)) => self.send_fix(fix, outgoing, *drop).await,
                (SendBody::Fix(_), None) => needs_fix(action),
            },
            Action::Recv {
                body,
                timeout,
                capture,
                ..
            } => match (body, fix) {
                (RecvBody::Raw(bytes), _) => self.recv(bytes, *timeout).await,
                (RecvBody::Fix(expected), Some(fix)) => {
                    self.recv_fix(fix, upcoming, expected, *timeout, capture.as_deref())
                        .await
                }
                (RecvBody::Fix(_), None) => needs_fix(action),
            },
            Action::Pause(duration) => match fix {
                Some(fix) => self.pause_fix(fix, upcoming, *duration).await,
                None => {
                    time::sleep(*duration).await;
                    Outcome::passed()
                }
            },
            // Closing happens once the actions are over, after the leftover
            // check, or when `expect_reconnect` starts.
            Action::Close => Outcome::passed(),
            Action::ExpectClose { timeout } => match fix {
                Some(fix) => self.expect_close_fix(fix, upcoming, *timeout).await,
                None => self.expect_close(*timeout).await,
            },
            Action::ExpectReconnect { timeout } => self.expect_reconnect(fix, *timeout).await,
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Outcome {
        match self.write(bytes).await {
            Ok(()) => Outcome::passed(),
            Err(outcome) => outcome,
        }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), Outcome> {
        trace!("send {}", hex(bytes));
        let written = async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        };
        written
            .await
            .map_err(|err| Outcome::with(Status::Error, DetailKind::Io, err.to_string()))
    }

    async fn recv(&mut self, expected: &[u8], timeout: Duration) -> Outcome {
        match time::timeout(timeout, self.read_expected(expected)).await {
            Ok(outcome) => outcome,
            Err(_) => Outcome::with(
                Status::Failed,
                DetailKind::Timeout,
                format!(
                    "no complete message within {}{}",
                    format_duration(timeout),
                    self.received_so_far()
                ),
            ),
        }
    }

    /// Reads until the buffer holds `expected`, failing as soon as the bytes
    /// received so far diverge from it.
    async fn read_expected(&mut self, expected: &[u8]) -> Outcome {
        loop {
            if let Some(at) = first_difference(expected, &self.buffer) {
                return Outcome::with(
                    Status::Failed,
                    DetailKind::Mismatch,
                    format!(
                        "mismatch at byte {at} of {}\n{}",
                        expected.len(),
                        mismatch(expected, &self.buffer, at)
                    ),
                );
            }
            if self.buffer.len() >= expected.len() {
                trace!("recv {}", hex(expected));
                self.buffer.advance(expected.len());
                return Outcome::passed();
            }

            if let Err(outcome) = self.fill().await {
                return outcome;
            }
        }
    }

    /// Reads more bytes into the buffer; the client closing or resetting the
    /// connection fails the action waiting for them.
    async fn fill(&mut self) -> Result<(), Outcome> {
        match self.stream.read_buf(&mut self.buffer).await {
            Ok(0) => Err(Outcome::with(
                Status::Failed,
                DetailKind::Closed,
                format!("client closed the connection{}", self.received_so_far()),
            )),
            Ok(_) => Ok(()),
            Err(err) if is_reset(&err) => Err(Outcome::with(
                Status::Failed,
                DetailKind::Closed,
                format!("client reset the connection{}", self.received_so_far()),
            )),
            Err(err) => Err(Outcome::with(
                Status::Error,
                DetailKind::Io,
                err.to_string(),
            )),
        }
    }

    async fn expect_close(&mut self, timeout: Duration) -> Outcome {
        if self.buffer.is_empty() {
            match time::timeout(timeout, self.stream.read_buf(&mut self.buffer)).await {
                Ok(Ok(0)) => return Outcome::passed(),
                Ok(Ok(_)) => {}
                Ok(Err(err)) if is_reset(&err) => {
                    return Outcome::with(
                        Status::Passed,
                        DetailKind::Note,
                        "client reset the connection instead of closing it normally",
                    );
                }
                Ok(Err(err)) => {
                    return Outcome::with(Status::Error, DetailKind::Io, err.to_string());
                }
                Err(_) => {
                    return Outcome::with(
                        Status::Failed,
                        DetailKind::Timeout,
                        format!(
                            "client did not close the connection within {}",
                            format_duration(timeout)
                        ),
                    );
                }
            }
        }
        Outcome::with(
            Status::Failed,
            DetailKind::UnexpectedData,
            format!(
                "expected the client to close, but it sent {} bytes\n  received: {}",
                self.buffer.len(),
                hex(&self.buffer)
            ),
        )
    }

    /// Asks the accept loop for the next socket.
    fn wait_for_reconnect(&self) -> oneshot::Receiver<NewConnection> {
        let (request, waiting) = oneshot::channel();
        // A closed loop drops the request, and the wait sees that.
        let _ = self.reconnect_requests.send(request);
        waiting
    }

    /// Ends the old connection and continues the conversation on the next
    /// one. Unread data of the old connection goes with it.
    async fn expect_reconnect(
        &mut self,
        fix: Option<&mut fix::FixConnection>,
        timeout: Duration,
    ) -> Outcome {
        self.close().await;
        let waiting = match self.pending_reconnect.take() {
            Some(waiting) => waiting,
            None => self.wait_for_reconnect(),
        };
        match time::timeout(timeout, waiting).await {
            Ok(Ok((stream, peer))) => {
                info!("{} reconnected from {peer}", self.label);
                self.stream = stream;
                if let Some(fix) = fix {
                    fix.reconnected();
                }
                Outcome::with(
                    Status::Passed,
                    DetailKind::Note,
                    format!("client reconnected from {peer}"),
                )
            }
            Ok(Err(_)) => Outcome::with(Status::Skipped, DetailKind::RunStopped, "run stopped"),
            Err(_) => Outcome::with(
                Status::Failed,
                DetailKind::Timeout,
                format!(
                    "client did not reconnect within {}",
                    format_duration(timeout)
                ),
            ),
        }
    }

    /// Bytes the client sent that no action consumed, counting only what has
    /// arrived already: nothing waits for more.
    fn leftover(&mut self) -> Option<Warning> {
        self.read_available();
        let label = &self.label;
        (!self.buffer.is_empty()).then(|| {
            Warning::with_detail(
                format!(
                    "{label}: unexpected data after last action: {} bytes",
                    self.buffer.len()
                ),
                format!("  received: {}", hex(&self.buffer)),
            )
        })
    }

    /// Reads whatever the kernel already holds, without waiting. Goes to the
    /// socket directly: tokio's `try_read` answers from cached readiness and can
    /// report "nothing yet" for bytes that have in fact arrived.
    fn read_available(&mut self) {
        let socket = SockRef::from(&self.stream);
        let mut chunk = [0u8; 4096];
        while self.buffer.len() < LEFTOVER_LIMIT {
            match (&*socket).read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
            }
        }
    }

    /// Discards unread data first, so the client sees a normal close rather
    /// than a reset, then shuts down the write side.
    async fn close(&mut self) {
        self.read_available();
        self.buffer.clear();
        let _ = self.stream.shutdown().await;
    }

    fn received_so_far(&self) -> String {
        if self.buffer.is_empty() {
            String::new()
        } else {
            format!(
                "\n  received so far ({} bytes): {}",
                self.buffer.len(),
                hex(&self.buffer)
            )
        }
    }
}

fn is_reset(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
    )
}
