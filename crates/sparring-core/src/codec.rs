//! Codecs for protocols whose messages carry their own length: FIX now, SBE
//! later. Raw scenarios have no message boundaries and don't use one.

use bytes::BytesMut;

pub(crate) trait Codec {
    type Message;

    /// Takes one message off the front of `buffer`, or returns `Ok(None)`
    /// while it holds only part of one.
    fn decode(&self, buffer: &mut BytesMut) -> Result<Option<Self::Message>, Garbled>;

    /// Appends `message` to `out`, computing the framing fields it doesn't set.
    fn encode(&self, message: &Self::Message, out: &mut BytesMut);
}

/// Bytes that can't be read as a message of the protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Garbled {
    pub reason: String,
}

impl Garbled {
    pub(crate) fn new(reason: impl Into<String>) -> Garbled {
        Garbled {
            reason: reason.into(),
        }
    }
}
