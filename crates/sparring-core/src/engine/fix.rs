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
        session::{Session, outgoing},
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
}

/// What the session made of a received message.
enum Received {
    /// For the actions to judge.
    Message(FixMessage),
    /// Answered by the session; the actions never see it.
    Handled,
}

impl Connection {
    pub(super) async fn send_fix(
        &mut self,
        fix: &mut FixConnection,
        message: &Outgoing,
    ) -> Outcome {
        let mut fields = Vec::with_capacity(message.fields.len());
        for (tag, value) in &message.fields {
            let value = match value {
                Value::Text(text) => Bytes::copy_from_slice(text.as_bytes()),
                Value::Template(parts) => {
                    let lookup = |capture: &str, tag| fix.captures.get(capture)?.get(tag);
                    match fill(parts, lookup) {
                        Ok(value) => Bytes::from(value),
                        Err(unfilled) => {
                            return Outcome::with(
                                Status::Failed,
                                DetailKind::Template,
                                format!(
                                    "{} has no {}",
                                    unfilled.capture,
                                    fix.dictionary.field_label(unfilled.tag)
                                ),
                            );
                        }
                    }
                }
            };
            fields.push((*tag, value));
        }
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
        let received = async {
            loop {
                let message = match self.next_fix(fix, Some(expected)).await {
                    Ok(Received::Message(message)) => message,
                    Ok(Received::Handled) => continue,
                    Err(outcome) => return Err(outcome),
                };
                if let Some(text) = mismatch(expected, &message, &fix.dictionary) {
                    return Err(Outcome::with(Status::Failed, DetailKind::Mismatch, text));
                }
                return Ok(message);
            }
        };
        let message = match time::timeout(timeout, received).await {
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
            let outcome = self.reply(fix, reply).await;
            if outcome.status != Status::Passed {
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
            loop {
                match self.next_fix(fix, None).await {
                    Ok(Received::Handled) => {}
                    Ok(Received::Message(message)) => {
                        return Outcome::with(
                            Status::Failed,
                            DetailKind::UnexpectedData,
                            format!(
                                "expected the client to close, but it sent\n  received: {message}"
                            ),
                        );
                    }
                    Err(Outcome {
                        detail: Some(detail),
                        ..
                    }) if detail.kind == DetailKind::Closed && self.buffer.is_empty() => {
                        return Outcome::passed();
                    }
                    Err(outcome) => return outcome,
                }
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
    pub(super) fn leftover_fix(&mut self, fix: &mut FixConnection, label: &str) -> Option<Warning> {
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
                format!("{label}: unexpected data after last action"),
                unexpected.join("\n"),
            )
        })
    }

    /// The next message from the client after the session's header checks.
    /// Session messages are answered here unless `expected` is a `recv` for
    /// that very type.
    async fn next_fix(
        &mut self,
        fix: &mut FixConnection,
        expected: Option<&Expected>,
    ) -> Result<Received, Outcome> {
        let message = loop {
            match fix.codec.decode(&mut self.buffer) {
                Ok(Some(message)) => break message,
                Ok(None) => self.fill().await?,
                Err(garbled) => {
                    return Err(Outcome::with(
                        Status::Failed,
                        DetailKind::Garbled,
                        format!("{}{}", garbled.reason, self.received_so_far()),
                    ));
                }
            }
        };

        let Some(session) = fix.session.as_mut() else {
            return Ok(Received::Message(message));
        };
        if let Err(problem) = session.receive(&message, &fix.dictionary) {
            return Err(Outcome::with(
                Status::Failed,
                DetailKind::Session,
                format!("{problem}\n  received: {message}"),
            ));
        }
        let msg_type = message.msg_type().unwrap_or_default();
        let asked_for = expected.is_some_and(|expected| expected.msg_type.as_bytes() == msg_type);
        if !Session::handles(msg_type) || asked_for {
            return Ok(Received::Message(message));
        }
        let reply = session.reply(&message);
        fix.log(Direction::In, &message, message.to_string());
        if let Some(reply) = reply {
            let outcome = self.reply(fix, reply).await;
            if outcome.status != Status::Passed {
                return Err(outcome);
            }
        }
        Ok(Received::Handled)
    }

    async fn reply(
        &mut self,
        fix: &mut FixConnection,
        (msg_type, body): (&str, Vec<(u32, Bytes)>),
    ) -> Outcome {
        let message = outgoing(
            fix.version,
            msg_type,
            body,
            &fix.dictionary,
            fix.session.as_mut(),
        );
        let bytes = fix.encode(&message);
        fix.log(Direction::Out, &message, wire_text(&bytes));
        self.send(&bytes).await
    }
}
