//! FIX actions on one connection: decoding, the session and its timers,
//! matching, captures and templates.
//!
//! While an action waits (`recv`, `pause`, `expect_close`), the connection
//! reads all the time. The session checks and answers what arrives, and runs
//! its timers. Messages for the actions wait in an inbox, in arrival order.
//! A `send` only writes: it takes almost no time.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::Duration,
};

use bytes::{Bytes, BytesMut};
use tokio::time::{self, Instant};

use super::{Connection, Outcome};
use crate::{
    bytes_fmt::hex,
    codec::Codec,
    duration::format_duration,
    fix::{
        codec::{FixCodec, FixMessage, wire_text},
        dictionary::{Dictionary, FixVersion},
        heartbeat::{Due, Heartbeats},
        matcher::mismatch,
        session::{Reply, Session, outgoing},
        spec::{Expected, Outgoing, Value, fill},
    },
    report::{DetailKind, Direction, SessionMessage, Status, Warning},
    scenario::{Action, FixSetup, Heartbeat, RecvBody},
};

/// Per-connection FIX state.
pub(super) struct FixConnection {
    version: FixVersion,
    dictionary: Arc<Dictionary>,
    codec: FixCodec,
    session: Option<Session>,
    /// `session.heartbeat`; `Off` without a session.
    heartbeat: Heartbeat,
    heartbeats: Heartbeats,
    /// Messages for the actions, in arrival order.
    inbox: VecDeque<FixMessage>,
    /// How the client ended the connection, once it has.
    client_gone: Option<Outcome>,
    captures: HashMap<String, FixMessage>,
    run_started: Instant,
    session_log: Vec<SessionMessage>,
}

impl FixConnection {
    pub(super) fn new(setup: &FixSetup, run_started: Instant) -> FixConnection {
        FixConnection {
            version: setup.version,
            dictionary: Arc::clone(&setup.dictionary),
            codec: FixCodec::new(Arc::clone(&setup.dictionary)),
            session: setup
                .session
                .as_ref()
                .map(|config| Session::new(setup.version, config)),
            heartbeat: setup
                .session
                .as_ref()
                .map_or(Heartbeat::Off, |config| config.heartbeat),
            heartbeats: Heartbeats::default(),
            inbox: VecDeque::new(),
            client_gone: None,
            captures: HashMap::new(),
            run_started,
            session_log: Vec::new(),
        }
    }

    pub(super) fn into_session_log(self) -> Vec<SessionMessage> {
        self.session_log
    }

    /// Records session traffic; `text` is the message as it went over the wire.
    fn log(&mut self, direction: Direction, message: &FixMessage, text: String) {
        let msg_type = String::from_utf8_lossy(message.msg_type().unwrap_or_default());
        let name = self
            .dictionary
            .message_by_type(&msg_type)
            .map_or_else(|| msg_type.to_string(), |known| known.name.clone());
        self.session_log.push(SessionMessage {
            started: self.run_started.elapsed(),
            direction,
            message: name,
            text,
        });
    }

    /// Encodes a message that sparring sends. A Logon with a HeartBtInt
    /// starts the timers. A Logout stops them.
    fn encode_sent(&mut self, message: &FixMessage) -> BytesMut {
        let msg_type = message.msg_type().unwrap_or_default();
        if Session::is_logout(msg_type) {
            self.heartbeats.stop();
        } else if let Some(interval) =
            Session::heartbeat_interval(message).filter(|_| self.heartbeat == Heartbeat::On)
        {
            self.heartbeats.start(interval, Instant::now());
        }
        let mut bytes = BytesMut::new();
        self.codec.encode(message, &mut bytes);
        bytes
    }

    /// Whether the session answers messages of this type by itself.
    fn session_handles(&self, message: &FixMessage) -> bool {
        self.session.is_some() && Session::handles(message.msg_type().unwrap_or_default())
    }

    /// A value to send, with templates filled from the captures.
    fn fill_value(&self, value: &Value) -> Result<Bytes, Outcome> {
        let parts = match value {
            Value::Text(text) => return Ok(Bytes::copy_from_slice(text.as_bytes())),
            Value::Template(parts) => parts,
        };
        let lookup = |capture: &str, tag| self.captures.get(capture)?.get(tag);
        fill(parts, lookup).map(Bytes::from).map_err(|unfilled| {
            Outcome::with(
                Status::Failed,
                DetailKind::Template,
                format!(
                    "{} has no {}",
                    unfilled.capture,
                    self.dictionary.field_label(unfilled.tag)
                ),
            )
        })
    }

    /// Checks the header of a message when it arrives, and decides who gets it.
    /// The actions get it through the inbox. Or the session takes it, logs it
    /// and may answer it. A session message goes to the actions only when the
    /// assertion that reads it is a `recv` for its type. `upcoming` is the
    /// current action and the actions after it.
    fn route(
        &mut self,
        message: FixMessage,
        upcoming: &[Action],
    ) -> Result<Option<Reply>, Outcome> {
        self.heartbeats.received(Instant::now());
        let msg_type = message.msg_type().unwrap_or_default();
        if Session::is_logout(msg_type) {
            self.heartbeats.stop();
        }
        let Some(session) = self.session.as_mut() else {
            self.inbox.push_back(message);
            return Ok(None);
        };
        if let Err(problem) = session.receive(&message, &self.dictionary) {
            return Err(Outcome::with(
                Status::Failed,
                DetailKind::Session,
                format!("{problem}\n  received: {message}"),
            ));
        }

        // Each message in the inbox goes to one assertion before this one.
        let reader = upcoming
            .iter()
            .filter(|action| matches!(action, Action::Recv { .. } | Action::ExpectClose { .. }))
            .nth(self.inbox.len());
        let asked_for = matches!(
            reader,
            Some(Action::Recv { body: RecvBody::Fix(expected), .. })
                if expected.msg_type.as_bytes() == msg_type
        );
        if !Session::handles(msg_type) || asked_for {
            self.inbox.push_back(message);
            return Ok(None);
        }
        let reply = session.reply(&message);
        self.log(Direction::In, &message, message.to_string());
        Ok(reply)
    }

    /// Builds a message that the session sends by itself, and logs it as
    /// session traffic.
    fn session_bytes(&mut self, reply: Reply) -> BytesMut {
        let message = outgoing(
            self.version,
            reply.msg_type,
            reply.body,
            &self.dictionary,
            self.session.as_mut(),
        );
        let bytes = self.encode_sent(&message);
        self.log(Direction::Out, &message, wire_text(&bytes));
        bytes
    }
}

impl Connection {
    pub(super) async fn send_fix(
        &mut self,
        fix: &mut FixConnection,
        message: &Outgoing,
    ) -> Outcome {
        let fields = message
            .fields
            .iter()
            .map(|(tag, value)| Ok((*tag, fix.fill_value(value)?)))
            .collect::<Result<Vec<_>, Outcome>>();
        let fields = match fields {
            Ok(fields) => fields,
            Err(outcome) => return outcome,
        };
        let message = outgoing(
            fix.version,
            &message.msg_type,
            fields,
            &fix.dictionary,
            fix.session.as_mut(),
        );
        let bytes = fix.encode_sent(&message);
        self.send_raw_fix(fix, &bytes).await
    }

    /// Writes bytes as they are. They count as traffic for the timers.
    pub(super) async fn send_raw_fix(&mut self, fix: &mut FixConnection, bytes: &[u8]) -> Outcome {
        match self.write_fix(fix, bytes).await {
            Ok(()) => Outcome::passed(),
            Err(outcome) => outcome,
        }
    }

    pub(super) async fn recv_fix(
        &mut self,
        fix: &mut FixConnection,
        upcoming: &[Action],
        expected: &Expected,
        timeout: Duration,
        capture: Option<&str>,
    ) -> Outcome {
        let deadline = Instant::now() + timeout;
        let message = match self.wait_fix(fix, upcoming, deadline, true).await {
            Ok(Some(message)) => message,
            Ok(None) => {
                return Outcome::with(
                    Status::Failed,
                    DetailKind::Timeout,
                    format!(
                        "no {} within {}{}",
                        expected.name,
                        format_duration(timeout),
                        self.received_so_far()
                    ),
                );
            }
            Err(outcome) => return outcome,
        };
        if let Some(text) = mismatch(expected, &message, &fix.dictionary) {
            return Outcome::with(Status::Failed, DetailKind::Mismatch, text);
        }

        // A session message the scenario asked for: the session answers it
        // once it has passed.
        if let Some(reply) = fix
            .session
            .as_ref()
            .and_then(|session| session.reply(&message))
        {
            let bytes = fix.session_bytes(reply);
            if let Err(outcome) = self.write_fix(fix, &bytes).await {
                return outcome;
            }
        }
        if let Some(name) = capture {
            fix.captures.insert(name.to_owned(), message);
        }
        Outcome::passed()
    }

    pub(super) async fn pause_fix(
        &mut self,
        fix: &mut FixConnection,
        upcoming: &[Action],
        duration: Duration,
    ) -> Outcome {
        let deadline = Instant::now() + duration;
        match self.wait_fix(fix, upcoming, deadline, false).await {
            Ok(_) => Outcome::passed(),
            Err(outcome) => outcome,
        }
    }

    /// Waits for the client to close, answering session messages meanwhile.
    pub(super) async fn expect_close_fix(
        &mut self,
        fix: &mut FixConnection,
        upcoming: &[Action],
        timeout: Duration,
    ) -> Outcome {
        let deadline = Instant::now() + timeout;
        match self.wait_fix(fix, upcoming, deadline, true).await {
            Ok(Some(message)) => Outcome::with(
                Status::Failed,
                DetailKind::UnexpectedData,
                format!("expected the client to close, but it sent\n  received: {message}"),
            ),
            Ok(None) => Outcome::with(
                Status::Failed,
                DetailKind::Timeout,
                format!(
                    "client did not close the connection within {}",
                    format_duration(timeout)
                ),
            ),
            Err(outcome) if outcome.client_gone() && self.buffer.is_empty() => Outcome::passed(),
            Err(outcome) => outcome,
        }
    }

    /// What the client sent after the last action. Session messages are
    /// recorded as session traffic; anything else is a warning.
    pub(super) fn leftover_fix(&mut self, fix: &mut FixConnection) -> Option<Warning> {
        self.read_available();
        let mut unexpected: Vec<String> = fix
            .inbox
            .drain(..)
            .map(|message| format!("  received: {message}"))
            .collect();
        while let Ok(Some(message)) = fix.codec.decode(&mut self.buffer) {
            if fix.session_handles(&message) {
                fix.log(Direction::In, &message, message.to_string());
            } else {
                unexpected.push(format!("  received: {message}"));
            }
        }
        if !self.buffer.is_empty() {
            unexpected.push(format!("  received: {}", hex(&self.buffer)));
        }
        (!unexpected.is_empty()).then(|| {
            Warning::with_detail(
                format!("{}: unexpected data after last action", self.label),
                unexpected.join("\n"),
            )
        })
    }

    /// Reads and routes what arrives, and runs the timers, until `deadline`.
    /// Then it returns `None`.
    ///
    /// With `for_message`, it returns the first message for the actions when
    /// there is one. It fails when the client is gone and the inbox is empty.
    async fn wait_fix(
        &mut self,
        fix: &mut FixConnection,
        upcoming: &[Action],
        deadline: Instant,
        for_message: bool,
    ) -> Result<Option<FixMessage>, Outcome> {
        loop {
            self.take_arrivals(fix, upcoming).await?;
            if for_message {
                if let Some(message) = fix.inbox.pop_front() {
                    return Ok(Some(message));
                }
                if let Some(gone) = &fix.client_gone {
                    return Err(gone.clone());
                }
            }

            let timer = fix.heartbeats.next_at();
            let reading = fix.client_gone.is_none();
            tokio::select! {
                () = time::sleep_until(deadline) => return Ok(None),
                () = time::sleep_until(timer.unwrap_or(deadline)), if timer.is_some() => {
                    self.on_timer(fix).await?;
                }
                read = self.fill(), if reading => {
                    if let Err(outcome) = read {
                        if !outcome.client_gone() {
                            return Err(outcome);
                        }
                        fix.heartbeats.stop();
                        fix.client_gone = Some(outcome);
                    }
                }
            }
        }
    }

    /// Decodes each complete message in the buffer and routes it. The
    /// session's answers go out at once.
    async fn take_arrivals(
        &mut self,
        fix: &mut FixConnection,
        upcoming: &[Action],
    ) -> Result<(), Outcome> {
        loop {
            let message = match fix.codec.decode(&mut self.buffer) {
                Ok(Some(message)) => message,
                Ok(None) => return Ok(()),
                Err(garbled) => {
                    return Err(Outcome::with(
                        Status::Failed,
                        DetailKind::Garbled,
                        format!("{}{}", garbled.reason, self.received_so_far()),
                    ));
                }
            };
            if let Some(reply) = fix.route(message, upcoming)? {
                let bytes = fix.session_bytes(reply);
                self.write_fix(fix, &bytes).await?;
            }
        }
    }

    /// Sends what a fired timer asks for. A timeout sends a Logout and fails
    /// the current action.
    async fn on_timer(&mut self, fix: &mut FixConnection) -> Result<(), Outcome> {
        let reply = match fix.heartbeats.due(Instant::now()) {
            None => return Ok(()),
            Some(Due::Heartbeat) => Reply::heartbeat(),
            Some(Due::TestRequest(id)) => Reply::test_request(&id),
            Some(Due::TimedOut {
                after,
                test_request,
            }) => {
                let bytes = fix.session_bytes(Reply::logout("heartbeat timeout"));
                // The timeout is the failure to report, also when the client
                // can no longer read the Logout.
                let _ = self.write_fix(fix, &bytes).await;
                let unanswered = test_request
                    .map(|id| format!("; no answer to TestRequest {id}"))
                    .unwrap_or_default();
                return Err(Outcome::with(
                    Status::Failed,
                    DetailKind::Session,
                    format!(
                        "client sent nothing for {}{unanswered}",
                        format_duration(after)
                    ),
                ));
            }
        };
        let bytes = fix.session_bytes(reply);
        self.write_fix(fix, &bytes).await
    }

    /// Writes bytes and resets the heartbeat timer.
    async fn write_fix(&mut self, fix: &mut FixConnection, bytes: &[u8]) -> Result<(), Outcome> {
        self.write(bytes).await?;
        fix.heartbeats.sent(Instant::now());
        Ok(())
    }
}
