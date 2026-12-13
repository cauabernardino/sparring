//! FIX tag=value framing, decoding and encoding.
//!
//! Decoding is lenient on purpose: unknown tags, fields out of order and
//! values outside a field's enum all decode, so the scenario can judge them.
//! Only a frame that can't be delimited (wrong `BodyLength`, wrong `CheckSum`)
//! is garbled.

use std::{fmt, sync::Arc};

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::codec::{Codec, Garbled};
use crate::fix::dictionary::{Dictionary, Member};

const SOH: u8 = 0x01;

/// Largest `BodyLength` accepted, so a garbled length can't make sparring
/// buffer forever.
const MAX_BODY_LENGTH: usize = 1 << 20;

/// Longest `8=…` or `9=…` field before the frame counts as garbled.
const MAX_PREFIX_FIELD: usize = 32;

/// `10=nnn` plus its SOH.
const TRAILER_LENGTH: usize = 7;

const BEGIN_STRING: u32 = 8;
const BODY_LENGTH: u32 = 9;
const MSG_TYPE: u32 = 35;
const CHECK_SUM: u32 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixMessage {
    /// Every field in wire order, header and trailer included.
    pub fields: Vec<FixField>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixField {
    pub tag: u32,
    pub value: Bytes,
    /// 0 for a field of the message itself, 1 for a field of a group entry,
    /// 2 for a field of a group inside that entry, and so on. Groups nested
    /// deeper than 255 levels stay at 255; no FIX dictionary goes near that.
    pub depth: u8,
    /// The first field of a group entry: the delimiter of the entry layout
    /// of the message that it is in.
    pub starts_entry: bool,
}

impl FixField {
    /// A field of the message itself, not of a group entry.
    pub(crate) fn plain(tag: u32, value: Bytes) -> FixField {
        FixField {
            tag,
            value,
            depth: 0,
            starts_entry: false,
        }
    }

    /// The same field, `depth` groups deep.
    pub(crate) fn at(self, depth: u8) -> FixField {
        FixField { depth, ..self }
    }
}

/// The fields of a message, or of one entry of a repeating group.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Scope<'m> {
    /// Starts with the fields of this scope. Fields after them, at a lower
    /// depth, are not part of it.
    fields: &'m [FixField],
    depth: u8,
}

impl<'m> Scope<'m> {
    /// The first field with `tag` in this scope, not in its groups.
    pub(crate) fn get(&self, tag: u32) -> Option<&'m [u8]> {
        self.own_fields()
            .find(|field| field.tag == tag && field.depth == self.depth)
            .map(|field| &field.value[..])
    }

    /// The entries of the group whose count field is `count`, as the codec
    /// split them. `None` when the count field is missing.
    pub(crate) fn entries(&self, count: u32) -> Option<Vec<Scope<'m>>> {
        let at = self
            .own_fields()
            .position(|field| field.tag == count && field.depth == self.depth)?;
        let entry_depth = self.depth.saturating_add(1);
        let group = &self.fields[at + 1..];
        let length = group
            .iter()
            .position(|field| field.depth < entry_depth)
            .unwrap_or(group.len());
        let starts: Vec<usize> = group[..length]
            .iter()
            .enumerate()
            .filter(|(_, field)| field.depth == entry_depth && field.starts_entry)
            .map(|(index, _)| index)
            .collect();
        let ends = starts.iter().skip(1).copied().chain([length]);
        Some(
            starts
                .iter()
                .zip(ends)
                .map(|(&start, end)| Scope {
                    fields: &group[start..end],
                    depth: entry_depth,
                })
                .collect(),
        )
    }

    /// The fields up to the end of this scope.
    fn own_fields(&self) -> impl Iterator<Item = &'m FixField> {
        let depth = self.depth;
        self.fields
            .iter()
            .take_while(move |field| field.depth >= depth)
    }
}

impl FixMessage {
    /// A message with `fields` in this order, none of them in a group.
    pub(crate) fn from_fields<V: Into<Bytes>>(fields: impl IntoIterator<Item = (u32, V)>) -> Self {
        FixMessage {
            fields: fields
                .into_iter()
                .map(|(tag, value)| FixField::plain(tag, value.into()))
                .collect(),
        }
    }

    /// The fields of the message itself, with a view into its groups.
    pub(crate) fn scope(&self) -> Scope<'_> {
        Scope {
            fields: &self.fields,
            depth: 0,
        }
    }

    /// The first field with `tag` of the message itself, not in a group.
    pub(crate) fn get(&self, tag: u32) -> Option<&[u8]> {
        self.scope().get(tag)
    }

    pub(crate) fn msg_type(&self) -> Option<&[u8]> {
        self.get(MSG_TYPE)
    }
}

/// The message as one line, `|` standing for SOH: `8=FIX.4.4|9=65|35=A|…`.
impl fmt::Display for FixMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for field in &self.fields {
            write!(f, "{}={}|", field.tag, wire_text(&field.value))?;
        }
        Ok(())
    }
}

/// FIX bytes as readable text, `|` standing for SOH.
pub(crate) fn wire_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\x01', "|")
}

pub(crate) struct FixCodec {
    dictionary: Arc<Dictionary>,
}

impl FixCodec {
    pub(crate) fn new(dictionary: Arc<Dictionary>) -> Self {
        FixCodec { dictionary }
    }

    fn fields(&self, frame: &[u8]) -> Result<Vec<FixField>, Garbled> {
        let mut fields: Vec<FixField> = Vec::new();
        let mut pos = 0;
        while pos < frame.len() {
            let eq = find(frame, b'=', pos)
                .ok_or_else(|| Garbled::new(format!("field without '=' at byte {pos}")))?;
            let tag = parse_number::<u32>(&frame[pos..eq]).ok_or_else(|| {
                Garbled::new(format!("tag '{}' is not a number", lossy(&frame[pos..eq])))
            })?;
            let start = eq + 1;
            let end = match self.data_length(tag, fields.last()) {
                Some(length) => {
                    let end = start + length;
                    if frame.get(end) != Some(&SOH) {
                        return Err(Garbled::new(format!(
                            "tag {tag} should hold {length} bytes of data followed by SOH"
                        )));
                    }
                    end
                }
                None => find(frame, SOH, start)
                    .ok_or_else(|| Garbled::new(format!("tag {tag} has no SOH after it")))?,
            };
            fields.push(FixField {
                tag,
                value: Bytes::copy_from_slice(&frame[start..end]),
                depth: 0,
                starts_entry: false,
            });
            pos = end + 1;
        }
        Ok(fields)
    }

    /// For a DATA field right after its LENGTH field, the length to read: its
    /// value may contain SOH.
    fn data_length(&self, tag: u32, previous: Option<&FixField>) -> Option<usize> {
        let is_data = self.dictionary.field_by_tag(tag)?.kind == "DATA";
        let previous = previous?;
        let is_length = self.dictionary.field_by_tag(previous.tag)?.kind == "LENGTH";
        (is_data && is_length)
            .then(|| parse_number(&previous.value))
            .flatten()
    }

    /// Marks the fields that belong to repeating group entries, following the
    /// message's layout in the dictionary. Unknown message types stay flat.
    fn mark_groups(&self, fields: &mut [FixField]) {
        let body = fields
            .iter()
            .find(|field| field.tag == MSG_TYPE)
            .and_then(|field| std::str::from_utf8(&field.value).ok())
            .and_then(|msg_type| self.dictionary.message_by_type(msg_type))
            .map(|message| message.body.as_slice())
            .unwrap_or_default();
        let layouts = [
            &self.dictionary.header[..],
            body,
            &self.dictionary.trailer[..],
        ];

        let mut index = 0;
        while index < fields.len() {
            let tag = fields[index].tag;
            index += 1;
            if let Some(entry) = layouts.iter().find_map(|layout| group_entry(layout, tag)) {
                let count = parse_number(&fields[index - 1].value).unwrap_or(0);
                index = mark_entries(fields, index, entry, count, 1);
            }
        }
    }
}

impl Codec for FixCodec {
    type Message = FixMessage;

    fn decode(&self, buffer: &mut BytesMut) -> Result<Option<FixMessage>, Garbled> {
        let Some(length) = frame_length(buffer)? else {
            return Ok(None);
        };
        // Parsed before it leaves the buffer, so a garbled frame stays there
        // for the failure report.
        let mut fields = self.fields(&buffer[..length])?;
        buffer.advance(length);
        self.mark_groups(&mut fields);
        Ok(Some(FixMessage { fields }))
    }

    fn encode(&self, message: &FixMessage, out: &mut BytesMut) {
        let value_of = |tag| message.fields.iter().find(|field| field.tag == tag);

        let mut body = BytesMut::new();
        for field in &message.fields {
            if !matches!(field.tag, BEGIN_STRING | BODY_LENGTH | CHECK_SUM) {
                put_field(&mut body, field.tag, &field.value);
            }
        }

        let start = out.len();
        if let Some(begin) = value_of(BEGIN_STRING) {
            put_field(out, BEGIN_STRING, &begin.value);
        }
        match value_of(BODY_LENGTH) {
            Some(given) => put_field(out, BODY_LENGTH, &given.value),
            None => put_field(out, BODY_LENGTH, body.len().to_string().as_bytes()),
        }
        out.put_slice(&body);
        match value_of(CHECK_SUM) {
            Some(given) => put_field(out, CHECK_SUM, &given.value),
            None => {
                let sum = checksum(&out[start..]);
                put_field(out, CHECK_SUM, format!("{sum:03}").as_bytes());
            }
        }
    }
}

/// The length of the first frame in `buffer` once all of it has arrived,
/// after checking `BodyLength` and `CheckSum`.
fn frame_length(buffer: &[u8]) -> Result<Option<usize>, Garbled> {
    let Some((body_start, body_length)) = body_bounds(buffer)? else {
        return Ok(None);
    };
    let trailer_start = body_start + body_length;
    let length = trailer_start + TRAILER_LENGTH;
    if buffer.len() < length {
        return Ok(None);
    }
    check_trailer(&buffer[..length], trailer_start, body_length)?;
    Ok(Some(length))
}

/// Where the body starts and how long it is, read from `8=…|9=…|`; `None`
/// while those two fields are still arriving.
fn body_bounds(buffer: &[u8]) -> Result<Option<(usize, usize)>, Garbled> {
    let start = &buffer[..buffer.len().min(2)];
    if !b"8=".starts_with(start) {
        return Err(Garbled::new(format!(
            "a FIX message starts with '8=', got {:?}",
            lossy(start)
        )));
    }
    let Some(begin_end) = field_end(buffer, 0, "BeginString (8)")? else {
        return Ok(None);
    };
    let length_start = begin_end + 1;
    let Some(length_end) = field_end(buffer, length_start, "BodyLength (9)")? else {
        return Ok(None);
    };
    let length = body_length(&buffer[length_start..length_end])?;
    Ok(Some((length_end + 1, length)))
}

/// The value of the second field, which must be a `BodyLength` within limits.
fn body_length(field: &[u8]) -> Result<usize, Garbled> {
    let (tag, value) = match find(field, b'=', 0) {
        Some(eq) => (&field[..eq], &field[eq + 1..]),
        None => (field, &b""[..]),
    };
    if tag != b"9" {
        return Err(Garbled::new(format!(
            "the second field must be BodyLength (9), got tag {}",
            lossy(tag)
        )));
    }
    let length: usize = parse_number(value)
        .ok_or_else(|| Garbled::new(format!("BodyLength '{}' is not a number", lossy(value))))?;
    if length > MAX_BODY_LENGTH {
        return Err(Garbled::new(format!(
            "BodyLength {length} is above the {MAX_BODY_LENGTH}-byte limit"
        )));
    }
    Ok(length)
}

/// Checks that `frame` ends in a `10=nnn|` trailer where `BodyLength` says,
/// carrying the right sum.
fn check_trailer(frame: &[u8], trailer_start: usize, body_length: usize) -> Result<(), Garbled> {
    let trailer = &frame[trailer_start..];
    if !trailer.starts_with(b"10=") || trailer.last() != Some(&SOH) {
        return Err(Garbled::new(format!(
            "BodyLength {body_length} does not end where CheckSum (10) starts"
        )));
    }
    let given = &trailer[3..TRAILER_LENGTH - 1];
    let computed = checksum(&frame[..trailer_start]);
    if parse_number::<u8>(given) != Some(computed) {
        return Err(Garbled::new(format!(
            "CheckSum {}, computed {computed:03}",
            lossy(given)
        )));
    }
    Ok(())
}

/// Where the field starting at `start` ends (its SOH), `None` while it is
/// still arriving.
fn field_end(buffer: &[u8], start: usize, name: &str) -> Result<Option<usize>, Garbled> {
    match find(buffer, SOH, start) {
        Some(end) if end - start <= MAX_PREFIX_FIELD => Ok(Some(end)),
        None if buffer.len() - start <= MAX_PREFIX_FIELD => Ok(None),
        _ => Err(Garbled::new(format!(
            "{name} is longer than {MAX_PREFIX_FIELD} bytes"
        ))),
    }
}

/// The entry layout of the group whose count field is `tag`, among the
/// top-level members of `layout`.
fn group_entry(layout: &[Member], tag: u32) -> Option<&[Member]> {
    layout.iter().find_map(|member| match member {
        Member::Group { count, entry } if *count == tag => Some(entry.as_slice()),
        _ => None,
    })
}

/// Gives `depth` to up to `count` entries of a group starting at `index`,
/// recursing into nested groups, and returns the index of the first field
/// after them. An entry starts with the delimiter (its first member) and runs
/// while the tags belong to it.
fn mark_entries(
    fields: &mut [FixField],
    mut index: usize,
    entry: &[Member],
    count: usize,
    depth: u8,
) -> usize {
    let Some(delimiter) = entry.first().map(Member::tag) else {
        return index;
    };
    let mut entries = 0;
    while entries < count
        && fields
            .get(index)
            .is_some_and(|field| field.tag == delimiter)
    {
        entries += 1;
        let mut first = true;
        while let Some(field) = fields.get_mut(index) {
            let Some(member) = entry.iter().find(|member| member.tag() == field.tag) else {
                break;
            };
            if field.tag == delimiter && !first {
                break;
            }
            field.starts_entry = first;
            first = false;
            field.depth = depth;
            index += 1;
            if let Member::Group { entry: nested, .. } = member {
                let nested_count = parse_number(&fields[index - 1].value).unwrap_or(0);
                index = mark_entries(fields, index, nested, nested_count, depth.saturating_add(1));
            }
        }
    }
    index
}

fn put_field(out: &mut BytesMut, tag: u32, value: &[u8]) {
    out.put_slice(tag.to_string().as_bytes());
    out.put_u8(b'=');
    out.put_slice(value);
    out.put_u8(SOH);
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

fn find(bytes: &[u8], needle: u8, from: usize) -> Option<usize> {
    bytes
        .get(from..)?
        .iter()
        .position(|&byte| byte == needle)
        .map(|at| from + at)
}

fn parse_number<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests;
