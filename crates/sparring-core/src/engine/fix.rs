//! FIX actions on one connection: decoding, the session, matching, captures
//! and templates.

use std::{collections::HashMap, sync::Arc, time::Duration};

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
        matcher::mismatch,
        session::{Reply, Session, outgoing},
        spec::{Expected, Outgoing, Value, fill},
    },
    report::{DetailKind, Direction, SessionMessage, Status, Warning},
    scenario::FixSetup,
};

/// Per-connection FIX state.
pub(super) struct FixConnection {
    version: FixVersion,
    dictionary: Arc<Dictionary>,
    codec: FixCodec,
    session: Option<Session>,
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

    fn encode(&self, message: &FixMessage) -> BytesMut {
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

    /// Runs the session's header checks on a received message and decides
    /// who gets it: the actions, or the session alone (logged, maybe answered).
    /// A session message goes to the actions when `expected` asks for its type.
    fn screen(
        &mut self,
        message: &FixMessage,
        expected: Option<&Expected>,
    ) -> Result<Screened, String> {
        let Some(session) = self.session.as_mut() else {
            return Ok(Screened::ForActions);
        };
        session.receive(message, &self.dictionary)?;
        let msg_type = message.msg_type().unwrap_or_default();
        let asked_for = expected.is_some_and(|expected| expected.msg_type.as_bytes() == msg_type);
        if !Session::handles(msg_type) || asked_for {
            return Ok(Screened::ForActions);
        }
        let reply = session.reply(message);
        self.log(Direction::In, message, message.to_string());
        Ok(Screened::Handled(reply))
    }

    /// Builds a reply with the session's header and logs it.
    fn reply_bytes(&mut self, reply: Reply) -> BytesMut {
        let message = outgoing(
            self.version,
            reply.msg_type,
            reply.body,
            &self.dictionary,
            self.session.as_mut(),
        );
        let bytes = self.encode(&message);
        self.log(Direction::Out, &message, wire_text(&bytes));
        bytes
    }
}

/// Who a received message is for.
enum Screened {
    ForActions,
    /// The session took it, with the answer to send, if any.
    Handled(Option<Reply>),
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
        self.send(&fix.encode(&message)).await
    }

    pub(super) async fn recv_fix(
        &mut self,
        fix: &mut FixConnection,
        expected: &Expected,
        timeout: Duration,
        capture: Option<&str>,
    ) -> Outcome {
        let message = match time::timeout(timeout, self.next_match(fix, expected)).await {
            Ok(Ok(message)) => message,
            Ok(Err(outcome)) => return outcome,
            Err(_) => {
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
        };

        // A session message the scenario asked for: the session answers it
        // once it has passed.
        if let Some(reply) = fix
            .session
            .as_ref()
            .and_then(|session| session.reply(&message))
        {
            let bytes = fix.reply_bytes(reply);
            if let Err(outcome) = self.write(&bytes).await {
                return outcome;
            }
        }
        if let Some(name) = capture {
            fix.captures.insert(name.to_owned(), message);
        }
        Outcome::passed()
    }

    /// Waits for the client to close, answering session messages meanwhile.
    pub(super) async fn expect_close_fix(
        &mut self,
        fix: &mut FixConnection,
        timeout: Duration,
    ) -> Outcome {
        let closed = async {
            match self.next_for_actions(fix, None).await {
                Ok(message) => Outcome::with(
                    Status::Failed,
                    DetailKind::UnexpectedData,
                    format!("expected the client to close, but it sent\n  received: {message}"),
                ),
                Err(outcome) if outcome.client_gone() && self.buffer.is_empty() => {
                    Outcome::passed()
                }
                Err(outcome) => outcome,
            }
        };
        time::timeout(timeout, closed).await.unwrap_or_else(|_| {
            Outcome::with(
                Status::Failed,
                DetailKind::Timeout,
                format!(
                    "client did not close the connection within {}",
                    format_duration(timeout)
                ),
            )
        })
    }

    /// What the client sent after the last action. Session messages are
    /// recorded as session traffic; anything else is a warning.
    pub(super) fn leftover_fix(&mut self, fix: &mut FixConnection) -> Option<Warning> {
        self.read_available();
        let mut unexpected = Vec::new();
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

    /// The next message for the actions, checked against `expected`.
    async fn next_match(
        &mut self,
        fix: &mut FixConnection,
        expected: &Expected,
    ) -> Result<FixMessage, Outcome> {
        let message = self.next_for_actions(fix, Some(expected)).await?;
        match mismatch(expected, &message, &fix.dictionary) {
            None => Ok(message),
            Some(text) => Err(Outcome::with(Status::Failed, DetailKind::Mismatch, text)),
        }
    }

    /// The next message the session leaves to the actions, answering the
    /// ones it handles along the way.
    async fn next_for_actions(
        &mut self,
        fix: &mut FixConnection,
        expected: Option<&Expected>,
    ) -> Result<FixMessage, Outcome> {
        loop {
            let message = self.read_fix(&fix.codec).await?;
            let screened = fix.screen(&message, expected).map_err(|problem| {
                Outcome::with(
                    Status::Failed,
                    DetailKind::Session,
                    format!("{problem}\n  received: {message}"),
                )
            })?;
            match screened {
                Screened::ForActions => return Ok(message),
                Screened::Handled(Some(reply)) => self.write(&fix.reply_bytes(reply)).await?,
                Screened::Handled(None) => {}
            }
        }
    }

    /// The next complete message, reading more as needed.
    async fn read_fix(&mut self, codec: &FixCodec) -> Result<FixMessage, Outcome> {
        loop {
            match codec.decode(&mut self.buffer) {
                Ok(Some(message)) => return Ok(message),
                Ok(None) => self.fill().await?,
                Err(garbled) => {
                    return Err(Outcome::with(
                        Status::Failed,
                        DetailKind::Garbled,
                        format!("{}{}", garbled.reason, self.received_so_far()),
                    ));
                }
            }
        }
    }
}
