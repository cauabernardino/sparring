//! Scenario files: loading, validation and the model the engine plays.
//!
//! Parsing goes through saphyr's position-annotated tree rather than serde, so
//! every error, including ones found after parsing (an unknown message, an
//! action after `close`), points at its line and column, and all of them are
//! reported at once.

mod fix;

use std::{
    collections::{HashMap, HashSet},
    fmt, fs,
    num::NonZeroUsize,
    path::Path,
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, YamlData};

use crate::duration::{format_duration, parse_duration};
use crate::fix::{
    dictionary::{Dictionary, FixVersion},
    spec::{Expected, FixSpec, Outgoing},
};
use crate::report::{ActionKind, Warning};

/// Default for the timeouts of `recv`, `expect_close` and `expect_reconnect`.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

/// Errors listed per file before the rest are summarised.
const MAX_ERRORS: usize = 20;

const TOP_KEYS: &[&str] = &[
    "name",
    "protocol",
    "connections",
    "messages",
    "actions",
    "dictionary",
    "session",
];
const ACTION_KINDS: &[&str] = &[
    "send",
    "recv",
    "pause",
    "close",
    "expect_close",
    "expect_reconnect",
];
const ACTION_OPTIONS: &[&str] = &["timeout", "as", "drop"];
const PROTOCOLS: &[&str] = &["raw", "fix42", "fix44", "fix50sp2"];

/// A loaded and validated scenario.
#[derive(Debug, Clone)]
pub struct Scenario {
    name: Option<String>,
    pub(crate) connections: NonZeroUsize,
    pub(crate) protocol: Protocol,
    pub(crate) actions: Vec<Action>,
    warnings: Vec<Warning>,
}

#[derive(Debug, Clone)]
pub(crate) enum Protocol {
    Raw,
    Fix(FixSetup),
}

#[derive(Debug, Clone)]
pub(crate) struct FixSetup {
    pub version: FixVersion,
    pub dictionary: Arc<Dictionary>,
    /// `None` for `session: none`.
    pub session: Option<SessionConfig>,
}

/// CompIDs sparring uses and checks (unset ones mirror the client's),
/// whether the session's timers run, and where the sequence numbers start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SessionConfig {
    pub sender_comp_id: Option<String>,
    pub target_comp_id: Option<String>,
    pub heartbeat: Heartbeat,
    /// MsgSeqNum of sparring's first message; 1 when unset.
    pub next_out_seq_num: Option<u64>,
    /// MsgSeqNum expected on the client's Logon; unset, the Logon sets it.
    pub next_in_seq_num: Option<u64>,
}

/// `session.heartbeat`: whether the session sends heartbeats and watches for
/// a silent client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Heartbeat {
    #[default]
    On,
    Off,
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
    Send {
        /// The message's name, or its type when written inline.
        name: String,
        body: SendBody,
        /// `drop: true`: the session uses up the number but writes nothing.
        drop: bool,
    },
    Recv {
        name: String,
        body: RecvBody,
        timeout: Duration,
        /// `as: name`: keep the received message for later templates.
        capture: Option<String>,
    },
    Pause(Duration),
    Close,
    ExpectClose {
        timeout: Duration,
    },
    /// Waits for the client to connect again after `close` or `expect_close`.
    ExpectReconnect {
        timeout: Duration,
    },
}

#[derive(Debug, Clone)]
pub(crate) enum SendBody {
    /// Bytes sent exactly as written; FIX scenarios use them for garbled input.
    Raw(Bytes),
    Fix(Outgoing),
}

#[derive(Debug, Clone)]
pub(crate) enum RecvBody {
    /// Bytes expected exactly as written.
    Raw(Bytes),
    Fix(Expected),
}

impl Scenario {
    /// Loads a scenario file. Its name defaults to the file stem.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Scenario, ScenarioError> {
        let path = path.as_ref();
        let origin = path.display().to_string();
        let text = fs::read_to_string(path).map_err(|err| {
            ScenarioError::single(origin.clone(), None, format!("cannot read the file: {err}"))
        })?;
        let mut scenario = parse(&text, origin.clone(), path.parent())?;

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
        parse(text, inline_origin(text), None)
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

/// `base_dir` resolves relative paths in the scenario (a `dictionary` file);
/// without one they are relative to the working directory.
fn parse(text: &str, origin: String, base_dir: Option<&Path>) -> Result<Scenario, ScenarioError> {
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
        source: text,
        base_dir,
        protocol: None,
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
/// `written` is `None` when the declaration was invalid: it's already reported,
/// so actions using it don't add an "unknown message" error on top.
struct Declared<'y> {
    written: Option<Written>,
    node: &'y MarkedYaml<'y>,
    used: bool,
}

/// An option written next to an action kind: `timeout: 2s`, `as: order`.
struct ActionOption<'m, 'y> {
    name: &'m str,
    key: &'m MarkedYaml<'y>,
    value: &'m MarkedYaml<'y>,
}

struct ActionOptions<'m, 'y> {
    timeout: Duration,
    capture: Option<String>,
    /// The value of `drop: true`, where the protocol allows it.
    drop: Option<&'m MarkedYaml<'y>>,
}

/// A message as the scenario writes it, before an action decides whether it
/// is sent or expected.
#[derive(Clone)]
enum Written {
    Raw(Bytes),
    Fix(Arc<FixSpec>),
}

struct Parser<'o> {
    origin: &'o str,
    /// The YAML text, to read numbers exactly as written.
    source: &'o str,
    base_dir: Option<&'o Path>,
    /// Known once the `protocol` key is valid.
    protocol: Option<Protocol>,
    diagnostics: Vec<Diagnostic>,
    warnings: Vec<Warning>,
}

impl<'y> Parser<'_> {
    fn scenario(&mut self, root: &'y MarkedYaml<'y>) -> Scenario {
        let mut scenario = Scenario {
            name: None,
            connections: NonZeroUsize::MIN,
            protocol: Protocol::Raw,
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

        let mut protocol_node = None;
        let mut dictionary_node = None;
        let mut session_node = None;
        let mut messages_node = None;
        let mut actions_node = None;
        for (key, value) in map {
            let Some(name) = as_str(key) else {
                self.error(key, format!("keys must be text, found {}", describe(key)));
                continue;
            };
            match name {
                "name" => scenario.name = self.identifier(value, "name"),
                "protocol" => protocol_node = Some(value),
                "connections" => {
                    if let Some(connections) = self.connections(value) {
                        scenario.connections = connections;
                    }
                }
                "messages" => messages_node = Some(value),
                "actions" => actions_node = Some(value),
                "dictionary" => dictionary_node = Some((key, value)),
                "session" => session_node = Some((key, value)),
                "schema" | "framing" => self.error(key, from_sbe(&format!("'{name}'"))),
                other => self.unknown(key, "key", other, TOP_KEYS),
            }
        }

        match protocol_node {
            Some(node) => {
                self.protocol = self.protocol(node, dictionary_node, session_node);
            }
            None => self.error(root, "missing 'protocol' (e.g. 'protocol: raw')"),
        }
        if let Some(protocol) = &self.protocol {
            scenario.protocol = protocol.clone();
        }
        let mut messages = messages_node
            .map(|node| self.messages(node))
            .unwrap_or_default();
        match actions_node {
            Some(node) => {
                scenario.actions = self.actions(node, &mut messages, scenario.connections);
            }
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

    /// The protocol, with its FIX setup; `None` when it is invalid (reported).
    fn protocol(
        &mut self,
        node: &MarkedYaml,
        dictionary: Option<(&MarkedYaml, &MarkedYaml)>,
        session: Option<(&MarkedYaml, &MarkedYaml)>,
    ) -> Option<Protocol> {
        let version = match as_str(node) {
            Some("raw") => {
                for (key, _) in [dictionary, session].into_iter().flatten() {
                    let name = as_str(key).unwrap_or_default();
                    self.error(key, format!("'{name}' applies to FIX protocols only"));
                }
                return Some(Protocol::Raw);
            }
            Some("fix42") => FixVersion::Fix42,
            Some("fix44") => FixVersion::Fix44,
            Some("fix50sp2") => FixVersion::Fix50Sp2,
            Some("sbe") => {
                self.error(node, "protocol 'sbe' is available from SBE support");
                return None;
            }
            Some(other) => {
                self.unknown(node, "protocol", other, PROTOCOLS);
                return None;
            }
            None => {
                self.error(
                    node,
                    format!("'protocol' must be text, found {}", describe(node)),
                );
                return None;
            }
        };
        self.fix_setup(
            version,
            node,
            dictionary.map(|(_, value)| value),
            session.map(|(_, value)| value),
        )
        .map(Protocol::Fix)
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
            let written = match &value.data {
                YamlData::Value(Scalar::String(text)) => self.raw_message(value, &name, text),
                YamlData::Mapping(_) => self.field_map(value).map(Written::Fix),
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
                    written,
                    node: key,
                    used: false,
                },
            );
        }
        messages
    }

    /// A message written as a string. FIX scenarios send it byte for byte, so
    /// a template in it would never be filled.
    fn raw_message(&mut self, node: &MarkedYaml, name: &str, text: &str) -> Option<Written> {
        if matches!(self.protocol, Some(Protocol::Fix(_))) && text.contains("{{") {
            self.error(
                node,
                format!(
                    "message '{name}' is sent byte for byte, so its '{{{{' is never filled; \
                     write it as a field map to use templates"
                ),
            );
            return None;
        }
        self.message_bytes(node, name, text).map(Written::Raw)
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
        connections: NonZeroUsize,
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
        let mut captures = HashSet::new();
        for item in items {
            let kind = action_kind(item);
            let reconnects = kind.and_then(kind_named) == Some(ActionKind::ExpectReconnect);
            if let Some(ender) = ended_by.filter(|_| !reconnects) {
                let kind = kind.unwrap_or("an action");
                self.error(item, format!("'{kind}' after '{ender}' can never run"));
                break;
            }
            if let Some(action) = self.action(item, messages, &captures) {
                if let Action::ExpectReconnect { .. } = action {
                    self.reconnect_allowed(item, ended_by.is_some(), connections);
                }
                ended_by = match &action {
                    Action::Close => Some("close"),
                    Action::ExpectClose { .. } => Some("expect_close"),
                    Action::Recv {
                        capture: Some(name),
                        ..
                    } => {
                        captures.insert(name.clone());
                        None
                    }
                    _ => None,
                };
                actions.push(action);
            }
        }
        actions
    }

    /// Reports where `expect_reconnect` cannot be: anywhere but right after
    /// the end of a conversation, and in scenarios that it does not support.
    fn reconnect_allowed(&mut self, item: &MarkedYaml, after_end: bool, connections: NonZeroUsize) {
        if !after_end {
            self.error(
                item,
                "'expect_reconnect' must follow 'close' or 'expect_close'",
            );
        }
        if connections.get() > 1 {
            self.error(item, "'expect_reconnect' needs 'connections: 1'");
        }
        if matches!(self.protocol, Some(Protocol::Raw)) {
            self.error(item, "raw scenarios do not support 'expect_reconnect' yet");
        }
    }

    fn action(
        &mut self,
        item: &'y MarkedYaml<'y>,
        messages: &mut HashMap<String, Declared<'y>>,
        captures: &HashSet<String>,
    ) -> Option<Action> {
        let map = match &item.data {
            YamlData::Value(Scalar::String(kind)) => return self.bare_action(item, kind),
            YamlData::Mapping(map) => map,
            _ => {
                self.error(item, "an action looks like '- send: hello' or '- close'");
                return None;
            }
        };
        let (kind, value, options) = self.action_parts(item, map)?;
        let ActionOptions {
            timeout,
            capture,
            drop,
        } = self.action_options(kind, options);

        match kind {
            ActionKind::Send => {
                let (name, written) = self.message_ref(value, kind, messages)?;
                let body = self.for_send(written, captures)?;
                if let (Some(node), SendBody::Raw(_)) = (drop, &body) {
                    self.error(
                        node,
                        "'drop' needs a FIX message; a raw string has no sequence number",
                    );
                }
                Some(Action::Send {
                    name,
                    body,
                    drop: drop.is_some(),
                })
            }
            ActionKind::Recv => {
                let (name, written) = self.message_ref(value, kind, messages)?;
                let body = self.for_recv(value, &name, written)?;
                Some(Action::Recv {
                    name,
                    body,
                    timeout,
                    capture,
                })
            }
            ActionKind::Pause => {
                let duration = self.duration(value, false)?;
                if duration.is_zero() {
                    let at = self.location(value);
                    self.warnings
                        .push(Warning::new(format!("{at}'pause: 0ms' has no effect")));
                }
                Some(Action::Pause(duration))
            }
            ActionKind::Close => self.no_value(kind, value).then_some(Action::Close),
            ActionKind::ExpectClose => self
                .no_value(kind, value)
                .then_some(Action::ExpectClose { timeout }),
            ActionKind::ExpectReconnect => self
                .no_value(kind, value)
                .then_some(Action::ExpectReconnect { timeout }),
        }
    }

    /// Whether an action that takes no value has none. Reports a value.
    fn no_value(&mut self, kind: ActionKind, value: &MarkedYaml) -> bool {
        let none = matches!(value.data, YamlData::Value(Scalar::Null));
        if !none {
            self.error(value, format!("'{}' takes no value", kind.as_str()));
        }
        none
    }

    /// An action written as a bare word: `- close`.
    fn bare_action(&mut self, item: &MarkedYaml, kind: &str) -> Option<Action> {
        match kind {
            "close" => return Some(Action::Close),
            "expect_close" => {
                return Some(Action::ExpectClose {
                    timeout: DEFAULT_TIMEOUT,
                });
            }
            "expect_reconnect" => {
                return Some(Action::ExpectReconnect {
                    timeout: DEFAULT_TIMEOUT,
                });
            }
            "send" | "recv" => self.error(
                item,
                format!("'{kind}' needs a message, e.g. '{kind}: hello'"),
            ),
            "pause" => self.error(item, "'pause' needs a duration, e.g. 'pause: 500ms'"),
            other => self.unknown(item, "action", other, ACTION_KINDS),
        }
        None
    }

    /// The action kind, its value and its options, from an item written as a
    /// map. Reports a missing, doubled or unknown kind.
    fn action_parts<'m>(
        &mut self,
        item: &MarkedYaml,
        map: &'m saphyr::AnnotatedMapping<'y, MarkedYaml<'y>>,
    ) -> Option<(ActionKind, &'m MarkedYaml<'y>, Vec<ActionOption<'m, 'y>>)> {
        let mut kind: Option<(ActionKind, &MarkedYaml)> = None;
        let mut options = Vec::new();
        for (key, value) in map {
            let Some(name) = as_str(key) else {
                self.error(key, format!("keys must be text, found {}", describe(key)));
                continue;
            };
            match (kind_named(name), kind) {
                (None, _) => options.push(ActionOption { name, key, value }),
                (Some(_), Some((first, _))) => self.error(
                    key,
                    format!(
                        "one action per list item; found '{}' and '{name}'",
                        first.as_str()
                    ),
                ),
                (Some(parsed), None) => kind = Some((parsed, value)),
            }
        }
        if let Some((kind, value)) = kind {
            return Some((kind, value, options));
        }

        let unknown: Vec<_> = options
            .iter()
            .filter(|option| !ACTION_OPTIONS.contains(&option.name))
            .collect();
        for option in &unknown {
            self.unknown(option.key, "action", option.name, ACTION_KINDS);
        }
        if unknown.is_empty() {
            self.error(
                item,
                format!("missing the action, one of: {}", ACTION_KINDS.join(", ")),
            );
        }
        None
    }

    /// `timeout`, `as` and `drop`, where the action `kind` takes them.
    fn action_options<'m>(
        &mut self,
        kind: ActionKind,
        options: Vec<ActionOption<'m, 'y>>,
    ) -> ActionOptions<'m, 'y> {
        let takes_timeout = matches!(
            kind,
            ActionKind::Recv | ActionKind::ExpectClose | ActionKind::ExpectReconnect
        );
        let kind_name = kind.as_str();
        let mut read = ActionOptions {
            timeout: DEFAULT_TIMEOUT,
            capture: None,
            drop: None,
        };
        for ActionOption { name, key, value } in options {
            match name {
                "timeout" if takes_timeout => {
                    if let Some(timeout) = self.duration(value, true) {
                        read.timeout = timeout;
                    }
                }
                "timeout" => self.error(key, format!("'{kind_name}' has no 'timeout'")),
                "as" if kind != ActionKind::Recv => {
                    self.error(key, format!("'{kind_name}' has no 'as'"));
                }
                "as" if matches!(self.protocol, Some(Protocol::Raw)) => {
                    self.error(
                        key,
                        "'as' captures FIX messages; raw messages have no fields",
                    );
                }
                "as" => read.capture = self.identifier(value, "capture name"),
                "drop" if kind != ActionKind::Send => {
                    self.error(key, format!("'{kind_name}' has no 'drop'"));
                }
                "drop" => read.drop = self.drop_value(value),
                other => self.unknown(key, "option", other, ACTION_OPTIONS),
            }
        }
        read
    }

    /// The value of `drop` when it is `true` and the session counts the numbers.
    fn drop_value<'m>(&mut self, value: &'m MarkedYaml<'y>) -> Option<&'m MarkedYaml<'y>> {
        let YamlData::Value(Scalar::Boolean(drop)) = value.data else {
            self.error(value, "'drop' must be true or false");
            return None;
        };
        if !drop {
            return None;
        }
        match &self.protocol {
            Some(Protocol::Raw) => self.error(value, "'drop' applies to FIX protocols only"),
            Some(Protocol::Fix(FixSetup { session: None, .. })) => self.error(
                value,
                "'drop' needs the FIX session; with 'session: none' nothing counts sequence numbers",
            ),
            _ => return Some(value),
        }
        None
    }

    /// The message an action names or writes inline, with its name.
    fn message_ref(
        &mut self,
        node: &MarkedYaml,
        kind: ActionKind,
        messages: &mut HashMap<String, Declared<'y>>,
    ) -> Option<(String, Written)> {
        let kind = kind.as_str();
        match &node.data {
            YamlData::Value(Scalar::String(name)) => {
                if let Some(declared) = messages.get_mut(name.as_ref()) {
                    declared.used = true;
                    return Some((name.to_string(), declared.written.clone()?));
                }
                if let Some(spec) = self.bare_message_type(name) {
                    return Some((name.to_string(), Written::Fix(spec)));
                }
                let known: Vec<&str> = messages.keys().map(String::as_str).collect();
                self.error(
                    node,
                    format!(
                        "{kind} references unknown message '{name}'{}",
                        did_you_mean(name, &known)
                    ),
                );
                None
            }
            YamlData::Mapping(_) => {
                let spec = self.field_map(node)?;
                Some((spec.name.clone(), Written::Fix(spec)))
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

    /// A message as `send` writes it: templates must read earlier captures.
    fn for_send(&mut self, written: Written, captures: &HashSet<String>) -> Option<SendBody> {
        let spec = match written {
            Written::Raw(bytes) => return Some(SendBody::Raw(bytes)),
            Written::Fix(spec) => spec,
        };
        let mut valid = true;
        for (at, capture) in spec.captures_read() {
            if !captures.contains(capture) {
                self.error_at(
                    at,
                    format!("no earlier recv captures a message 'as: {capture}'"),
                );
                valid = false;
            }
        }
        match spec.for_send() {
            Ok(outgoing) => valid.then_some(SendBody::Fix(outgoing)),
            Err(misuses) => {
                for misuse in misuses {
                    self.error_at(misuse.at, misuse.reason);
                }
                None
            }
        }
    }

    /// A message as `recv` expects it. FIX scenarios match by field, so raw
    /// bytes can't be expected there.
    fn for_recv(&mut self, node: &MarkedYaml, name: &str, written: Written) -> Option<RecvBody> {
        let spec = match written {
            Written::Raw(bytes) => {
                if let Some(Protocol::Fix(fix)) = &self.protocol {
                    let protocol = fix.version.protocol();
                    self.error(
                        node,
                        format!(
                            "recv of raw message '{name}' is not supported with protocol \
                             {protocol}; describe it by fields"
                        ),
                    );
                    return None;
                }
                return Some(RecvBody::Raw(bytes));
            }
            Written::Fix(spec) => spec,
        };
        match spec.for_recv() {
            Ok(expected) => Some(RecvBody::Fix(expected)),
            Err(misuses) => {
                for misuse in misuses {
                    self.error_at(misuse.at, misuse.reason);
                }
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
        let hint = did_you_mean(word, candidates);
        self.error(node, format!("unknown {what} '{word}'{hint}"));
    }

    fn error(&mut self, node: &MarkedYaml, message: impl Into<String>) {
        self.error_at(position(node), message);
    }

    /// Reports a problem once, even when a message used by several actions
    /// hits it each time.
    fn error_at(&mut self, at: Option<(usize, usize)>, message: impl Into<String>) {
        let diagnostic = Diagnostic {
            line: at.map(|(line, _)| line),
            column: at.map(|(_, column)| column),
            message: message.into(),
        };
        if !self.diagnostics.contains(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    /// `file:line:col: ` prefix for warnings, which carry no structured position.
    fn location(&self, node: &MarkedYaml) -> String {
        match position(node) {
            Some((line, column)) => format!("{}:{line}:{column}: ", self.origin),
            None => format!("{}: ", self.origin),
        }
    }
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

/// The action kind a key names, if it names one.
fn kind_named(word: &str) -> Option<ActionKind> {
    match word {
        "send" => Some(ActionKind::Send),
        "recv" => Some(ActionKind::Recv),
        "pause" => Some(ActionKind::Pause),
        "close" => Some(ActionKind::Close),
        "expect_close" => Some(ActionKind::ExpectClose),
        "expect_reconnect" => Some(ActionKind::ExpectReconnect),
        _ => None,
    }
}

/// `, did you mean 'x'?` for the closest candidate, or nothing.
fn did_you_mean(word: &str, candidates: &[&str]) -> String {
    suggestion(word, candidates)
        .map(|s| format!(", did you mean '{s}'?"))
        .unwrap_or_default()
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
            Action::Send { name, .. } => write!(f, "send '{name}'"),
            Action::Recv { name, capture, .. } => {
                write!(f, "recv '{name}'")?;
                match capture {
                    Some(capture) => write!(f, " as {capture}"),
                    None => Ok(()),
                }
            }
            Action::Pause(duration) => write!(f, "pause {}", format_duration(*duration)),
            Action::Close => f.write_str("close"),
            Action::ExpectClose { .. } => f.write_str("expect_close"),
            Action::ExpectReconnect { .. } => f.write_str("expect_reconnect"),
        }
    }
}

#[cfg(test)]
mod tests;
