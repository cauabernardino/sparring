//! The minimal FIX session of 0.1.0: header checks on what the
//! client sends, answers to logon, logout, heartbeats and test requests, and
//! header stamping on what sparring sends.

use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;

use crate::fix::{
    codec::{FixField, FixMessage},
    dictionary::{Dictionary, FixVersion},
};
use crate::scenario::SessionConfig;

const LOGON: &str = "A";
const HEARTBEAT: &str = "0";
const TEST_REQUEST: &str = "1";
const LOGOUT: &str = "5";

const BEGIN_STRING: u32 = 8;
const MSG_TYPE: u32 = 35;
const SENDER_COMP_ID: u32 = 49;
const TARGET_COMP_ID: u32 = 56;
const MSG_SEQ_NUM: u32 = 34;
const SENDING_TIME: u32 = 52;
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
    /// `None` until the client's Logon sets the starting point.
    next_in: Option<u64>,
}

impl Session {
    pub(crate) fn new(version: FixVersion, config: &SessionConfig) -> Session {
        Session {
            version,
            sender: config.sender_comp_id.clone(),
            target: config.target_comp_id.clone(),
            next_out: 1,
            next_in: None,
        }
    }

    /// Whether the session answers messages of this type by itself.
    pub(crate) fn handles(msg_type: &[u8]) -> bool {
        [LOGON, HEARTBEAT, TEST_REQUEST, LOGOUT]
            .iter()
            .any(|handled| handled.as_bytes() == msg_type)
    }

    /// Checks the header of a received message and advances the incoming
    /// sequence number. The error explains what was wrong.
    pub(crate) fn receive(
        &mut self,
        message: &FixMessage,
        dictionary: &Dictionary,
    ) -> Result<(), String> {
        let msg_type = text(message.msg_type().unwrap_or_default());
        if self.next_in.is_none() && msg_type != LOGON {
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

        let seq = match message.get(MSG_SEQ_NUM) {
            None => return Err("MsgSeqNum (34) is missing".to_owned()),
            Some(raw) => text(raw)
                .parse::<u64>()
                .map_err(|_| format!("MsgSeqNum '{}' is not a number", text(raw)))?,
        };
        match self.next_in {
            Some(expected) if seq != expected => Err(format!(
                "MsgSeqNum {seq}, expected {expected} (sequence gaps are handled from 0.2.0)"
            )),
            _ => {
                self.next_in = Some(seq + 1);
                Ok(())
            }
        }
    }

    /// The session's answer to a message it handles, as its type and body.
    pub(crate) fn reply(&self, message: &FixMessage) -> Option<(&'static str, Vec<(u32, Bytes)>)> {
        let echo = |tag| {
            message
                .get(tag)
                .map(|value| (tag, Bytes::copy_from_slice(value)))
        };
        match message.msg_type()? {
            msg_type if msg_type == LOGON.as_bytes() => {
                let mut body = vec![(ENCRYPT_METHOD, Bytes::from_static(b"0"))];
                body.extend(echo(HEART_BT_INT));
                if message.get(RESET_SEQ_NUM_FLAG) == Some(b"Y") {
                    body.push((RESET_SEQ_NUM_FLAG, Bytes::from_static(b"Y")));
                }
                if self.version == FixVersion::Fix50Sp2 {
                    body.push((
                        DEFAULT_APPL_VER_ID,
                        Bytes::from_static(FIX50SP2_APPL_VER_ID.as_bytes()),
                    ));
                }
                Some((LOGON, body))
            }
            msg_type if msg_type == TEST_REQUEST.as_bytes() => {
                Some((HEARTBEAT, echo(TEST_REQ_ID).into_iter().collect()))
            }
            msg_type if msg_type == LOGOUT.as_bytes() => Some((LOGOUT, Vec::new())),
            _ => None,
        }
    }
}

/// Builds an outgoing message: the stamped header (only BeginString and
/// MsgType without a session), other header fields, then the body. A field the
/// scenario lists replaces the stamped value.
pub(crate) fn outgoing(
    version: FixVersion,
    msg_type: &str,
    fields: Vec<(u32, Bytes)>,
    dictionary: &Dictionary,
    session: Option<&mut Session>,
) -> FixMessage {
    let mut stamps: Vec<(u32, Bytes)> = vec![
        (
            BEGIN_STRING,
            Bytes::from_static(version.begin_string().as_bytes()),
        ),
        (MSG_TYPE, Bytes::copy_from_slice(msg_type.as_bytes())),
    ];
    if let Some(session) = session {
        stamps.extend(
            session
                .sender
                .clone()
                .map(|id| (SENDER_COMP_ID, Bytes::from(id))),
        );
        stamps.extend(
            session
                .target
                .clone()
                .map(|id| (TARGET_COMP_ID, Bytes::from(id))),
        );
        stamps.push((MSG_SEQ_NUM, Bytes::from(session.next_out.to_string())));
        stamps.push((SENDING_TIME, Bytes::from(sending_time(SystemTime::now()))));
        session.next_out += 1;
    }

    let (overrides, rest): (Vec<_>, Vec<_>) = fields
        .into_iter()
        .partition(|(tag, _)| STAMPED.contains(tag));
    let (other_header, body): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|(tag, _)| dictionary.is_header_field(*tag));
    let value_of = |tag: u32| {
        let given = overrides.iter().find(|(given, _)| *given == tag);
        given
            .or_else(|| stamps.iter().find(|(stamped, _)| *stamped == tag))
            .map(|(_, value)| (tag, value.clone()))
    };
    let header: Vec<_> = STAMPED.into_iter().filter_map(value_of).collect();

    FixMessage {
        fields: header
            .into_iter()
            .chain(other_header)
            .chain(body)
            .map(|(tag, value)| FixField {
                tag,
                value,
                in_group: false,
            })
            .collect(),
    }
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
