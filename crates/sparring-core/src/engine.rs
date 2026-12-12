//! Plays a scenario's actions on one connection.

mod fix;

use std::{
    io::{self, Read},
    sync::Arc,
    time::Duration,
};

use bytes::{Buf, BytesMut};
use socket2::SockRef;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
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

struct Outcome {
    status: Status,
    detail: Option<Detail>,
}

impl Outcome {
    fn passed() -> Outcome {
        Outcome {
            status: Status::Passed,
            detail: None,
        }
    }

    fn with(status: Status, kind: DetailKind, text: impl Into<String>) -> Outcome {
        Outcome {
            status,
            detail: Some(Detail {
                kind,
                text: text.into(),
            }),
        }
    }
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
) -> ConnectionResult {
    let peer = stream.peer_addr().ok();
    let mut connection = Connection {
        stream,
        buffer: BytesMut::with_capacity(8 * 1024),
    };
    // Kept outside the action futures: a run that ends mid-action drops the
    // future, and the session traffic must survive it for the report.
    let mut fix = match &scenario.protocol {
        Protocol::Raw => None,
        Protocol::Fix(setup) => Some(fix::FixConnection::new(setup, run_started)),
    };
    let mut results = Vec::with_capacity(scenario.actions.len());
    let mut skip_reason = None;
    let mut client_closed = false;

    let mut actions = scenario.actions.iter().enumerate();
    for (index, action) in actions.by_ref() {
        let started = Instant::now();
        let outcome = tokio::select! {
            biased;
            outcome = end.wait() => interrupted(outcome, action),
            outcome = connection.perform(action, fix.as_mut()) => outcome,
        };
        debug!("{label}: {action} {}", outcome.status.as_str());
        results.push(result(
            index,
            action,
            &outcome,
            started - run_started,
            started.elapsed(),
        ));

        if outcome.status != Status::Passed {
            skip_reason = Some(match outcome.detail {
                Some(Detail {
                    kind: kind @ (DetailKind::RunTimeout | DetailKind::RunStopped),
                    ..
                }) => {
                    let text = if kind == DetailKind::RunTimeout {
                        "run timed out"
                    } else {
                        "run stopped"
                    };
                    Detail {
                        kind,
                        text: text.to_owned(),
                    }
                }
                _ => Detail {
                    kind: DetailKind::PreviousFailure,
                    text: "skipped after an earlier failure".to_owned(),
                },
            });
            break;
        }
        client_closed = matches!(action, Action::ExpectClose { .. });
    }

    if let Some(reason) = &skip_reason {
        for (index, action) in actions {
            let outcome = Outcome {
                status: Status::Skipped,
                detail: Some(reason.clone()),
            };
            results.push(result(
                index,
                action,
                &outcome,
                run_started.elapsed(),
                Duration::ZERO,
            ));
        }
    }

    let mut warnings = Vec::new();
    if skip_reason.is_none() && !client_closed {
        let leftover = match fix.as_mut() {
            Some(fix) => connection.leftover_fix(fix, &label),
            None => connection.leftover(&label),
        };
        warnings.extend(leftover);
    }
    if !client_closed {
        connection.close().await;
    }
    info!("{label} ended");

    ConnectionResult {
        number,
        peer,
        actions: results,
        warnings,
        session: fix
            .map(fix::FixConnection::into_session_log)
            .unwrap_or_default(),
    }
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
}

impl Connection {
    /// Performs one action; `fix` is the FIX state when the scenario has one.
    async fn perform(&mut self, action: &Action, fix: Option<&mut fix::FixConnection>) -> Outcome {
        match (action, fix) {
            (Action::Send { body, .. }, fix) => match (body, fix) {
                (SendBody::Raw(bytes), _) => self.send(bytes).await,
                (SendBody::Fix(outgoing), Some(fix)) => self.send_fix(fix, outgoing).await,
                (SendBody::Fix(_), None) => not_fix(action),
            },
            (
                Action::Recv {
                    body,
                    timeout,
                    capture,
                    ..
                },
                fix,
            ) => match (body, fix) {
                (RecvBody::Raw(bytes), _) => self.recv(bytes, *timeout).await,
                (RecvBody::Fix(expected), Some(fix)) => {
                    self.recv_fix(fix, expected, *timeout, capture.as_deref())
                        .await
                }
                (RecvBody::Fix(_), None) => not_fix(action),
            },
            (Action::Pause(duration), _) => {
                time::sleep(*duration).await;
                Outcome::passed()
            }
            // Closing happens once the actions are over, after the leftover check.
            (Action::Close, _) => Outcome::passed(),
            (Action::ExpectClose { timeout }, Some(fix)) => {
                self.expect_close_fix(fix, *timeout).await
            }
            (Action::ExpectClose { timeout }, None) => self.expect_close(*timeout).await,
        }
    }

    async fn send(&mut self, bytes: &[u8]) -> Outcome {
        trace!("send {}", hex(bytes));
        let written = async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        };
        match written.await {
            Ok(()) => Outcome::passed(),
            Err(err) => Outcome::with(Status::Error, DetailKind::Io, err.to_string()),
        }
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

    /// Bytes the client sent that no action consumed, counting only what has
    /// arrived already: nothing waits for more.
    fn leftover(&mut self, label: &str) -> Option<Warning> {
        self.read_available();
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

/// A FIX message in a raw scenario: loading never builds one.
fn not_fix(action: &Action) -> Outcome {
    Outcome::with(
        Status::Error,
        DetailKind::Io,
        format!("{action} needs a FIX protocol"),
    )
}

fn is_reset(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
    )
}
