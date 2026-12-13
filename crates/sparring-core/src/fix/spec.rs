//! FIX messages as a scenario writes them, and the two shapes they take once
//! an action uses them: something to send, or something to expect.

use std::sync::Arc;

use regex::Regex;

use crate::fix::dictionary::Dictionary;

/// A message as written under `messages` or inline, before an action uses it.
#[derive(Debug, Clone)]
pub(crate) struct FixSpec {
    /// Dictionary name, or the raw `MsgType` for types the dictionary lacks.
    pub name: String,
    pub msg_type: String,
    /// In the order the scenario lists them.
    pub fields: Vec<FieldSpec>,
    /// The dictionary the fields were read with, for the names in errors.
    pub dictionary: Arc<Dictionary>,
}

#[derive(Debug, Clone)]
pub(crate) struct FieldSpec {
    pub tag: u32,
    pub rule: Rule,
    /// Line and column of the value, for errors found once an action uses it.
    pub at: Option<(usize, usize)>,
    /// Whether the field is the count field of a repeating group.
    pub counts_a_group: bool,
}

/// A repeating group: its entries, each a list of fields.
#[derive(Debug, Clone)]
pub(crate) struct Group<F> {
    /// The first field of each entry. The codec splits entries there.
    pub delimiter: u32,
    pub entries: Vec<Vec<F>>,
}

#[derive(Debug, Clone)]
pub(crate) enum Rule {
    /// The raw wire value, enum names already resolved. Works for both.
    Value(String),
    /// Send only: a value built from captured messages.
    Template(Vec<Part>),
    /// Recv only.
    Matcher(Matcher),
    /// The entries of a group, under its count field. Entry fields are in
    /// dictionary order.
    Group(Group<FieldSpec>),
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
    /// `{{capture.Field}}`, or `{{capture.Group[i].Field}}` through `path`.
    Captured {
        capture: String,
        path: Vec<Step>,
        tag: u32,
    },
}

/// One step into a group of a captured message: `NoPartyIDs[1]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub count: u32,
    /// From 0.
    pub index: usize,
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
    Group(Group<(u32, Value)>),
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
    /// Exactly these entries, in this order.
    Group(Group<(u32, Expect)>),
}

/// A field that doesn't fit the action using the message.
pub(crate) struct Misuse {
    pub at: Option<(usize, usize)>,
    pub reason: String,
}

impl FixSpec {
    /// The message as `send` writes it: no matchers, and each group as a
    /// non-empty list of entries that start with the delimiter.
    pub(crate) fn for_send(&self) -> Result<Outgoing, Vec<Misuse>> {
        let dictionary = &self.dictionary;
        let to_form: &ToForm<Value> = &|field| match &field.rule {
            Rule::Value(_) | Rule::Template(_) if field.counts_a_group => Err(format!(
                "write {} as a list of entries",
                dictionary.field_label(field.tag)
            )),
            Rule::Value(text) => Ok(Form::Leaf(Value::Text(text.clone()))),
            Rule::Template(parts) => Ok(Form::Leaf(Value::Template(parts.clone()))),
            Rule::Matcher(_) => Err("matchers work in recv only".to_owned()),
            Rule::Group(group) => {
                let count = dictionary.field_label(field.tag);
                if group.entries.is_empty() {
                    return Err(format!("leave {count} out to send no entries"));
                }
                let starts_right = |entry: &Vec<FieldSpec>| {
                    entry
                        .first()
                        .is_some_and(|first| first.tag == group.delimiter)
                };
                if !group.entries.iter().all(starts_right) {
                    return Err(format!(
                        "each {count} entry needs {}, its first field",
                        dictionary.field_label(group.delimiter)
                    ));
                }
                Ok(Form::Entries(group))
            }
        };
        let fields = convert(&self.fields, to_form, Value::Group)?;
        Ok(Outgoing {
            msg_type: self.msg_type.clone(),
            fields,
        })
    }

    /// The message as `recv` expects it; templates have no place there.
    pub(crate) fn for_recv(&self) -> Result<Expected, Vec<Misuse>> {
        let to_form: &ToForm<Expect> = &|field| match &field.rule {
            Rule::Value(text) => Ok(Form::Leaf(Expect::Equals(text.clone()))),
            Rule::Matcher(matcher) => Ok(Form::Leaf(Expect::Matching(matcher.clone()))),
            Rule::Template(_) => {
                Err("templates like '{{order.ClOrdID}}' work in send only".to_owned())
            }
            Rule::Group(group) => Ok(Form::Entries(group)),
        };
        let fields = convert(&self.fields, to_form, Expect::Group)?;
        Ok(Expected {
            name: self.name.clone(),
            msg_type: self.msg_type.clone(),
            fields,
        })
    }

    /// Each capture a template reads, with the position of its value.
    pub(crate) fn captures_read(&self) -> Vec<(Option<(usize, usize)>, &str)> {
        let mut read = Vec::new();
        captures_in(&self.fields, &mut read);
        read
    }
}

fn captures_in<'s>(fields: &'s [FieldSpec], read: &mut Vec<(Option<(usize, usize)>, &'s str)>) {
    for field in fields {
        match &field.rule {
            Rule::Template(parts) => {
                read.extend(parts.iter().filter_map(|part| match part {
                    Part::Captured { capture, .. } => Some((field.at, capture.as_str())),
                    Part::Text(_) => None,
                }));
            }
            Rule::Group(group) => {
                for entry in &group.entries {
                    captures_in(entry, read);
                }
            }
            Rule::Value(_) | Rule::Matcher(_) => {}
        }
    }
}

/// What a field becomes in the send or recv form of a message.
enum Form<'s, T> {
    Leaf(T),
    /// A group, whose entries `convert` converts in turn.
    Entries(&'s Group<FieldSpec>),
}

/// Turns one field into its send or recv form, or says why it cannot. The
/// form can borrow the field.
type ToForm<'a, T> = dyn for<'s> Fn(&'s FieldSpec) -> Result<Form<'s, T>, String> + 'a;

/// Every field run through `to_form`, groups entry by entry, or every field
/// that it refuses.
fn convert<T>(
    fields: &[FieldSpec],
    to_form: &ToForm<T>,
    group: fn(Group<(u32, T)>) -> T,
) -> Result<Vec<(u32, T)>, Vec<Misuse>> {
    let mut converted = Vec::with_capacity(fields.len());
    let mut misuses = Vec::new();
    for field in fields {
        let form = match to_form(field) {
            Ok(Form::Leaf(form)) => form,
            Ok(Form::Entries(written)) => {
                let mut entries = Vec::with_capacity(written.entries.len());
                for entry in &written.entries {
                    match convert(entry, to_form, group) {
                        Ok(entry) => entries.push(entry),
                        Err(more) => misuses.extend(more),
                    }
                }
                group(Group {
                    delimiter: written.delimiter,
                    entries,
                })
            }
            Err(reason) => {
                misuses.push(Misuse {
                    at: field.at,
                    reason,
                });
                continue;
            }
        };
        converted.push((field.tag, form));
    }
    if misuses.is_empty() {
        Ok(converted)
    } else {
        Err(misuses)
    }
}

/// A captured field that a template could not read.
pub(crate) struct Unfilled {
    pub capture: String,
    pub path: Vec<Step>,
    pub tag: u32,
}

impl Unfilled {
    /// `order has no OrderQty (38)`, `order has no NoPartyIDs[1].PartyID (448)`.
    pub(crate) fn describe(&self, dictionary: &Dictionary) -> String {
        let steps: String = self
            .path
            .iter()
            .map(|step| {
                let name = dictionary
                    .field_by_tag(step.count)
                    .map_or_else(|| step.count.to_string(), |field| field.name.clone());
                format!("{name}[{}].", step.index)
            })
            .collect();
        format!(
            "{} has no {steps}{}",
            self.capture,
            dictionary.field_label(self.tag)
        )
    }
}

/// The value of a template, reading captured fields through `lookup`.
pub(crate) fn fill<'m>(
    parts: &[Part],
    lookup: impl Fn(&str, &[Step], u32) -> Option<&'m [u8]>,
) -> Result<Vec<u8>, Unfilled> {
    let mut value = Vec::new();
    for part in parts {
        match part {
            Part::Text(text) => value.extend_from_slice(text.as_bytes()),
            Part::Captured { capture, path, tag } => {
                let captured = lookup(capture, path, *tag).ok_or_else(|| Unfilled {
                    capture: capture.clone(),
                    path: path.clone(),
                    tag: *tag,
                })?;
                value.extend_from_slice(captured);
            }
        }
    }
    Ok(value)
}
