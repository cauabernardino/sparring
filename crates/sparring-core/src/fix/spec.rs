//! FIX messages as a scenario writes them, and the two shapes they take once
//! an action uses them: something to send, or something to expect.

use regex::Regex;

/// A message as written under `messages` or inline, before an action uses it.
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
    /// Line and column of the value, for errors found once an action uses it.
    pub at: Option<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub(crate) enum Rule {
    /// The raw wire value, enum names already resolved. Works for both.
    Value(String),
    /// Send only: a value built from captured messages.
    Template(Vec<Part>),
    /// Recv only.
    Matcher(Matcher),
}

/// What a received field must hold, besides an exact value.
#[derive(Debug, Clone)]
pub(crate) enum Matcher {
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

/// A message for `send`.
#[derive(Debug, Clone)]
pub(crate) struct Outgoing {
    pub msg_type: String,
    pub fields: Vec<(u32, Value)>,
}

#[derive(Debug, Clone)]
pub(crate) enum Value {
    Text(String),
    Template(Vec<Part>),
}

/// A message for `recv`.
#[derive(Debug, Clone)]
pub(crate) struct Expected {
    pub name: String,
    pub msg_type: String,
    pub fields: Vec<(u32, Expect)>,
}

#[derive(Debug, Clone)]
pub(crate) enum Expect {
    Equals(String),
    Matching(Matcher),
}

/// A field that doesn't fit the action using the message.
pub(crate) struct Misuse {
    pub at: Option<(usize, usize)>,
    pub reason: &'static str,
}

impl FixSpec {
    /// The message as `send` writes it; matchers have no place there.
    pub(crate) fn for_send(&self) -> Result<Outgoing, Vec<Misuse>> {
        let mut misuses = Vec::new();
        let mut fields = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            match &field.rule {
                Rule::Value(text) => fields.push((field.tag, Value::Text(text.clone()))),
                Rule::Template(parts) => fields.push((field.tag, Value::Template(parts.clone()))),
                Rule::Matcher(_) => misuses.push(Misuse {
                    at: field.at,
                    reason: "matchers work in recv only",
                }),
            }
        }
        if misuses.is_empty() {
            Ok(Outgoing {
                msg_type: self.msg_type.clone(),
                fields,
            })
        } else {
            Err(misuses)
        }
    }

    /// The message as `recv` expects it; templates have no place there.
    pub(crate) fn for_recv(&self) -> Result<Expected, Vec<Misuse>> {
        let mut misuses = Vec::new();
        let mut fields = Vec::with_capacity(self.fields.len());
        for field in &self.fields {
            match &field.rule {
                Rule::Value(text) => fields.push((field.tag, Expect::Equals(text.clone()))),
                Rule::Matcher(matcher) => {
                    fields.push((field.tag, Expect::Matching(matcher.clone())));
                }
                Rule::Template(_) => misuses.push(Misuse {
                    at: field.at,
                    reason: "templates like '{{order.ClOrdID}}' work in send only",
                }),
            }
        }
        if misuses.is_empty() {
            Ok(Expected {
                name: self.name.clone(),
                msg_type: self.msg_type.clone(),
                fields,
            })
        } else {
            Err(misuses)
        }
    }

    /// Each capture a template reads, with the position of its value.
    pub(crate) fn captures_read(&self) -> impl Iterator<Item = (Option<(usize, usize)>, &str)> {
        self.fields.iter().flat_map(|field| {
            let parts = match &field.rule {
                Rule::Template(parts) => parts.as_slice(),
                _ => &[],
            };
            parts.iter().filter_map(move |part| match part {
                Part::Captured { capture, .. } => Some((field.at, capture.as_str())),
                Part::Text(_) => None,
            })
        })
    }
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
