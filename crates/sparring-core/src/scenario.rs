//! Scenario files: loading, validation and the model the engine plays.
//!
//! Parsing goes through saphyr's position-annotated tree rather than serde, so
//! every error, including ones found after parsing (an unknown message, an
//! action after `close`), points at its line and column, and all of them are
//! reported at once.

use std::{collections::HashMap, fmt, fs, num::NonZeroUsize, path::Path, time::Duration};

use bytes::Bytes;
use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, YamlData};

use crate::duration::{format_duration, parse_duration};
use crate::report::Warning;

/// Default for `recv` and `expect_close` timeouts.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors listed per file before the rest are summarised.
const MAX_ERRORS: usize = 20;

const TOP_KEYS: &[&str] = &["name", "protocol", "connections", "messages", "actions"];
const ACTION_KINDS: &[&str] = &["send", "recv", "pause", "close", "expect_close"];
const ACTION_OPTIONS: &[&str] = &["timeout"];

/// A loaded and validated scenario.
#[derive(Debug, Clone)]
pub struct Scenario {
    name: Option<String>,
    pub(crate) connections: NonZeroUsize,
    pub(crate) actions: Vec<Action>,
    warnings: Vec<Warning>,
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
    Send(Message),
    Recv { message: Message, timeout: Duration },
    Pause(Duration),
    Close,
    ExpectClose { timeout: Duration },
}

#[derive(Debug, Clone)]
pub(crate) struct Message {
    pub name: String,
    pub bytes: Bytes,
}

impl Scenario {
    /// Loads a scenario file. Its name defaults to the file stem.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Scenario, ScenarioError> {
        let path = path.as_ref();
        let origin = path.display().to_string();
        let text = fs::read_to_string(path).map_err(|err| {
            ScenarioError::single(origin.clone(), None, format!("cannot read the file: {err}"))
        })?;
        let mut scenario = parse(&text, origin.clone())?;

        if scenario.name.is_none() {
            let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
            match stem {
                Some(stem) if is_identifier(&stem) => scenario.name = Some(stem),
                stem => {
                    return Err(ScenarioError::single(
                        origin,
                        None,
                        format!(
                            "file name '{}' is not a valid scenario name; add a 'name:' key",
                            stem.unwrap_or_default()
                        ),
                    ));
                }
            }
        }
        Ok(scenario)
    }

    /// Loads a scenario from YAML text. Without a `name` key it has no name
    /// until [`Scenario::named`] gives it one.
    pub fn from_yaml(text: &str) -> Result<Scenario, ScenarioError> {
        parse(text, inline_origin(text))
    }

    /// Sets or overrides the scenario's name.
    #[must_use]
    pub fn named(mut self, name: impl Into<String>) -> Scenario {
        self.name = Some(name.into());
        self
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Problems found while loading that don't stop the scenario from running.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }
}

/// Every problem found in one scenario source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioError {
    origin: String,
    diagnostics: Vec<Diagnostic>,
    omitted: usize,
}

/// One problem, with its position when it points at a YAML node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// 1-based line.
    pub line: Option<usize>,
    /// 1-based column.
    pub column: Option<usize>,
    pub message: String,
}

impl ScenarioError {
    fn single(origin: String, at: Option<(usize, usize)>, message: impl Into<String>) -> Self {
        ScenarioError {
            origin,
            diagnostics: vec![Diagnostic {
                line: at.map(|(line, _)| line),
                column: at.map(|(_, column)| column),
                message: message.into(),
            }],
            omitted: 0,
        }
    }

    /// The file path, or `<inline>` / `<inline:NAME>` for YAML text.
    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}

impl fmt::Display for ScenarioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, diagnostic) in self.diagnostics.iter().enumerate() {
            if index > 0 {
                writeln!(f)?;
            }
            write!(f, "{}:", self.origin)?;
            if let (Some(line), Some(column)) = (diagnostic.line, diagnostic.column) {
                write!(f, "{line}:{column}:")?;
            }
            write!(f, " {}", diagnostic.message)?;
        }
        if self.omitted > 0 {
            write!(f, "\n{}: … and {} more errors", self.origin, self.omitted)?;
        }
        Ok(())
    }
}

impl std::error::Error for ScenarioError {}

/// `[A-Za-z][A-Za-z0-9_-]{0,63}`: starts with a letter so YAML never reads it as
/// a number, boolean or null.
pub(crate) fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && text.len() <= 64
}

fn inline_origin(text: &str) -> String {
    // Best effort: label errors with the name when the text declares one.
    let name = MarkedYaml::load_from_str(text).ok().and_then(|docs| {
        let YamlData::Mapping(map) = &docs.first()?.data else {
            return None;
        };
        map.iter()
            .find(|(key, _)| as_str(key) == Some("name"))
            .and_then(|(_, value)| as_str(value).map(str::to_owned))
    });
    match name {
        Some(name) => format!("<inline:{name}>"),
        None => "<inline>".to_owned(),
    }
}

fn parse(text: &str, origin: String) -> Result<Scenario, ScenarioError> {
    let docs = MarkedYaml::load_from_str(text).map_err(|err| {
        let marker = err.marker();
        ScenarioError::single(
            origin.clone(),
            Some((marker.line(), marker.col() + 1)),
            err.info(),
        )
    })?;
    let root = match docs.as_slice() {
        [root] => root,
        [] => return Err(ScenarioError::single(origin, None, "the scenario is empty")),
        [_, second, ..] => {
            return Err(ScenarioError::single(
                origin,
                position(second),
                "one scenario per file; found several YAML documents",
            ));
        }
    };

    let mut parser = Parser {
        origin: &origin,
        diagnostics: Vec::new(),
        warnings: Vec::new(),
    };
    let scenario = parser.scenario(root);

    if parser.diagnostics.is_empty() {
        Ok(Scenario {
            warnings: parser.warnings,
            ..scenario
        })
    } else {
        let mut diagnostics = parser.diagnostics;
        let omitted = diagnostics.len().saturating_sub(MAX_ERRORS);
        diagnostics.truncate(MAX_ERRORS);
        Err(ScenarioError {
            origin,
            diagnostics,
            omitted,
        })
    }
}

/// A message as declared under `messages`, tracking whether any action uses it.
/// `bytes` is `None` when the declaration was invalid: it's already reported,
/// so actions using it don't add an "unknown message" error on top.
struct Declared<'y> {
    bytes: Option<Bytes>,
    node: &'y MarkedYaml<'y>,
    used: bool,
}

struct Parser<'o> {
    origin: &'o str,
    diagnostics: Vec<Diagnostic>,
    warnings: Vec<Warning>,
}

impl<'y> Parser<'_> {
    fn scenario(&mut self, root: &'y MarkedYaml<'y>) -> Scenario {
        let mut scenario = Scenario {
            name: None,
            connections: NonZeroUsize::MIN,
            actions: Vec::new(),
            warnings: Vec::new(),
        };
        let YamlData::Mapping(map) = &root.data else {
            self.error(
                root,
                "a scenario must be a map with 'protocol', 'messages' and 'actions'",
            );
            return scenario;
        };

        let mut has_protocol = false;
        let mut messages_node = None;
        let mut actions_node = None;
        for (key, value) in map {
            let Some(name) = as_str(key) else {
                self.error(key, format!("keys must be text, found {}", describe(key)));
                continue;
            };
            match name {
                "name" => scenario.name = self.identifier(value, "name"),
                "protocol" => {
                    has_protocol = true;
                    self.protocol(value);
                }
                "connections" => {
                    if let Some(connections) = self.connections(value) {
                        scenario.connections = connections;
                    }
                }
                "messages" => messages_node = Some(value),
                "actions" => actions_node = Some(value),
                "session" | "dictionary" => self.error(key, from_fix(&format!("'{name}'"))),
                "schema" | "framing" => self.error(key, from_sbe(&format!("'{name}'"))),
                other => self.unknown(key, "key", other, TOP_KEYS),
            }
        }

        if !has_protocol {
            self.error(root, "missing 'protocol' (e.g. 'protocol: raw')");
        }
        let mut messages = messages_node
            .map(|node| self.messages(node))
            .unwrap_or_default();
        match actions_node {
            Some(node) => scenario.actions = self.actions(node, &mut messages),
            None => self.error(root, "missing 'actions'"),
        }

        let mut unused: Vec<_> = messages.iter().filter(|(_, m)| !m.used).collect();
        unused.sort_by_key(|(_, m)| m.node.span.start.index());
        for (name, declared) in unused {
            let at = self.location(declared.node);
            self.warnings
                .push(Warning::new(format!("{at}message '{name}' is never used")));
        }
        scenario
    }

    fn protocol(&mut self, node: &MarkedYaml) {
        match as_str(node) {
            Some("raw") => {}
            Some(fix @ ("fix42" | "fix44" | "fix50sp2")) => self.error(
                node,
                format!(
                    "protocol '{fix}' is available from FIX support (0.1.0); 0.0.x supports 'raw'"
                ),
            ),
            Some("sbe") => self.error(
                node,
                "protocol 'sbe' is available from SBE support; 0.0.x supports 'raw'",
            ),
            Some(other) => self.unknown(node, "protocol", other, &["raw"]),
            None => self.error(
                node,
                format!("'protocol' must be text, found {}", describe(node)),
            ),
        }
    }

    fn connections(&mut self, node: &MarkedYaml) -> Option<NonZeroUsize> {
        match &node.data {
            YamlData::Value(Scalar::Integer(n)) if *n >= 1 => {
                usize::try_from(*n).ok().and_then(NonZeroUsize::new)
            }
            YamlData::Value(Scalar::Integer(_)) => {
                self.error(node, "connections must be at least 1");
                None
            }
            _ => {
                self.error(
                    node,
                    format!(
                        "connections must be a whole number, found {}",
                        describe(node)
                    ),
                );
                None
            }
        }
    }

    fn messages(&mut self, node: &'y MarkedYaml<'y>) -> HashMap<String, Declared<'y>> {
        let mut messages = HashMap::new();
        let YamlData::Mapping(map) = &node.data else {
            self.error(node, "'messages' must be a map of name: message");
            return messages;
        };
        for (key, value) in map {
            let Some(name) = self.identifier(key, "message name") else {
                continue;
            };
            let bytes = match &value.data {
                YamlData::Value(Scalar::String(text)) => self.message_bytes(value, &name, text),
                YamlData::Mapping(_) => {
                    self.error(value, from_fix("messages written as field maps"));
                    None
                }
                YamlData::Value(scalar) => {
                    let shown = scalar_text(scalar);
                    self.error(
                        value,
                        format!("message '{name}' must be a string; quote it: {name}: \"{shown}\""),
                    );
                    None
                }
                _ => {
                    self.error(
                        value,
                        format!(
                            "message '{name}' must be a string, found {}",
                            describe(value)
                        ),
                    );
                    None
                }
            };
            messages.insert(
                name,
                Declared {
                    bytes,
                    node: key,
                    used: false,
                },
            );
        }
        messages
    }

    /// Each character is one byte, so `"\x80"` is the byte 0x80 rather than its
    /// UTF-8 encoding.
    fn message_bytes(&mut self, node: &MarkedYaml, name: &str, text: &str) -> Option<Bytes> {
        if text.is_empty() {
            self.error(node, format!("message '{name}' is empty"));
            return None;
        }
        match text
            .chars()
            .map(u8::try_from)
            .collect::<Result<Vec<u8>, _>>()
        {
            Ok(bytes) => Some(Bytes::from(bytes)),
            Err(_) => {
                let c = text
                    .chars()
                    .find(|c| u32::from(*c) > 0xFF)
                    .unwrap_or_default();
                self.error(
                    node,
                    format!(
                        "message '{name}' contains '{c}' (U+{:04X}), which does not fit in a byte; \
                         write binary data as \\xNN escapes",
                        u32::from(c)
                    ),
                );
                None
            }
        }
    }

    fn actions(
        &mut self,
        node: &'y MarkedYaml<'y>,
        messages: &mut HashMap<String, Declared<'y>>,
    ) -> Vec<Action> {
        let YamlData::Sequence(items) = &node.data else {
            self.error(node, "'actions' must be a list, e.g. '- recv: hello'");
            return Vec::new();
        };
        if items.is_empty() {
            self.error(node, "'actions' is empty");
        }

        let mut actions = Vec::new();
        let mut ended_by: Option<&str> = None;
        for item in items {
            if let Some(ender) = ended_by {
                let kind = action_kind(item).unwrap_or("an action");
                self.error(item, format!("'{kind}' after '{ender}' can never run"));
                break;
            }
            if let Some(action) = self.action(item, messages) {
                ended_by = match action {
                    Action::Close => Some("close"),
                    Action::ExpectClose { .. } => Some("expect_close"),
                    _ => None,
                };
                actions.push(action);
            }
        }
        actions
    }

    fn action(
        &mut self,
        item: &'y MarkedYaml<'y>,
        messages: &mut HashMap<String, Declared<'y>>,
    ) -> Option<Action> {
        let map = match &item.data {
            YamlData::Value(Scalar::String(kind)) => {
                return match kind.as_ref() {
                    "close" => Some(Action::Close),
                    "expect_close" => Some(Action::ExpectClose {
                        timeout: DEFAULT_TIMEOUT,
                    }),
                    "send" | "recv" => {
                        self.error(
                            item,
                            format!("'{kind}' needs a message, e.g. '{kind}: hello'"),
                        );
                        None
                    }
                    "pause" => {
                        self.error(item, "'pause' needs a duration, e.g. 'pause: 500ms'");
                        None
                    }
                    other => {
                        self.unknown(item, "action", other, ACTION_KINDS);
                        None
                    }
                };
            }
            YamlData::Mapping(map) => map,
            _ => {
                self.error(item, "an action looks like '- send: hello' or '- close'");
                return None;
            }
        };

        let mut kind: Option<(&str, &MarkedYaml)> = None;
        let mut options = Vec::new();
        for (key, value) in map {
            let Some(name) = as_str(key) else {
                self.error(key, format!("keys must be text, found {}", describe(key)));
                continue;
            };
            if !ACTION_KINDS.contains(&name) {
                options.push((name, key, value));
            } else if let Some((first, _)) = kind {
                self.error(
                    key,
                    format!("one action per list item; found '{first}' and '{name}'"),
                );
            } else {
                kind = Some((name, value));
            }
        }

        let Some((kind, value)) = kind else {
            let mut explained = false;
            for (name, key, _) in &options {
                if *name == "as" {
                    self.error(key, from_fix("'as'"));
                    explained = true;
                } else if !ACTION_OPTIONS.contains(name) {
                    self.unknown(key, "action", name, ACTION_KINDS);
                    explained = true;
                }
            }
            if !explained {
                self.error(
                    item,
                    format!("missing the action, one of: {}", ACTION_KINDS.join(", ")),
                );
            }
            return None;
        };

        let takes_timeout = matches!(kind, "recv" | "expect_close");
        let mut timeout = DEFAULT_TIMEOUT;
        for (name, key, option) in options {
            match name {
                "timeout" if takes_timeout => {
                    if let Some(value) = self.duration(option, true) {
                        timeout = value;
                    }
                }
                "timeout" => self.error(key, format!("'{kind}' has no 'timeout'")),
                "as" => self.error(key, from_fix("'as'")),
                other => self.unknown(key, "option", other, ACTION_OPTIONS),
            }
        }

        match kind {
            "send" => self.message_ref(value, kind, messages).map(Action::Send),
            "recv" => self
                .message_ref(value, kind, messages)
                .map(|message| Action::Recv { message, timeout }),
            "pause" => {
                let duration = self.duration(value, false)?;
                if duration.is_zero() {
                    let at = self.location(value);
                    self.warnings
                        .push(Warning::new(format!("{at}'pause: 0ms' has no effect")));
                }
                Some(Action::Pause(duration))
            }
            "close" | "expect_close" => {
                if !matches!(value.data, YamlData::Value(Scalar::Null)) {
                    self.error(value, format!("'{kind}' takes no value"));
                    return None;
                }
                Some(if kind == "close" {
                    Action::Close
                } else {
                    Action::ExpectClose { timeout }
                })
            }
            _ => unreachable!("kind is one of ACTION_KINDS"),
        }
    }

    fn message_ref(
        &mut self,
        node: &MarkedYaml,
        kind: &str,
        messages: &mut HashMap<String, Declared<'y>>,
    ) -> Option<Message> {
        match &node.data {
            YamlData::Value(Scalar::String(name)) => {
                if let Some(declared) = messages.get_mut(name.as_ref()) {
                    declared.used = true;
                    return declared.bytes.clone().map(|bytes| Message {
                        name: name.to_string(),
                        bytes,
                    });
                }
                let known: Vec<&str> = messages.keys().map(String::as_str).collect();
                let hint = suggestion(name, &known)
                    .map(|s| format!(", did you mean '{s}'?"))
                    .unwrap_or_default();
                self.error(
                    node,
                    format!("{kind} references unknown message '{name}'{hint}"),
                );
                None
            }
            YamlData::Mapping(_) => {
                self.error(node, from_fix("inline messages written as field maps"));
                None
            }
            _ => {
                self.error(
                    node,
                    format!("'{kind}' needs a message name, found {}", describe(node)),
                );
                None
            }
        }
    }

    fn duration(&mut self, node: &MarkedYaml, is_timeout: bool) -> Option<Duration> {
        let text = match &node.data {
            YamlData::Value(Scalar::String(text)) => text.to_string(),
            YamlData::Value(Scalar::Integer(n)) => n.to_string(),
            _ => {
                self.error(
                    node,
                    format!("expected a duration like '2s', found {}", describe(node)),
                );
                return None;
            }
        };
        match parse_duration(&text) {
            Ok(duration) if is_timeout && duration.is_zero() => {
                self.error(node, "timeout must be greater than zero");
                None
            }
            Ok(duration) => Some(duration),
            Err(err) => {
                self.error(node, err.to_string());
                None
            }
        }
    }

    fn identifier(&mut self, node: &MarkedYaml, what: &str) -> Option<String> {
        match as_str(node) {
            Some(text) if is_identifier(text) => Some(text.to_owned()),
            Some(text) => {
                self.error(
                    node,
                    format!(
                        "{what} '{text}' must start with a letter and use only letters, \
                         digits, '_' and '-' (max 64)"
                    ),
                );
                None
            }
            None => {
                self.error(
                    node,
                    format!(
                        "{what} must be text starting with a letter, found {}",
                        describe(node)
                    ),
                );
                None
            }
        }
    }

    fn unknown(&mut self, node: &MarkedYaml, what: &str, word: &str, candidates: &[&str]) {
        let hint = suggestion(word, candidates)
            .map(|s| format!(", did you mean '{s}'?"))
            .unwrap_or_default();
        self.error(node, format!("unknown {what} '{word}'{hint}"));
    }

    fn error(&mut self, node: &MarkedYaml, message: impl Into<String>) {
        let at = position(node);
        self.diagnostics.push(Diagnostic {
            line: at.map(|(line, _)| line),
            column: at.map(|(_, column)| column),
            message: message.into(),
        });
    }

    /// `file:line:col: ` prefix for warnings, which carry no structured position.
    fn location(&self, node: &MarkedYaml) -> String {
        match position(node) {
            Some((line, column)) => format!("{}:{line}:{column}: ", self.origin),
            None => format!("{}: ", self.origin),
        }
    }
}

fn from_fix(what: &str) -> String {
    format!("{what} is available from FIX support (0.1.0)")
}

fn from_sbe(what: &str) -> String {
    format!("{what} is available from SBE support")
}

/// 1-based line and column of a node, when the parser recorded one.
fn position(node: &MarkedYaml) -> Option<(usize, usize)> {
    let start = node.span.start;
    (start.line() > 0).then(|| (start.line(), start.col() + 1))
}

fn as_str<'a>(node: &'a MarkedYaml) -> Option<&'a str> {
    match &node.data {
        YamlData::Value(Scalar::String(text)) => Some(text),
        _ => None,
    }
}

/// The kind written in an action item, for messages about items that fail to parse.
fn action_kind<'a>(item: &'a MarkedYaml) -> Option<&'a str> {
    match &item.data {
        YamlData::Value(Scalar::String(kind)) => Some(kind),
        YamlData::Mapping(map) => map
            .keys()
            .filter_map(|key| as_str(key))
            .find(|key| ACTION_KINDS.contains(key)),
        _ => None,
    }
}

fn describe(node: &MarkedYaml) -> &'static str {
    match &node.data {
        YamlData::Value(Scalar::Null) => "nothing (null)",
        YamlData::Value(Scalar::Boolean(_)) => "true/false",
        YamlData::Value(Scalar::Integer(_) | Scalar::FloatingPoint(_)) => "a number",
        YamlData::Value(Scalar::String(_)) => "text",
        YamlData::Sequence(_) => "a list",
        YamlData::Mapping(_) => "a map",
        _ => "an unsupported value",
    }
}

fn scalar_text(scalar: &Scalar) -> String {
    match scalar {
        Scalar::Null => String::new(),
        Scalar::Boolean(value) => value.to_string(),
        Scalar::Integer(value) => value.to_string(),
        Scalar::FloatingPoint(value) => value.to_string(),
        Scalar::String(value) => value.to_string(),
    }
}

/// Closest candidate within an edit distance of `max(2, len / 2)`.
fn suggestion<'c>(word: &str, candidates: &[&'c str]) -> Option<&'c str> {
    let limit = (word.chars().count() / 2).max(2);
    candidates
        .iter()
        .map(|candidate| (edit_distance(word, candidate), *candidate))
        .filter(|(distance, _)| *distance <= limit)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != *cb);
            current.push(substitution.min(previous[j + 1] + 1).min(current[j] + 1));
        }
        previous = current;
    }
    previous[b.len()]
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Action::Send(message) => write!(f, "send '{}'", message.name),
            Action::Recv { message, .. } => write!(f, "recv '{}'", message.name),
            Action::Pause(duration) => write!(f, "pause {}", format_duration(*duration)),
            Action::Close => f.write_str("close"),
            Action::ExpectClose { .. } => f.write_str("expect_close"),
        }
    }
}

#[cfg(test)]
mod tests;
