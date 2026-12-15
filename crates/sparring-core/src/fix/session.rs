//! The FIX session: header checks on what the client sends, answers to
//! logon, logout, heartbeats and test requests, sequence gaps in both
//! directions, and header stamping on what sparring sends. Its timers are in
//! `heartbeat`. The gap rules follow QuickFIX (`Session.cpp`).

use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bytes::Bytes;

use crate::fix::{
    codec::{FixField, FixMessage},
    dictionary::{Dictionary, FixVersion},
};
use crate::scenario::SessionConfig;

const LOGON: &str = "A";
const HEARTBEAT: &str = "0";
const TEST_REQUEST: &str = "1";
const RESEND_REQUEST: &str = "2";
const REJECT: &str = "3";
const SEQUENCE_RESET: &str = "4";
const LOGOUT: &str = "5";

/// Session-level message types. A resend replaces them with a gap fill.
const ADMIN: [&str; 7] = [
    HEARTBEAT,
    TEST_REQUEST,
    RESEND_REQUEST,
    REJECT,
    SEQUENCE_RESET,
    LOGOUT,
    LOGON,
];

const BEGIN_STRING: u32 = 8;
const BODY_LENGTH: u32 = 9;
const CHECK_SUM: u32 = 10;
const MSG_TYPE: u32 = 35;
const SENDER_COMP_ID: u32 = 49;
const TARGET_COMP_ID: u32 = 56;
pub(crate) const MSG_SEQ_NUM: u32 = 34;
const POSS_DUP_FLAG: u32 = 43;
const SENDING_TIME: u32 = 52;
const TEXT: u32 = 58;
const BEGIN_SEQ_NO: u32 = 7;
const END_SEQ_NO: u32 = 16;
const NEW_SEQ_NO: u32 = 36;
const ORIG_SENDING_TIME: u32 = 122;
const GAP_FILL_FLAG: u32 = 123;
const TEST_REQ_ID: u32 = 112;
const ENCRYPT_METHOD: u32 = 98;
const HEART_BT_INT: u32 = 108;
const RESET_SEQ_NUM_FLAG: u32 = 141;
const DEFAULT_APPL_VER_ID: u32 = 1137;

/// `DefaultApplVerID` for FIX 5.0 SP2.
const FIX50SP2_APPL_VER_ID: &str = "9";

/// The header fields every outgoing message gets, in the order they're written.
const STAMPED: [u32; 6] = [
    BEGIN_STRING,
    MSG_TYPE,
    SENDER_COMP_ID,
    TARGET_COMP_ID,
    MSG_SEQ_NUM,
    SENDING_TIME,
];

pub(crate) struct Session {
    version: FixVersion,
    /// Our SenderCompID: configured, or the client's TargetCompID once seen.
    sender: Option<String>,
    target: Option<String>,
    next_out: u64,
    /// Whether the client's Logon came.
    logged_on: bool,
    /// The MsgSeqNum expected next: configured, or set by the client's Logon.
    next_in: Option<u64>,
    /// Messages that came before their turn, by MsgSeqNum. `None` stands for
    /// one the session handled when it came.
    held: BTreeMap<u64, Option<FixMessage>>,
    /// Whether a ResendRequest is out and the gap is not filled yet.
    resend_open: bool,
    /// The application messages sparring sent, for a resend.
    sent: BTreeMap<u64, FixMessage>,
}

/// What a received message gives the actions and the session.
#[derive(Debug)]
pub(crate) enum Received {
    /// Messages now in sequence, in order: the one that came, then the held
    /// ones that follow it.
    InSequence(Vec<FixMessage>),
    /// A message before its turn, now held. `now` is a message to handle at
    /// once anyway; `resend_from` is where a new ResendRequest starts.
    Held {
        now: Option<FixMessage>,
        resend_from: Option<u64>,
    },
    /// A message sent again that sparring already has.
    Duplicate(FixMessage),
}

/// Why a received message ends the connection.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub problem: String,
    /// The Text of a Logout to send before closing, if any.
    pub logout: Option<String>,
}

impl From<String> for Refusal {
    fn from(problem: String) -> Refusal {
        Refusal {
            problem,
            logout: None,
        }
    }
}

impl Session {
    pub(crate) fn new(version: FixVersion, config: &SessionConfig) -> Session {
        Session {
            version,
            sender: config.sender_comp_id.clone(),
            target: config.target_comp_id.clone(),
            next_out: config.next_out_seq_num.unwrap_or(1),
            logged_on: false,
            next_in: config.next_in_seq_num,
            held: BTreeMap::new(),
            resend_open: false,
            sent: BTreeMap::new(),
        }
    }

    /// Forgets what belongs to the old connection after a reconnect: the
    /// held messages, an open ResendRequest, and the Logon. The sequence
    /// numbers, the sent messages and the CompIDs stay.
    pub(crate) fn reconnected(&mut self) {
        self.logged_on = false;
        self.held.clear();
        self.resend_open = false;
    }

    pub(crate) fn is_logout(msg_type: &[u8]) -> bool {
        msg_type == LOGOUT.as_bytes()
    }

    pub(crate) fn is_logon(msg_type: &[u8]) -> bool {
        msg_type == LOGON.as_bytes()
    }

    pub(crate) fn is_resend_request(msg_type: &[u8]) -> bool {
        msg_type == RESEND_REQUEST.as_bytes()
    }

    /// For a Logon, its HeartBtInt. A value that is not a whole number of
    /// seconds counts as zero: no heartbeats.
    pub(crate) fn heartbeat_interval(logon: &FixMessage) -> Option<Duration> {
        if logon.msg_type()? != LOGON.as_bytes() {
            return None;
        }
        let seconds = logon
            .get(HEART_BT_INT)
            .and_then(|value| std::str::from_utf8(value).ok()?.parse().ok())
            .unwrap_or(0);
        Some(Duration::from_secs(seconds))
    }

    /// Whether the session answers messages of this type by itself.
    pub(crate) fn handles(msg_type: &[u8]) -> bool {
        ADMIN
            .iter()
            .any(|admin| *admin != REJECT && admin.as_bytes() == msg_type)
    }

    /// Checks the header of a received message and puts it in sequence.
    pub(crate) fn receive(
        &mut self,
        message: FixMessage,
        dictionary: &Dictionary,
    ) -> Result<Received, Refusal> {
        let seq = self.check_header(&message, dictionary)?;
        let msg_type = text(message.msg_type().unwrap_or_default());
        if msg_type == LOGON {
            self.logged_on = true;
            if message.get(RESET_SEQ_NUM_FLAG) == Some(b"Y") {
                self.next_out = 1;
                self.next_in = Some(1);
                self.sent.clear();
                self.held.clear();
                self.resend_open = false;
            }
        }
        let expected = *self.next_in.get_or_insert(seq);

        if msg_type == SEQUENCE_RESET && !is_gap_fill(&message) {
            let new_seq = number(&message, NEW_SEQ_NO, "NewSeqNo")?;
            if new_seq < expected {
                return Err(format!(
                    "SequenceReset NewSeqNo {new_seq}, expected {expected} or more"
                )
                .into());
            }
            return Ok(self.in_sequence(message, new_seq)?);
        }
        if seq < expected {
            if message.get(POSS_DUP_FLAG) == Some(b"Y") {
                return Ok(Received::Duplicate(message));
            }
            return Err(Refusal {
                problem: format!("MsgSeqNum {seq} is too low, expected {expected}"),
                logout: Some(format!(
                    "MsgSeqNum too low, expecting {expected} but received {seq}"
                )),
            });
        }
        if seq > expected {
            return Ok(self.hold(seq, message, &msg_type, expected));
        }
        let next = next_after(seq, &message)?;
        Ok(self.in_sequence(message, next)?)
    }

    /// Holds a message that came before its turn. Logon, ResendRequest and
    /// Logout are handled at once, as in QuickFIX. A Logout asks for no resend.
    fn hold(&mut self, seq: u64, message: FixMessage, msg_type: &str, expected: u64) -> Received {
        if msg_type == LOGOUT {
            return Received::Held {
                now: Some(message),
                resend_from: None,
            };
        }
        let resend_from = (!self.resend_open).then_some(expected);
        self.resend_open = true;
        let now = if msg_type == LOGON || msg_type == RESEND_REQUEST {
            self.held.insert(seq, None);
            Some(message)
        } else {
            self.held.insert(seq, Some(message));
            None
        };
        Received::Held { now, resend_from }
    }

    /// `message`, then the held messages that are in sequence once the
    /// incoming sequence is at `next`. Held messages that a gap fill or a
    /// reset skipped are dropped.
    fn in_sequence(&mut self, message: FixMessage, mut next: u64) -> Result<Received, String> {
        let mut ready = vec![message];
        while let Some(entry) = self.held.first_entry() {
            let seq = *entry.key();
            if seq > next {
                break;
            }
            let held = entry.remove();
            if seq < next {
                continue;
            }
            next = match held {
                Some(message) => {
                    let after = next_after(seq, &message)?;
                    ready.push(message);
                    after
                }
                None => seq.saturating_add(1),
            };
        }
        self.next_in = Some(next);
        if self.held.is_empty() {
            self.resend_open = false;
        }
        Ok(Received::InSequence(ready))
    }

    /// BeginString, CompIDs and Logon first. Returns the MsgSeqNum.
    fn check_header(
        &mut self,
        message: &FixMessage,
        dictionary: &Dictionary,
    ) -> Result<u64, String> {
        let msg_type = text(message.msg_type().unwrap_or_default());
        if !self.logged_on && msg_type != LOGON {
            return Err(format!(
                "expected Logon first, got {}",
                type_label(dictionary, &msg_type)
            ));
        }

        let begin_string = text(message.get(BEGIN_STRING).unwrap_or_default());
        if begin_string != self.version.begin_string() {
            return Err(format!(
                "BeginString {begin_string}, expected {}",
                self.version.begin_string()
            ));
        }
        // The client's SenderCompID is our TargetCompID, and the other way round.
        check_comp_id(message, SENDER_COMP_ID, "SenderCompID", &mut self.target)?;
        check_comp_id(message, TARGET_COMP_ID, "TargetCompID", &mut self.sender)?;

        number(message, MSG_SEQ_NUM, "MsgSeqNum")
    }

    /// The session's answer to a message it handles.
    pub(crate) fn reply(&self, message: &FixMessage) -> Option<Reply> {
        let msg_type = message.msg_type()?;
        let (reply_type, body) = if msg_type == LOGON.as_bytes() {
            (LOGON, self.logon_reply(message))
        } else if msg_type == TEST_REQUEST.as_bytes() {
            (HEARTBEAT, echo(message, TEST_REQ_ID).into_iter().collect())
        } else if msg_type == LOGOUT.as_bytes() {
            (LOGOUT, Vec::new())
        } else {
            return None;
        };
        Some(Reply {
            msg_type: reply_type,
            body,
        })
    }

    fn logon_reply(&self, logon: &FixMessage) -> Vec<(u32, Bytes)> {
        let mut body = vec![(ENCRYPT_METHOD, Bytes::from_static(b"0"))];
        body.extend(echo(logon, HEART_BT_INT));
        if logon.get(RESET_SEQ_NUM_FLAG) == Some(b"Y") {
            body.push((RESET_SEQ_NUM_FLAG, Bytes::from_static(b"Y")));
        }
        if self.version == FixVersion::Fix50Sp2 {
            body.push((
                DEFAULT_APPL_VER_ID,
                Bytes::from_static(FIX50SP2_APPL_VER_ID.as_bytes()),
            ));
        }
        body
    }

    /// Keeps an application message that sparring sent, for a resend. A
    /// number that was sent before keeps its first message.
    pub(crate) fn record(&mut self, message: &FixMessage) {
        let msg_type = text(message.msg_type().unwrap_or_default());
        if ADMIN.contains(&msg_type.as_str()) {
            return;
        }
        if let Ok(seq) = number(message, MSG_SEQ_NUM, "MsgSeqNum") {
            self.sent.entry(seq).or_insert_with(|| message.clone());
        }
    }

    /// The answer to a ResendRequest: each application message in the range
    /// again, as a possible duplicate, and gap fills for the other numbers.
    pub(crate) fn resend(&self, request: &FixMessage) -> Result<Vec<FixMessage>, String> {
        let begin = number(request, BEGIN_SEQ_NO, "BeginSeqNo")?.max(1);
        let last_sent = self.next_out.saturating_sub(1);
        let end = match number(request, END_SEQ_NO, "EndSeqNo")? {
            0 => last_sent,
            end => end.min(last_sent),
        };

        if begin > end {
            return Ok(Vec::new());
        }

        let mut messages = Vec::new();
        // The first number that nothing covers yet.
        let mut next = begin;
        for (&seq, sent) in self.sent.range(begin..=end) {
            if seq > next {
                messages.push(self.gap_fill(next, seq));
            }
            messages.push(possible_duplicate(sent));
            next = seq.saturating_add(1);
        }
        if next <= end {
            messages.push(self.gap_fill(next, end.saturating_add(1)));
        }
        Ok(messages)
    }

    /// A SequenceReset that skips sparring's numbers `seq` to `new_seq - 1`.
    fn gap_fill(&self, seq: u64, new_seq: u64) -> FixMessage {
        let mut fields = vec![
            (
                BEGIN_STRING,
                Bytes::from_static(self.version.begin_string().as_bytes()),
            ),
            (MSG_TYPE, Bytes::from_static(SEQUENCE_RESET.as_bytes())),
        ];
        fields.extend(self.header(seq));
        fields.extend([
            (POSS_DUP_FLAG, Bytes::from_static(b"Y")),
            (GAP_FILL_FLAG, Bytes::from_static(b"Y")),
            (NEW_SEQ_NO, Bytes::from(new_seq.to_string())),
        ]);
        FixMessage::from_fields(fields)
    }

    /// The header fields the session owns for the next outgoing message. A
    /// MsgSeqNum the scenario gives uses up no number, but the next number
    /// comes after it.
    fn stamps(&mut self, given_seq: Option<&[u8]>) -> Vec<(u32, Bytes)> {
        let seq = self.next_out;
        match given_seq {
            None => self.next_out = self.next_out.saturating_add(1),
            Some(given) => {
                if let Ok(given) = text(given).parse::<u64>() {
                    self.next_out = self.next_out.max(given.saturating_add(1));
                }
            }
        }
        self.header(seq)
    }

    /// SenderCompID and TargetCompID when known, MsgSeqNum and SendingTime.
    fn header(&self, seq: u64) -> Vec<(u32, Bytes)> {
        let mut header = Vec::with_capacity(4);
        header.extend(
            self.sender
                .clone()
                .map(|id| (SENDER_COMP_ID, Bytes::from(id))),
        );
        header.extend(
            self.target
                .clone()
                .map(|id| (TARGET_COMP_ID, Bytes::from(id))),
        );
        header.push((MSG_SEQ_NUM, Bytes::from(seq.to_string())));
        header.push((SENDING_TIME, Bytes::from(sending_time(SystemTime::now()))));
        header
    }
}

/// A message to send again: `PossDupFlag=Y` and its first SendingTime as
/// `OrigSendingTime`, after a new SendingTime. The codec computes BodyLength
/// and CheckSum again.
fn possible_duplicate(sent: &FixMessage) -> FixMessage {
    let original_time = sent.get(SENDING_TIME).map(Bytes::copy_from_slice);
    let mut fields = Vec::with_capacity(sent.fields.len() + 2);
    for field in &sent.fields {
        match (field.depth, field.tag) {
            (0, BODY_LENGTH | CHECK_SUM | POSS_DUP_FLAG | ORIG_SENDING_TIME) => {}
            (0, SENDING_TIME) => {
                let now = Bytes::from(sending_time(SystemTime::now()));
                fields.push(FixField::plain(SENDING_TIME, now));
                fields.push(FixField::plain(POSS_DUP_FLAG, Bytes::from_static(b"Y")));
                fields.extend(
                    original_time
                        .clone()
                        .map(|time| FixField::plain(ORIG_SENDING_TIME, time)),
                );
            }
            _ => fields.push(field.clone()),
        }
    }
    FixMessage { fields }
}

/// A message the session sends by itself: an answer, or a timer's message.
pub(crate) struct Reply {
    pub msg_type: &'static str,
    pub body: Vec<(u32, Bytes)>,
}

impl Reply {
    pub(crate) fn heartbeat() -> Reply {
        Reply {
            msg_type: HEARTBEAT,
            body: Vec::new(),
        }
    }

    pub(crate) fn test_request(id: &str) -> Reply {
        Reply {
            msg_type: TEST_REQUEST,
            body: vec![(TEST_REQ_ID, Bytes::copy_from_slice(id.as_bytes()))],
        }
    }

    pub(crate) fn logout(text: impl Into<Bytes>) -> Reply {
        Reply {
            msg_type: LOGOUT,
            body: vec![(TEXT, text.into())],
        }
    }

    /// Asks the client to send its messages again from `from` on.
    pub(crate) fn resend_request(from: u64) -> Reply {
        Reply {
            msg_type: RESEND_REQUEST,
            body: vec![
                (BEGIN_SEQ_NO, Bytes::from(from.to_string())),
                (END_SEQ_NO, Bytes::from_static(b"0")),
            ],
        }
    }
}

/// Builds an outgoing message: the stamped header (only BeginString and
/// MsgType without a session), other header fields, then the body. A field the
/// scenario lists replaces the stamped value. The entries of a group stay
/// after its count field.
pub(crate) fn outgoing(
    version: FixVersion,
    msg_type: &str,
    fields: Vec<FixField>,
    dictionary: &Dictionary,
    session: Option<&mut Session>,
) -> FixMessage {
    let mut stamps = vec![
        (
            BEGIN_STRING,
            Bytes::from_static(version.begin_string().as_bytes()),
        ),
        (MSG_TYPE, Bytes::copy_from_slice(msg_type.as_bytes())),
    ];
    // Each field of the message itself, with the entries of its group.
    let mut units: Vec<Vec<FixField>> = Vec::new();
    for field in fields {
        match units.last_mut() {
            Some(unit) if field.depth > 0 => unit.push(field),
            _ => units.push(vec![field]),
        }
    }
    let unit_tag = |unit: &Vec<FixField>| unit.first().map(|field| field.tag);
    let (overrides, rest): (Vec<_>, Vec<_>) = units
        .into_iter()
        .partition(|unit| unit_tag(unit).is_some_and(|tag| STAMPED.contains(&tag)));
    let overrides: Vec<(u32, Bytes)> = overrides
        .into_iter()
        .flatten()
        .map(|field| (field.tag, field.value))
        .collect();
    if let Some(session) = session {
        let given_seq = value_of(&overrides, MSG_SEQ_NUM);
        stamps.extend(session.stamps(given_seq.as_deref()));
    }
    let (other_header, body): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|unit| unit_tag(unit).is_some_and(|tag| dictionary.is_header_field(tag)));
    let header = STAMPED.into_iter().filter_map(|tag| {
        let value = value_of(&overrides, tag).or_else(|| value_of(&stamps, tag))?;
        Some(FixField::plain(tag, value))
    });
    FixMessage {
        fields: header
            .chain(other_header.into_iter().flatten())
            .chain(body.into_iter().flatten())
            .collect(),
    }
}

/// A field of `message` to send back as it came.
fn echo(message: &FixMessage, tag: u32) -> Option<(u32, Bytes)> {
    message
        .get(tag)
        .map(|value| (tag, Bytes::copy_from_slice(value)))
}

fn value_of(fields: &[(u32, Bytes)], tag: u32) -> Option<Bytes> {
    fields
        .iter()
        .find(|(field, _)| *field == tag)
        .map(|(_, value)| value.clone())
}

fn check_comp_id(
    message: &FixMessage,
    tag: u32,
    name: &str,
    expected: &mut Option<String>,
) -> Result<(), String> {
    let Some(got) = message.get(tag).map(text) else {
        return Err(format!("{name} ({tag}) is missing"));
    };
    match expected {
        Some(expected) if *expected != got => Err(format!("{name} {got}, expected {expected}")),
        Some(_) => Ok(()),
        None => {
            *expected = Some(got);
            Ok(())
        }
    }
}

/// `NewOrderSingle (D)`, or just the type when the dictionary lacks it.
pub(crate) fn type_label(dictionary: &Dictionary, msg_type: &str) -> String {
    match dictionary.message_by_type(msg_type) {
        Some(message) => format!("{} ({msg_type})", message.name),
        None => format!("({msg_type})"),
    }
}

/// The MsgSeqNum expected after an in-sequence message: one more, or the
/// NewSeqNo of a gap fill.
fn next_after(seq: u64, message: &FixMessage) -> Result<u64, String> {
    if message.msg_type() != Some(SEQUENCE_RESET.as_bytes()) {
        return Ok(seq.saturating_add(1));
    }
    let new_seq = number(message, NEW_SEQ_NO, "NewSeqNo")?;
    if new_seq <= seq {
        return Err(format!(
            "SequenceReset NewSeqNo {new_seq} must be more than MsgSeqNum {seq}"
        ));
    }
    Ok(new_seq)
}

/// A field that must hold a whole number.
fn number(message: &FixMessage, tag: u32, name: &str) -> Result<u64, String> {
    let raw = message
        .get(tag)
        .ok_or_else(|| format!("{name} ({tag}) is missing"))?;
    text(raw)
        .parse()
        .map_err(|_| format!("{name} '{}' is not a number", text(raw)))
}

fn is_gap_fill(message: &FixMessage) -> bool {
    message.get(GAP_FILL_FLAG) == Some(b"Y")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// UTC `YYYYMMDD-HH:MM:SS.sss`.
fn sending_time(now: SystemTime) -> String {
    let since_epoch = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since_epoch.as_secs();
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let of_day = seconds % 86_400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}:{:02}:{:02}.{:03}",
        of_day / 3600,
        of_day % 3600 / 60,
        of_day % 60,
        since_epoch.subsec_millis()
    )
}

/// Days since 1970-01-01 to a calendar date, after Howard Hinnant's
/// `civil_from_days` (<https://howardhinnant.github.io/date_algorithms.html>),
/// for dates on or after the epoch.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let day_of_era = z % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn sending_time_is_utc_with_milliseconds() {
        // Expected values from Python's datetime.
        let at = |millis: u64| sending_time(UNIX_EPOCH + Duration::from_millis(millis));
        assert_eq!(at(0), "19700101-00:00:00.000");
        assert_eq!(at(951_782_400_123), "20000229-00:00:00.123");
        assert_eq!(at(1_781_258_400_500), "20260612-10:00:00.500");
        assert_eq!(at(4_102_444_799_999), "20991231-23:59:59.999");
    }
}
