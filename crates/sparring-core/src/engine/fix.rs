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
        codec::{FixCodec, FixField, FixMessage, wire_text},
        dictionary::{Dictionary, FixVersion},
        heartbeat::{Due, Heartbeats},
        matcher::mismatch,
        session::{MSG_SEQ_NUM, Received, Reply, Session, outgoing},
        spec::{Expected, Outgoing, Part, Step, Value, fill},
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
    /// Bytes the session sends by itself, in order, not written yet.
    outbox: Vec<BytesMut>,
    /// Where a ResendRequest starts that must wait for the Logon reply,
    /// because a `recv` took a Logon that came before its turn.
    resend_after_logon_reply: Option<u64>,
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
            outbox: Vec::new(),
            resend_after_logon_reply: None,
            client_gone: None,
            captures: HashMap::new(),
            run_started,
            session_log: Vec::new(),
        }
    }

    /// Starts again on the new connection of a reconnect. The session and the
    /// captures continue; what belongs to the old connection goes.
    pub(super) fn reconnected(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.reconnected();
        }
        self.heartbeats.stop();
        self.inbox.clear();
        self.outbox.clear();
        self.resend_after_logon_reply = None;
        self.client_gone = None;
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

    /// The fields to send, groups flattened after their count field, with
    /// templates filled from the captures.
    fn fill_fields(
        &self,
        fields: &[(u32, Value)],
        depth: u8,
        filled: &mut Vec<FixField>,
    ) -> Result<(), Outcome> {
        for (tag, value) in fields {
            let bytes = match value {
                Value::Text(text) => Bytes::copy_from_slice(text.as_bytes()),
                Value::Template(parts) => self.fill_template(parts)?,
                Value::Group(group) => {
                    let count = Bytes::from(group.entries.len().to_string());
                    filled.push(FixField::plain(*tag, count).at(depth));
                    for entry in &group.entries {
                        let start = filled.len();
                        self.fill_fields(entry, depth.saturating_add(1), filled)?;
                        if let Some(first) = filled.get_mut(start) {
                            first.starts_entry = true;
                        }
                    }
                    continue;
                }
            };
            filled.push(FixField::plain(*tag, bytes).at(depth));
        }
        Ok(())
    }

    fn fill_template(&self, parts: &[Part]) -> Result<Bytes, Outcome> {
        let lookup = |capture: &str, path: &[Step], tag| {
            let mut scope = self.captures.get(capture)?.scope();
            for step in path {
                scope = *scope.entries(step.count)?.get(step.index)?;
            }
            scope.get(tag)
        };
        fill(parts, lookup).map(Bytes::from).map_err(|unfilled| {
            Outcome::with(
                Status::Failed,
                DetailKind::Template,
                unfilled.describe(&self.dictionary),
            )
        })
    }

    /// Checks the header of a message when it arrives and puts it in
    /// sequence. Each message that is now in sequence goes to `route`. What
    /// the session sends goes to the outbox.
    fn arrive(&mut self, message: FixMessage, upcoming: &[Action]) -> Result<(), Outcome> {
        self.heartbeats.received(Instant::now());
        if Session::is_logout(message.msg_type().unwrap_or_default()) {
            self.heartbeats.stop();
        }
        let Some(session) = self.session.as_mut() else {
            self.inbox.push_back(message);
            return Ok(());
        };
        let received_line = format!("  received: {message}");
        let received = match session.receive(message, &self.dictionary) {
            Ok(received) => received,
            Err(refusal) => {
                if let Some(text) = refusal.logout {
                    self.queue_reply(Reply::logout(text));
                }
                return Err(session_failure(format!(
                    "{}\n{received_line}",
                    refusal.problem
                )));
            }
        };
        match received {
            Received::InSequence(ready) => {
                for message in ready {
                    self.route(message, upcoming)?;
                }
            }
            Received::Held { now, resend_from } => {
                let logon_for_actions = match now {
                    Some(message) => {
                        let is_logon = Session::is_logon(message.msg_type().unwrap_or_default());
                        self.route(message, upcoming)? && is_logon
                    }
                    None => false,
                };
                // The Logon reply must go out before the ResendRequest.
                match resend_from {
                    Some(from) if logon_for_actions => {
                        self.resend_after_logon_reply = Some(from);
                    }
                    Some(from) => self.queue_reply(Reply::resend_request(from)),
                    None => {}
                }
            }
            Received::Duplicate(message) => {
                self.log(Direction::In, &message, message.to_string());
            }
        }
        Ok(())
    }

    /// Decides who gets a message that is in sequence. The actions get it
    /// through the inbox. Or the session takes it, logs it and may answer it.
    /// A session message goes to the actions only when the assertion that
    /// reads it is a `recv` for its type. `upcoming` is the current action and
    /// the actions after it. Returns whether the actions got it.
    fn route(&mut self, message: FixMessage, upcoming: &[Action]) -> Result<bool, Outcome> {
        let msg_type = message.msg_type().unwrap_or_default();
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
            return Ok(true);
        }
        self.log(Direction::In, &message, message.to_string());
        self.answer(&message)?;
        Ok(false)
    }

    /// Puts the session's answer to a message in the outbox, if it has one.
    /// A ResendRequest gets the messages it asks for again.
    fn answer(&mut self, message: &FixMessage) -> Result<(), Outcome> {
        let Some(session) = self.session.as_ref() else {
            return Ok(());
        };
        let msg_type = message.msg_type().unwrap_or_default();
        if Session::is_resend_request(msg_type) {
            let resent = session.resend(message).map_err(session_failure)?;
            for message in resent {
                self.queue_message(&message);
            }
        } else if let Some(reply) = session.reply(message) {
            self.queue_reply(reply);
        }
        if Session::is_logon(msg_type) {
            if let Some(from) = self.resend_after_logon_reply.take() {
                self.queue_reply(Reply::resend_request(from));
            }
        }
        Ok(())
    }

    /// Builds a message that the session sends by itself and puts it in the
    /// outbox.
    fn queue_reply(&mut self, reply: Reply) {
        let message = outgoing(
            self.version,
            reply.msg_type,
            reply
                .body
                .into_iter()
                .map(|(tag, value)| FixField::plain(tag, value))
                .collect(),
            &self.dictionary,
            self.session.as_mut(),
        );
        self.queue_message(&message);
    }

    /// Encodes a session message, logs it as session traffic and puts it in
    /// the outbox.
    fn queue_message(&mut self, message: &FixMessage) {
        let bytes = self.encode_sent(message);
        self.log(Direction::Out, message, wire_text(&bytes));
        self.outbox.push(bytes);
    }
}

fn session_failure(text: String) -> Outcome {
    Outcome::with(Status::Failed, DetailKind::Session, text)
}

impl Connection {
    /// Sends a message. A dropped one uses up its number and stays for a
    /// resend, but nothing goes on the wire.
    pub(super) async fn send_fix(
        &mut self,
        fix: &mut FixConnection,
        message: &Outgoing,
        drop: bool,
    ) -> Outcome {
        let mut fields = Vec::with_capacity(message.fields.len());
        if let Err(outcome) = fix.fill_fields(&message.fields, 0, &mut fields) {
            return outcome;
        }
        let message = outgoing(
            fix.version,
            &message.msg_type,
            fields,
            &fix.dictionary,
            fix.session.as_mut(),
        );
        if let Some(session) = fix.session.as_mut() {
            session.record(&message);
        }
        if drop {
            let seq = String::from_utf8_lossy(message.get(MSG_SEQ_NUM).unwrap_or_default());
            return Outcome::with(
                Status::Passed,
                DetailKind::Note,
                format!("dropped MsgSeqNum {seq}; sparring did not write it"),
            );
        }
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
        let answered = fix.answer(&message);
        if let Err(outcome) = self.flush(fix).await.and(answered) {
            return outcome;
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
            // A failed arrival can still have a Logout to send first.
            let arrived = fix.arrive(message, upcoming);
            let flushed = self.flush(fix).await;
            arrived?;
            flushed?;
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
                fix.queue_reply(Reply::logout("heartbeat timeout"));
                // The timeout is the failure to report, also when the client
                // can no longer read the Logout.
                let _ = self.flush(fix).await;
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
        fix.queue_reply(reply);
        self.flush(fix).await
    }

    /// Writes what the session put in the outbox, in order.
    async fn flush(&mut self, fix: &mut FixConnection) -> Result<(), Outcome> {
        for bytes in std::mem::take(&mut fix.outbox) {
            self.write_fix(fix, &bytes).await?;
        }
        Ok(())
    }

    /// Writes bytes and resets the heartbeat timer.
    async fn write_fix(&mut self, fix: &mut FixConnection, bytes: &[u8]) -> Result<(), Outcome> {
        self.write(bytes).await?;
        fix.heartbeats.sent(Instant::now());
        Ok(())
    }
}
