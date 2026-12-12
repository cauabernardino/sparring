//! The FIX parts of a scenario: dictionary, session and messages written as
//! field maps (local/specs/fix.md §3–§8).

use std::path::PathBuf;

use regex::Regex;

use super::*;
use crate::fix::{
    dictionary::{Field, Placement},
    spec::{FieldSpec, Part, Rule},
};

const SESSION_KEYS: &[&str] = &["sender_comp_id", "target_comp_id"];
const MATCHERS: &[&str] = &["regex", "one_of", "present", "absent"];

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
                    "'session' must be 'none' or a map with sender_comp_id and target_comp_id",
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
                    self.error(key, "'heartbeat' is available from 0.2.0");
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

    /// A message written as `{ <MessageType>: { <Field>: <value or matcher> } }`.
    pub(super) fn field_map(&mut self, node: &MarkedYaml) -> Option<Parsed> {
        let dictionary = match &self.protocol {
            Some(Protocol::Fix(fix)) => Arc::clone(&fix.dictionary),
            Some(Protocol::Raw) => {
                self.error(
                    node,
                    "messages written as field maps need a FIX protocol, e.g. 'protocol: fix44'",
                );
                return None;
            }
            None => return None,
        };
        let YamlData::Mapping(map) = &node.data else {
            return None;
        };
        let mut entries = map.iter();
        let (Some((type_key, fields)), None) = (entries.next(), entries.next()) else {
            self.error(
                node,
                "a FIX message is a map with one key, its type, e.g. 'NewOrderSingle: { ClOrdID: X }'",
            );
            return None;
        };

        let type_text = self.key_text(type_key)?;
        let (name, msg_type, body) = if let Some(message) = dictionary
            .message(&type_text)
            .or_else(|| dictionary.message_by_type(&type_text))
        {
            (
                message.name.clone(),
                message.msg_type.clone(),
                Some(message.body.as_slice()),
            )
        } else if type_text.len() <= MAX_CUSTOM_MSG_TYPE
            && type_text.chars().all(|c| c.is_ascii_alphanumeric())
        {
            (type_text.clone(), type_text.clone(), None)
        } else {
            let known: Vec<&str> = dictionary.message_names().collect();
            let hint = suggestion(&type_text, &known)
                .map(|s| format!(", did you mean '{s}'?"))
                .unwrap_or_default();
            self.error(
                type_key,
                format!("unknown message type '{type_text}'{hint}"),
            );
            return None;
        };

        let mut parsed = Parsed {
            body: MessageBody::Raw(Bytes::new()),
            matchers: Vec::new(),
            templates: Vec::new(),
        };
        let mut specs = Vec::new();
        let field_nodes = match &fields.data {
            YamlData::Value(Scalar::Null) => None,
            YamlData::Mapping(map) => Some(map),
            _ => {
                self.error(
                    fields,
                    format!("the fields of {name} must be a map of Field: value"),
                );
                return None;
            }
        };
        for (key, value) in field_nodes.into_iter().flatten() {
            let Some((tag, field)) = self.field_key(key, &dictionary) else {
                continue;
            };
            let label = match field {
                Some(field) => format!("{} ({tag})", field.name),
                None => format!("tag {tag}"),
            };
            if let Some(body) = body {
                match dictionary.placement(body, tag) {
                    Placement::Field => {}
                    Placement::Group => {
                        self.error(key, "repeating groups are available from 0.2.0");
                        continue;
                    }
                    Placement::Unlisted => {
                        let at = self.location(key);
                        self.warnings.push(Warning::new(format!(
                            "{at}{label} is not part of {name} in the dictionary"
                        )));
                    }
                }
            }
            if let Some(rule) = self.rule(value, field, &label, &dictionary, &mut parsed) {
                specs.push(FieldSpec { tag, rule });
            }
        }

        parsed.body = MessageBody::Fix(Arc::new(FixSpec {
            name,
            msg_type,
            fields: specs,
        }));
        Some(parsed)
    }

    /// A message type named on its own (`recv: Logout`), with no fields listed.
    pub(super) fn bare_message_type(&self, name: &str) -> Option<Parsed> {
        let Some(Protocol::Fix(fix)) = &self.protocol else {
            return None;
        };
        let message = fix.dictionary.message(name)?;
        Some(Parsed {
            body: MessageBody::Fix(Arc::new(FixSpec {
                name: message.name.clone(),
                msg_type: message.msg_type.clone(),
                fields: Vec::new(),
            })),
            matchers: Vec::new(),
            templates: Vec::new(),
        })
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
        let hint = suggestion(&text, &known)
            .map(|s| format!(", did you mean '{s}'?"))
            .unwrap_or_default();
        self.error(key, format!("unknown field '{text}'{hint}"));
        None
    }

    fn rule(
        &mut self,
        node: &MarkedYaml,
        field: Option<&Field>,
        label: &str,
        dictionary: &Dictionary,
        parsed: &mut Parsed,
    ) -> Option<Rule> {
        match &node.data {
            YamlData::Mapping(_) => {
                let rule = self.matcher(node, field)?;
                parsed.matchers.push(position(node));
                Some(rule)
            }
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
                    Ok(parts) => {
                        for part in &parts {
                            if let Part::Captured { capture, .. } = part {
                                parsed.templates.push((position(node), capture.clone()));
                            }
                        }
                        Some(Rule::Template(parts))
                    }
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

    fn matcher(&mut self, node: &MarkedYaml, field: Option<&Field>) -> Option<Rule> {
        let YamlData::Mapping(map) = &node.data else {
            return None;
        };
        let mut entries = map.iter();
        let (Some((key, value)), None) = (entries.next(), entries.next()) else {
            self.error(
                node,
                format!(
                    "a matcher has exactly one key, one of: {}",
                    MATCHERS.join(", ")
                ),
            );
            return None;
        };
        let Some(name) = as_str(key) else {
            self.error(key, format!("keys must be text, found {}", describe(key)));
            return None;
        };
        match name {
            "regex" => {
                let Some(pattern) = as_str(value) else {
                    self.error(
                        value,
                        format!("'regex' needs a pattern as text, found {}", describe(value)),
                    );
                    return None;
                };
                match Regex::new(pattern) {
                    Ok(regex) => Some(Rule::Regex(regex)),
                    Err(err) => {
                        self.error(value, format!("invalid regex: {err}"));
                        None
                    }
                }
            }
            "one_of" => {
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
                Some(Rule::OneOf(values))
            }
            "present" | "absent" => {
                if !matches!(value.data, YamlData::Value(Scalar::Null)) {
                    self.error(
                        value,
                        format!("'{name}' takes no value: write '{{ {name} }}'"),
                    );
                    return None;
                }
                Some(if name == "present" {
                    Rule::Present
                } else {
                    Rule::Absent
                })
            }
            other => {
                self.unknown(key, "matcher", other, MATCHERS);
                None
            }
        }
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
        let inner = after[..close].trim();
        let Some((capture, field)) = inner
            .split_once('.')
            .filter(|(capture, _)| is_identifier(capture))
        else {
            return Err(format!(
                "'{{{{{inner}}}}}' must look like '{{{{capture.Field}}}}'"
            ));
        };
        let tag = match field.parse::<u32>() {
            Ok(tag) => tag,
            Err(_) => match dictionary.field(field) {
                Some(found) => found.tag,
                None => {
                    let known: Vec<&str> = dictionary.field_names().collect();
                    let hint = suggestion(field, &known)
                        .map(|s| format!(", did you mean '{s}'?"))
                        .unwrap_or_default();
                    return Err(format!(
                        "unknown field '{field}' in '{{{{{inner}}}}}'{hint}"
                    ));
                }
            },
        };
        parts.push(Part::Captured {
            capture: capture.to_owned(),
            tag,
        });
        rest = &after[close + 2..];
    }
    if !rest.is_empty() {
        parts.push(Part::Text(rest.to_owned()));
    }
    Ok(parts)
}
