//! FIX messages as a scenario writes them: what to send, or what to expect.

use regex::Regex;

#[derive(Debug, Clone)]
pub(crate) struct FixSpec {
    /// Dictionary name, or the raw `MsgType` for types the dictionary lacks.
    pub name: String,
    pub msg_type: String,
    /// In the order the scenario lists them.
    pub fields: Vec<FieldSpec>,
}

#[derive(Debug, Clone)]
pub(crate) struct FieldSpec {
    pub tag: u32,
    pub rule: Rule,
}

/// What a field holds on `send`, or must hold on `recv`.
#[derive(Debug, Clone)]
pub(crate) enum Rule {
    /// The raw wire value, enum names already resolved.
    Value(String),
    /// A `send` value built from captured messages.
    Template(Vec<Part>),
    Regex(Regex),
    OneOf(Vec<String>),
    Present,
    Absent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Text(String),
    /// `{{capture.Field}}`.
    Captured {
        capture: String,
        tag: u32,
    },
}

/// Why a template couldn't be filled: `order has no OrderQty (38)`.
pub(crate) struct Unfilled {
    pub capture: String,
    pub tag: u32,
}

/// The value of a template, reading captured messages through `lookup`.
pub(crate) fn fill<'m>(
    parts: &[Part],
    lookup: impl Fn(&str, u32) -> Option<&'m [u8]>,
) -> Result<Vec<u8>, Unfilled> {
    let mut value = Vec::new();
    for part in parts {
        match part {
            Part::Text(text) => value.extend_from_slice(text.as_bytes()),
            Part::Captured { capture, tag } => {
                let captured = lookup(capture, *tag).ok_or_else(|| Unfilled {
                    capture: capture.clone(),
                    tag: *tag,
                })?;
                value.extend_from_slice(captured);
            }
        }
    }
    Ok(value)
}
