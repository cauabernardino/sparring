//! The FIX parts of a scenario: dictionary, session and messages written as
//! field maps.

use std::path::PathBuf;

use regex::Regex;

use super::*;
use crate::fix::{
    dictionary::{Field, Member, Placement, place},
    spec::{FieldSpec, Group, Matcher, Part, Rule, Step},
};

const SESSION_KEYS: &[&str] = &[
    "sender_comp_id",
    "target_comp_id",
    "heartbeat",
    "next_out_seq_num",
    "next_in_seq_num",
];
const MATCHERS: &[&str] = &["regex", "one_of", "present", "absent"];

/// A message type a field map names.
struct MessageType<'d> {
    name: String,
    msg_type: String,
    /// The dictionary's layout for it; `None` for custom types.
    body: Option<&'d [Member]>,
}

/// Where the fields of a map go: a message, or an entry of a group.
#[derive(Clone, Copy)]
enum Layout<'a> {
    Message(&'a MessageType<'a>),
    Entry { count: u32, entry: &'a [Member] },
}

/// Longest `MsgType` accepted for a type the dictionary doesn't define.
const MAX_CUSTOM_MSG_TYPE: usize = 3;

impl Parser<'_> {
    pub(super) fn fix_setup(
        &mut self,
        version: FixVersion,
        protocol: &MarkedYaml,
        dictionary: Option<&MarkedYaml>,
        session: Option<&MarkedYaml>,
    ) -> Option<FixSetup> {
        let dictionary = match dictionary {
            Some(node) => self.dictionary_file(version, node)?,
            None => match Dictionary::builtin(version) {
                Ok(dictionary) => dictionary,
                Err(err) => {
                    let reason = err
                        .diagnostics
                        .first()
                        .map(|d| d.message.as_str())
                        .unwrap_or_default();
                    self.error(
                        protocol,
                        format!(
                            "the built-in {} dictionary failed to load: {reason}",
                            version.protocol()
                        ),
                    );
                    return None;
                }
            },
        };
        let session = match session {
            Some(node) => self.session(node),
            None => Some(SessionConfig::default()),
        };
        Some(FixSetup {
            version,
            dictionary,
            session,
        })
    }

    fn dictionary_file(
        &mut self,
        version: FixVersion,
        node: &MarkedYaml,
    ) -> Option<Arc<Dictionary>> {
        let Some(written) = as_str(node) else {
            self.error(
                node,
                format!("'dictionary' must be a file path, found {}", describe(node)),
            );
            return None;
        };
        let path = match self.base_dir {
            Some(dir) => dir.join(written),
            None => PathBuf::from(written),
        };
        let xml = match fs::read_to_string(&path) {
            Ok(xml) => xml,
            Err(err) => {
                self.error(
                    node,
                    format!("cannot read dictionary '{}': {err}", path.display()),
                );
                return None;
            }
        };
        match Dictionary::for_version(version, &xml) {
            Ok(dictionary) => Some(Arc::new(dictionary)),
            Err(err) => {
                for diagnostic in err.diagnostics {
                    let at = match (diagnostic.line, diagnostic.column) {
                        (Some(line), Some(column)) => format!(":{line}:{column}"),
                        _ => String::new(),
                    };
                    self.error(
                        node,
                        format!("{}{at}: {}", path.display(), diagnostic.message),
                    );
                }
                None
            }
        }
    }

    /// `None` for `session: none`. Invalid keys are reported and the rest kept.
    fn session(&mut self, node: &MarkedYaml) -> Option<SessionConfig> {
        let map = match &node.data {
            YamlData::Value(Scalar::String(text)) if text == "none" => return None,
            YamlData::Mapping(map) => map,
            _ => {
                self.error(
                    node,
                    format!(
                        "'session' must be 'none' or a map with these keys: {}",
                        SESSION_KEYS.join(", ")
                    ),
                );
                return Some(SessionConfig::default());
            }
        };
        let mut session = SessionConfig::default();
        for (key, value) in map {
            let Some(name) = as_str(key) else {
                self.error(key, format!("keys must be text, found {}", describe(key)));
                continue;
            };
            let slot = match name {
                "sender_comp_id" => &mut session.sender_comp_id,
                "target_comp_id" => &mut session.target_comp_id,
                "heartbeat" => {
                    if let Some(heartbeat) = self.heartbeat(value) {
                        session.heartbeat = heartbeat;
                    }
                    continue;
                }
                "next_out_seq_num" => {
                    session.next_out_seq_num = self.seq_num(name, value);
                    continue;
                }
                "next_in_seq_num" => {
                    session.next_in_seq_num = self.seq_num(name, value);
                    continue;
                }
                other => {
                    self.unknown(key, "session key", other, SESSION_KEYS);
                    continue;
                }
            };
            match &value.data {
                YamlData::Value(scalar) if !matches!(scalar, Scalar::Null) => {
                    *slot = Some(self.scalar_value(value, scalar));
                }
                _ => self.error(
                    value,
                    format!("'{name}' must be text, found {}", describe(value)),
                ),
            }
        }
        Some(session)
    }

    /// `on` or `off`. YAML 1.2 reads these as text. `true` and `false` also work.
    fn heartbeat(&mut self, node: &MarkedYaml) -> Option<Heartbeat> {
        let found = match &node.data {
            YamlData::Value(Scalar::String(text)) if text == "on" => return Some(Heartbeat::On),
            YamlData::Value(Scalar::String(text)) if text == "off" => return Some(Heartbeat::Off),
            YamlData::Value(Scalar::Boolean(true)) => return Some(Heartbeat::On),
            YamlData::Value(Scalar::Boolean(false)) => return Some(Heartbeat::Off),
            YamlData::Value(Scalar::String(text)) => format!("'{text}'"),
            _ => describe(node).to_owned(),
        };
        self.error(
            node,
            format!("'heartbeat' must be on or off, found {found}"),
        );
        None
    }

    /// A MsgSeqNum to start from: a whole number of 1 or more.
    fn seq_num(&mut self, name: &str, node: &MarkedYaml) -> Option<u64> {
        let found = match &node.data {
            YamlData::Value(Scalar::Integer(n)) => match u64::try_from(*n) {
                Ok(seq) if seq >= 1 => return Some(seq),
                _ => n.to_string(),
            },
            YamlData::Value(Scalar::String(text)) => format!("'{text}'"),
            _ => describe(node).to_owned(),
        };
        self.error(
            node,
            format!("'{name}' must be a whole number of 1 or more, found {found}"),
        );
        None
    }

    /// A message written as `{ <MessageType>: { <Field>: <value or matcher> } }`.
    pub(super) fn field_map(&mut self, node: &MarkedYaml) -> Option<Arc<FixSpec>> {
        let dictionary = self.fix_dictionary(node)?;
        let (type_key, fields) = self.single_entry(
            node,
            "a FIX message is a map with one key, its type, e.g. 'NewOrderSingle: { ClOrdID: X }'",
        )?;
        let message = self.message_type(type_key, &dictionary)?;
        let field_nodes = match &fields.data {
            YamlData::Value(Scalar::Null) => None,
            YamlData::Mapping(map) => Some(map),
            _ => {
                self.error(
                    fields,
                    format!(
                        "the fields of {} must be a map of Field: value",
                        message.name
                    ),
                );
                return None;
            }
        };
        let fields = field_nodes
            .into_iter()
            .flatten()
            .filter_map(|(key, value)| {
                self.field_spec(key, value, Layout::Message(&message), &dictionary)
            })
            .collect();
        Some(Arc::new(FixSpec {
            name: message.name,
            msg_type: message.msg_type,
            fields,
            dictionary,
        }))
    }

    /// The dictionary of a FIX scenario; field maps are an error otherwise.
    fn fix_dictionary(&mut self, node: &MarkedYaml) -> Option<Arc<Dictionary>> {
        match &self.protocol {
            Some(Protocol::Fix(fix)) => Some(Arc::clone(&fix.dictionary)),
            Some(Protocol::Raw) => {
                self.error(
                    node,
                    "messages written as field maps need a FIX protocol, e.g. 'protocol: fix44'",
                );
                None
            }
            None => None,
        }
    }

    /// The only key and value of a map, or `error` at the map.
    fn single_entry<'n, 'y>(
        &mut self,
        node: &'n MarkedYaml<'y>,
        error: &str,
    ) -> Option<(&'n MarkedYaml<'y>, &'n MarkedYaml<'y>)> {
        let YamlData::Mapping(map) = &node.data else {
            return None;
        };
        let mut entries = map.iter();
        match (entries.next(), entries.next()) {
            (Some(entry), None) => Some(entry),
            _ => {
                self.error(node, error);
                None
            }
        }
    }

    /// A message type by dictionary name or `MsgType`, or a short custom one.
    fn message_type<'d>(
        &mut self,
        key: &MarkedYaml,
        dictionary: &'d Dictionary,
    ) -> Option<MessageType<'d>> {
        let text = self.key_text(key)?;
        if let Some(message) = dictionary
            .message(&text)
            .or_else(|| dictionary.message_by_type(&text))
        {
            return Some(MessageType {
                name: message.name.clone(),
                msg_type: message.msg_type.clone(),
                body: Some(&message.body),
            });
        }
        if text.len() <= MAX_CUSTOM_MSG_TYPE && text.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Some(MessageType {
                name: text.clone(),
                msg_type: text,
                body: None,
            });
        }
        let known: Vec<&str> = dictionary.message_names().collect();
        let hint = did_you_mean(&text, &known);
        self.error(key, format!("unknown message type '{text}'{hint}"));
        None
    }

    /// One `Field: value` entry, checked against its layout. A list under a
    /// count field is a group.
    fn field_spec(
        &mut self,
        key: &MarkedYaml,
        value: &MarkedYaml,
        layout: Layout,
        dictionary: &Dictionary,
    ) -> Option<FieldSpec> {
        let (tag, field) = self.field_key(key, dictionary)?;
        let label = dictionary.field_label(tag);
        let is_list = matches!(value.data, YamlData::Sequence(_));
        let placement = match layout {
            Layout::Message(message) => match message.body {
                Some(body) => dictionary.placement(body, tag),
                None if is_list => {
                    self.error(value, "groups need a message type from the dictionary");
                    return None;
                }
                None => Placement::Field,
            },
            Layout::Entry { count, entry } => match place(&[entry], tag) {
                Placement::Unlisted => {
                    let group = dictionary.field_label(count);
                    self.error(key, format!("{label} is not part of a {group} entry"));
                    return None;
                }
                placement => placement,
            },
        };

        if let YamlData::Sequence(items) = &value.data {
            let Placement::Count(entry) = placement else {
                self.error(value, format!("{label} is not a repeating group"));
                return None;
            };
            let group = self.group(tag, items, entry, dictionary)?;
            return Some(FieldSpec {
                tag,
                rule: Rule::Group(group),
                at: position(value),
                counts_a_group: true,
            });
        }
        match (placement, layout) {
            (Placement::InGroup(count), _) => {
                let group = dictionary.field_label(count);
                self.error(key, format!("{label} belongs in an entry of {group}"));
                return None;
            }
            (Placement::Unlisted, Layout::Message(message)) => {
                let at = self.location(key);
                self.warnings.push(Warning::new(format!(
                    "{at}{label} is not part of {} in the dictionary",
                    message.name
                )));
            }
            _ => {}
        }
        let rule = self.rule(value, field, &label, dictionary)?;
        Some(FieldSpec {
            tag,
            rule,
            at: position(value),
            counts_a_group: matches!(placement, Placement::Count(_)),
        })
    }

    /// The entries of the group whose count field is `count`. Their fields
    /// are put in the dictionary order of `entry`.
    fn group(
        &mut self,
        count: u32,
        items: &[MarkedYaml],
        entry: &[Member],
        dictionary: &Dictionary,
    ) -> Option<Group<FieldSpec>> {
        let label = dictionary.field_label(count);
        let Some(delimiter) = entry.first().map(Member::tag) else {
            let at = items.first();
            self.error_at(
                at.and_then(position),
                format!("the dictionary defines no fields for {label}"),
            );
            return None;
        };
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            let YamlData::Mapping(map) = &item.data else {
                self.error(item, format!("each {label} entry must be a map of fields"));
                continue;
            };
            let mut fields: Vec<FieldSpec> = map
                .iter()
                .filter_map(|(key, value)| {
                    self.field_spec(key, value, Layout::Entry { count, entry }, dictionary)
                })
                .collect();
            fields.sort_by_key(|field| entry.iter().position(|member| member.tag() == field.tag));
            entries.push(fields);
        }
        Some(Group { delimiter, entries })
    }

    /// A message type named on its own (`recv: Logout`), with no fields listed.
    pub(super) fn bare_message_type(&self, name: &str) -> Option<Arc<FixSpec>> {
        let Some(Protocol::Fix(fix)) = &self.protocol else {
            return None;
        };
        let message = fix.dictionary.message(name)?;
        Some(Arc::new(FixSpec {
            name: message.name.clone(),
            msg_type: message.msg_type.clone(),
            fields: Vec::new(),
            dictionary: Arc::clone(&fix.dictionary),
        }))
    }

    /// A field written by dictionary name or tag number.
    fn field_key<'d>(
        &mut self,
        key: &MarkedYaml,
        dictionary: &'d Dictionary,
    ) -> Option<(u32, Option<&'d Field>)> {
        let text = self.key_text(key)?;
        if let Ok(tag) = text.parse::<u32>() {
            return Some((tag, dictionary.field_by_tag(tag)));
        }
        if let Some(field) = dictionary.field(&text) {
            return Some((field.tag, Some(field)));
        }
        let known: Vec<&str> = dictionary.field_names().collect();
        let hint = did_you_mean(&text, &known);
        self.error(key, format!("unknown field '{text}'{hint}"));
        None
    }

    fn rule(
        &mut self,
        node: &MarkedYaml,
        field: Option<&Field>,
        label: &str,
        dictionary: &Dictionary,
    ) -> Option<Rule> {
        match &node.data {
            YamlData::Mapping(_) => self.matcher(node, field).map(Rule::Matcher),
            YamlData::Value(Scalar::Null) => {
                self.error(
                    node,
                    format!("{label} needs a value; write '{{ absent }}' to expect it missing"),
                );
                None
            }
            YamlData::Value(scalar) => {
                let text = self.scalar_value(node, scalar);
                if !text.contains("{{") {
                    return Some(Rule::Value(self.enum_value(node, field, text)));
                }
                match template(&text, dictionary) {
                    Ok(parts) => Some(Rule::Template(parts)),
                    Err(message) => {
                        self.error(node, message);
                        None
                    }
                }
            }
            _ => {
                self.error(
                    node,
                    format!(
                        "{label} must be a value or a matcher like '{{ regex: ... }}', found {}",
                        describe(node)
                    ),
                );
                None
            }
        }
    }

    fn matcher(&mut self, node: &MarkedYaml, field: Option<&Field>) -> Option<Matcher> {
        let one_key = format!(
            "a matcher has exactly one key, one of: {}",
            MATCHERS.join(", ")
        );
        let (key, value) = self.single_entry(node, &one_key)?;
        let Some(name) = as_str(key) else {
            self.error(key, format!("keys must be text, found {}", describe(key)));
            return None;
        };
        match name {
            "regex" => self.regex(value),
            "one_of" => self.one_of(value, field),
            "present" | "absent" => {
                if !matches!(value.data, YamlData::Value(Scalar::Null)) {
                    self.error(
                        value,
                        format!("'{name}' takes no value: write '{{ {name} }}'"),
                    );
                    return None;
                }
                Some(if name == "present" {
                    Matcher::Present
                } else {
                    Matcher::Absent
                })
            }
            other => {
                self.unknown(key, "matcher", other, MATCHERS);
                None
            }
        }
    }

    fn regex(&mut self, value: &MarkedYaml) -> Option<Matcher> {
        let Some(pattern) = as_str(value) else {
            self.error(
                value,
                format!("'regex' needs a pattern as text, found {}", describe(value)),
            );
            return None;
        };
        match Regex::new(pattern) {
            Ok(regex) => Some(Matcher::Regex(regex)),
            Err(err) => {
                self.error(value, format!("invalid regex: {err}"));
                None
            }
        }
    }

    fn one_of(&mut self, value: &MarkedYaml, field: Option<&Field>) -> Option<Matcher> {
        let YamlData::Sequence(items) = &value.data else {
            self.error(
                value,
                format!("'one_of' needs a list of values, found {}", describe(value)),
            );
            return None;
        };
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            match &item.data {
                YamlData::Value(scalar) if !matches!(scalar, Scalar::Null) => {
                    let text = self.scalar_value(item, scalar);
                    values.push(self.enum_value(item, field, text));
                }
                _ => self.error(
                    item,
                    format!("'one_of' takes plain values, found {}", describe(item)),
                ),
            }
        }
        Some(Matcher::OneOf(values))
    }

    /// The raw value for an enum field written by name; values the dictionary
    /// doesn't know are kept as written, with a warning.
    fn enum_value(&mut self, node: &MarkedYaml, field: Option<&Field>, text: String) -> String {
        let Some(field) = field.filter(|field| field.has_values()) else {
            return text;
        };
        if let Some(value) = field.resolve(&text) {
            return value.to_owned();
        }
        let at = self.location(node);
        self.warnings.push(Warning::new(format!(
            "{at}'{text}' is not a value of {} ({}); used as written",
            field.name, field.tag
        )));
        text
    }

    /// A scalar as FIX text: numbers exactly as written (`100.50` stays
    /// `100.50`), booleans as `Y`/`N`.
    fn scalar_value(&self, node: &MarkedYaml, scalar: &Scalar) -> String {
        match scalar {
            Scalar::Boolean(true) => "Y".to_owned(),
            Scalar::Boolean(false) => "N".to_owned(),
            Scalar::Integer(_) | Scalar::FloatingPoint(_) => {
                let (start, end) = (node.span.start.index(), node.span.end.index());
                self.source.chars().skip(start).take(end - start).collect()
            }
            other => scalar_text(other),
        }
    }

    /// A map key naming a message type or field: text, or a number (`5001:`).
    fn key_text(&mut self, key: &MarkedYaml) -> Option<String> {
        match &key.data {
            YamlData::Value(Scalar::String(text)) => Some(text.to_string()),
            YamlData::Value(Scalar::Integer(n)) if *n >= 0 => Some(n.to_string()),
            _ => {
                self.error(
                    key,
                    format!("expected a name or tag number, found {}", describe(key)),
                );
                None
            }
        }
    }
}

/// `"EX-{{order.ClOrdID}}"` split into text and captured fields.
fn template(text: &str, dictionary: &Dictionary) -> Result<Vec<Part>, String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        if open > 0 {
            parts.push(Part::Text(rest[..open].to_owned()));
        }
        let after = &rest[open + 2..];
        let close = after
            .find("}}")
            .ok_or_else(|| format!("'{{{{' in '{text}' has no closing '}}}}'"))?;
        parts.push(captured(after[..close].trim(), dictionary)?);
        rest = &after[close + 2..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest.to_owned()));
    }
    Ok(parts)
}

/// `capture.Field` (or `capture.38`), or `capture.Group[i].Field`, from
/// inside `{{ }}`.
fn captured(inner: &str, dictionary: &Dictionary) -> Result<Part, String> {
    let Some((capture, reference)) = inner
        .split_once('.')
        .filter(|(capture, _)| is_identifier(capture))
    else {
        return Err(format!(
            "'{{{{{inner}}}}}' must look like '{{{{capture.Field}}}}'"
        ));
    };
    let (groups, field) = match reference.rsplit_once('.') {
        Some((groups, field)) => (Some(groups), field),
        None => (None, reference),
    };
    let path = groups
        .into_iter()
        .flat_map(|groups| groups.split('.'))
        .map(|step| group_step(step, inner, dictionary))
        .collect::<Result<_, _>>()?;
    Ok(Part::Captured {
        capture: capture.to_owned(),
        path,
        tag: field_tag(field, inner, dictionary)?,
    })
}

/// `NoPartyIDs[1]` in a template: a group of the dictionary and an entry.
/// One count field can have other entry layouts in other messages, so the
/// codec splits the entries of the captured message at run time.
fn group_step(step: &str, inner: &str, dictionary: &Dictionary) -> Result<Step, String> {
    let (name, index) = match step.strip_suffix(']').and_then(|step| step.split_once('[')) {
        Some((name, index)) => (name, index.parse::<usize>().ok()),
        None => (step, None),
    };
    let count = field_tag(name, inner, dictionary)?;
    if dictionary.group_entry(count).is_none() {
        return Err(format!(
            "'{name}' in '{{{{{inner}}}}}' is not a repeating group"
        ));
    }
    let Some(index) = index else {
        return Err(format!(
            "'{step}' in '{{{{{inner}}}}}' needs an entry, like {name}[0]"
        ));
    };
    Ok(Step { count, index })
}

/// A field in a template, by dictionary name or tag number.
fn field_tag(field: &str, inner: &str, dictionary: &Dictionary) -> Result<u32, String> {
    if let Ok(tag) = field.parse::<u32>() {
        return Ok(tag);
    }
    match dictionary.field(field) {
        Some(found) => Ok(found.tag),
        None => {
            let known: Vec<&str> = dictionary.field_names().collect();
            let hint = did_you_mean(field, &known);
            Err(format!(
                "unknown field '{field}' in '{{{{{inner}}}}}'{hint}"
            ))
        }
    }
}
