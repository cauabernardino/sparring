//! FIX dictionaries: QuickFIX XML loaded into names, tags, enum values and
//! the layout of each message, with components flattened into it.
//!
//! The built-in dictionaries are QuickFIX's `spec/` files (see
//! `dictionaries/LICENSE-QUICKFIX` and ADR 0003).

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use roxmltree::{Document, Node};

use crate::scenario::Diagnostic;

/// Errors listed per dictionary before the rest are dropped.
const MAX_ERRORS: usize = 20;

/// FIX versions sparring speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixVersion {
    Fix42,
    Fix44,
    Fix50Sp2,
}

impl FixVersion {
    /// The scenario's `protocol` value.
    pub(crate) fn protocol(self) -> &'static str {
        match self {
            FixVersion::Fix42 => "fix42",
            FixVersion::Fix44 => "fix44",
            FixVersion::Fix50Sp2 => "fix50sp2",
        }
    }

    pub(crate) fn begin_string(self) -> &'static str {
        match self {
            FixVersion::Fix42 => "FIX.4.2",
            FixVersion::Fix44 => "FIX.4.4",
            FixVersion::Fix50Sp2 => "FIXT.1.1",
        }
    }
}

#[derive(Debug)]
pub(crate) struct Dictionary {
    fields: HashMap<u32, Field>,
    tags_by_name: HashMap<String, u32>,
    messages: Vec<MessageDef>,
    pub header: Vec<Member>,
    pub trailer: Vec<Member>,
}

#[derive(Debug)]
pub(crate) struct Field {
    pub tag: u32,
    pub name: String,
    /// QuickFIX type name, e.g. `CHAR`, `PRICE`, `NUMINGROUP`, `DATA`.
    pub kind: String,
    /// Enum values with their descriptions, in dictionary order.
    values: Vec<(String, String)>,
}

#[derive(Debug)]
pub(crate) struct MessageDef {
    pub name: String,
    pub msg_type: String,
    pub admin: bool,
    pub body: Vec<Member>,
}

/// One entry of a message layout. Components are already flattened away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Member {
    Field(u32),
    /// A repeating group: its count field and the layout of one entry, whose
    /// first member is the entry delimiter.
    Group {
        count: u32,
        entry: Vec<Member>,
    },
}

impl Member {
    /// The field's tag, or the group's count field.
    pub(crate) fn tag(&self) -> u32 {
        match self {
            Member::Field(tag) | Member::Group { count: tag, .. } => *tag,
        }
    }
}

/// Where a field sits in a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placement<'d> {
    /// A plain field of the layout.
    Field,
    /// The count field of a group, with the layout of one entry.
    Count(&'d [Member]),
    /// A field inside a group of the layout, with the group's count field.
    InGroup(u32),
    /// Not in the layout.
    Unlisted,
}

/// Where `tag` sits in `layouts`, taken as one layout.
pub(crate) fn place<'d>(layouts: &[&'d [Member]], tag: u32) -> Placement<'d> {
    let members = || layouts.iter().flat_map(|layout| layout.iter());
    for member in members() {
        match member {
            Member::Field(field) if *field == tag => return Placement::Field,
            Member::Group { count, entry } if *count == tag => return Placement::Count(entry),
            _ => {}
        }
    }
    members()
        .find_map(|member| match member {
            Member::Group { count, entry } if contains(entry, tag) => {
                Some(Placement::InGroup(*count))
            }
            _ => None,
        })
        .unwrap_or(Placement::Unlisted)
}

/// The entry layout of the group whose count field is `count`, anywhere in
/// `layout`.
fn find_entry(layout: &[Member], count: u32) -> Option<&[Member]> {
    layout.iter().find_map(|member| match member {
        Member::Group { count: tag, entry } if *tag == count => Some(entry.as_slice()),
        Member::Group { entry, .. } => find_entry(entry, count),
        Member::Field(_) => None,
    })
}

fn contains(layout: &[Member], tag: u32) -> bool {
    layout.iter().any(|member| match member {
        Member::Field(field) => *field == tag,
        Member::Group { count, entry } => *count == tag || contains(entry, tag),
    })
}

/// Every problem found in one dictionary file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DictionaryError {
    pub diagnostics: Vec<Diagnostic>,
}

impl Dictionary {
    /// The built-in dictionary for `version`, parsed once per process.
    pub(crate) fn builtin(version: FixVersion) -> Result<Arc<Dictionary>, DictionaryError> {
        static FIX42: OnceLock<Result<Arc<Dictionary>, DictionaryError>> = OnceLock::new();
        static FIX44: OnceLock<Result<Arc<Dictionary>, DictionaryError>> = OnceLock::new();
        static FIX50SP2: OnceLock<Result<Arc<Dictionary>, DictionaryError>> = OnceLock::new();

        let (cell, xml) = match version {
            FixVersion::Fix42 => (&FIX42, include_str!("../../dictionaries/FIX42.xml")),
            FixVersion::Fix44 => (&FIX44, include_str!("../../dictionaries/FIX44.xml")),
            FixVersion::Fix50Sp2 => (&FIX50SP2, include_str!("../../dictionaries/FIX50SP2.xml")),
        };
        cell.get_or_init(|| Dictionary::for_version(version, xml).map(Arc::new))
            .clone()
    }

    /// Loads `xml` as the application dictionary for `version`. FIX 5.0 takes
    /// its header, trailer and session messages from the built-in FIXT 1.1.
    pub(crate) fn for_version(
        version: FixVersion,
        xml: &str,
    ) -> Result<Dictionary, DictionaryError> {
        let app = Dictionary::parse(xml)?;
        match version {
            FixVersion::Fix42 | FixVersion::Fix44 => Ok(app),
            FixVersion::Fix50Sp2 => {
                let transport = Dictionary::parse(include_str!("../../dictionaries/FIXT11.xml"))?;
                Ok(app.over_transport(transport))
            }
        }
    }

    pub(crate) fn parse(xml: &str) -> Result<Dictionary, DictionaryError> {
        let document = Document::parse(xml).map_err(|err| {
            let pos = err.pos();
            // roxmltree ends its message with the position, which the diagnostic carries.
            let text = err.to_string();
            let suffix = format!(" at {}:{}", pos.row, pos.col);
            let message = text.strip_suffix(&suffix).unwrap_or(&text);
            DictionaryError {
                diagnostics: vec![diagnostic(Some((pos.row, pos.col)), message)],
            }
        })?;
        Loader::new(&document).load()
    }

    pub(crate) fn message(&self, name: &str) -> Option<&MessageDef> {
        self.messages.iter().find(|message| message.name == name)
    }

    pub(crate) fn message_by_type(&self, msg_type: &str) -> Option<&MessageDef> {
        self.messages
            .iter()
            .find(|message| message.msg_type == msg_type)
    }

    pub(crate) fn field(&self, name: &str) -> Option<&Field> {
        self.tags_by_name
            .get(name)
            .and_then(|tag| self.fields.get(tag))
    }

    pub(crate) fn field_by_tag(&self, tag: u32) -> Option<&Field> {
        self.fields.get(&tag)
    }

    /// Where `tag` sits in a message with this `body`, header and trailer
    /// included.
    pub(crate) fn placement<'d>(&'d self, body: &'d [Member], tag: u32) -> Placement<'d> {
        place(&[&self.header, body, &self.trailer], tag)
    }

    /// The entry layout of the group whose count field is `count`, from the
    /// first layout that has it: header, trailer, then the messages.
    pub(crate) fn group_entry(&self, count: u32) -> Option<&[Member]> {
        [&self.header, &self.trailer]
            .into_iter()
            .chain(self.messages.iter().map(|message| &message.body))
            .find_map(|layout| find_entry(layout, count))
    }

    /// `Side (54)`, or `tag 5001` for fields the dictionary lacks.
    pub(crate) fn field_label(&self, tag: u32) -> String {
        match self.field_by_tag(tag) {
            Some(field) => format!("{} ({tag})", field.name),
            None => format!("tag {tag}"),
        }
    }

    /// A plain (non-group) field of the standard header.
    pub(crate) fn is_header_field(&self, tag: u32) -> bool {
        self.header.contains(&Member::Field(tag))
    }

    /// Every field name, for "did you mean" suggestions.
    pub(crate) fn field_names(&self) -> impl Iterator<Item = &str> {
        self.tags_by_name.keys().map(String::as_str)
    }

    /// Every message name, for "did you mean" suggestions.
    pub(crate) fn message_names(&self) -> impl Iterator<Item = &str> {
        self.messages.iter().map(|message| message.name.as_str())
    }

    /// Application dictionary layered over a transport one (FIXT): the
    /// transport's header, trailer and session messages, the union of fields.
    fn over_transport(mut self, transport: Dictionary) -> Dictionary {
        for (tag, field) in transport.fields {
            self.fields.entry(tag).or_insert(field);
        }
        for (name, tag) in transport.tags_by_name {
            self.tags_by_name.entry(name).or_insert(tag);
        }
        let app_messages = std::mem::take(&mut self.messages);
        self.messages = transport.messages;
        self.messages
            .extend(app_messages.into_iter().filter(|message| !message.admin));
        self.header = transport.header;
        self.trailer = transport.trailer;
        self
    }
}

impl Field {
    /// The raw value `text` stands for: itself when it is one of the field's
    /// values, else the value whose description matches ignoring case and
    /// underscores (`Buy`, `BUY`, `SellShort`). `None` when neither.
    pub(crate) fn resolve<'a>(&'a self, text: &str) -> Option<&'a str> {
        if let Some((value, _)) = self.values.iter().find(|(value, _)| value == text) {
            return Some(value);
        }
        let wanted = normalize(text);
        self.values
            .iter()
            .find(|(_, description)| normalize(description) == wanted)
            .map(|(value, _)| value.as_str())
    }

    /// The description of a raw value, e.g. `BUY` for `1`.
    pub(crate) fn describe(&self, value: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(raw, _)| raw == value)
            .map(|(_, description)| description.as_str())
    }

    pub(crate) fn has_values(&self) -> bool {
        !self.values.is_empty()
    }
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|&c| c != '_')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn diagnostic(at: Option<(u32, u32)>, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        line: at.map(|(line, _)| line as usize),
        column: at.map(|(_, column)| column as usize),
        message: message.into(),
    }
}

struct Loader<'a, 'input> {
    document: &'a Document<'input>,
    components: HashMap<&'a str, Node<'a, 'input>>,
    tags_by_name: HashMap<String, u32>,
    errors: Vec<Diagnostic>,
}

impl<'a, 'input> Loader<'a, 'input> {
    fn new(document: &'a Document<'input>) -> Self {
        Loader {
            document,
            components: HashMap::new(),
            tags_by_name: HashMap::new(),
            errors: Vec::new(),
        }
    }

    fn load(mut self) -> Result<Dictionary, DictionaryError> {
        let root = self.document.root_element();
        if !root.has_tag_name("fix") {
            self.error(root, "the root element must be <fix>");
            return Err(self.finish_err());
        }

        let fields = self.fields(root);
        for component in section(root, "components") {
            if let Some(name) = self.required(component, "name") {
                self.components.insert(name, component);
            }
        }

        let header = section_node(root, "header")
            .map(|node| self.layout(node, &mut Vec::new()))
            .unwrap_or_default();
        let trailer = section_node(root, "trailer")
            .map(|node| self.layout(node, &mut Vec::new()))
            .unwrap_or_default();
        let messages = section(root, "messages")
            .filter(|node| node.has_tag_name("message"))
            .filter_map(|node| {
                let name = self.required(node, "name")?;
                let msg_type = self.required(node, "msgtype")?;
                Some(MessageDef {
                    name: name.to_owned(),
                    msg_type: msg_type.to_owned(),
                    admin: node.attribute("msgcat") == Some("admin"),
                    body: self.layout(node, &mut Vec::new()),
                })
            })
            .collect();

        if !self.errors.is_empty() {
            return Err(self.finish_err());
        }
        Ok(Dictionary {
            fields,
            tags_by_name: self.tags_by_name,
            messages,
            header,
            trailer,
        })
    }

    fn fields(&mut self, root: Node<'a, 'input>) -> HashMap<u32, Field> {
        let mut fields: HashMap<u32, Field> = HashMap::new();
        for node in section(root, "fields").filter(|node| node.has_tag_name("field")) {
            let Some((tag, name, kind)) = self.field_attributes(node) else {
                continue;
            };
            if let Some(existing) = fields.get(&tag) {
                let message = format!(
                    "tag {tag} is defined twice: '{}' and '{name}'",
                    existing.name
                );
                self.error(node, message);
                continue;
            }
            let field = Field {
                tag,
                name: name.to_owned(),
                kind: kind.to_owned(),
                values: self.enum_values(node),
            };
            self.tags_by_name.insert(field.name.clone(), tag);
            fields.insert(tag, field);
        }
        fields
    }

    /// The tag, name and type of a `<field number name type>`.
    fn field_attributes(&mut self, node: Node<'a, 'input>) -> Option<(u32, &'a str, &'a str)> {
        // All three are read before giving up, so each missing one is reported.
        let (Some(number), Some(name), Some(kind)) = (
            self.required(node, "number"),
            self.required(node, "name"),
            self.required(node, "type"),
        ) else {
            return None;
        };
        let Ok(tag) = number.parse::<u32>() else {
            self.error(
                node,
                format!("field '{name}' has number '{number}', not a positive integer"),
            );
            return None;
        };
        Some((tag, name, kind))
    }

    /// The `<value enum description>`s of a field, as `(value, description)`.
    fn enum_values(&mut self, node: Node<'a, 'input>) -> Vec<(String, String)> {
        node.children()
            .filter(|child| child.has_tag_name("value"))
            .filter_map(|value| {
                let raw = self.required(value, "enum")?;
                let description = self.required(value, "description")?;
                Some((raw.to_owned(), description.to_owned()))
            })
            .collect()
    }

    /// The members of a message, component, group, header or trailer, with
    /// components flattened in. `stack` holds the components being expanded,
    /// to report cycles.
    fn layout(&mut self, node: Node<'a, 'input>, stack: &mut Vec<&'a str>) -> Vec<Member> {
        let mut members = Vec::new();
        for child in node.children().filter(Node::is_element) {
            let kind = child.tag_name().name();
            if !matches!(kind, "field" | "group" | "component") {
                continue;
            }
            let Some(name) = self.required(child, "name") else {
                continue;
            };

            if kind == "component" {
                let Some(&component) = self.components.get(name) else {
                    self.error(child, format!("unknown component '{name}'"));
                    continue;
                };
                if stack.contains(&name) {
                    self.error(child, format!("component '{name}' contains itself"));
                    continue;
                }
                stack.push(name);
                members.extend(self.layout(component, stack));
                stack.pop();
                continue;
            }

            let Some(&tag) = self.tags_by_name.get(name) else {
                self.error(child, format!("unknown field '{name}'"));
                continue;
            };
            if kind == "group" {
                let entry = self.layout(child, stack);
                members.push(Member::Group { count: tag, entry });
            } else {
                members.push(Member::Field(tag));
            }
        }
        members
    }

    fn required(&mut self, node: Node<'a, 'input>, attribute: &str) -> Option<&'a str> {
        let value = node.attribute(attribute);
        if value.is_none() {
            let element = node.tag_name().name();
            self.error(
                node,
                format!("<{element}> is missing its '{attribute}' attribute"),
            );
        }
        value
    }

    /// Reports a problem once: a broken component is expanded for every
    /// message that uses it.
    fn error(&mut self, node: Node<'a, 'input>, message: impl Into<String>) {
        let pos = self.document.text_pos_at(node.range().start);
        let diagnostic = diagnostic(Some((pos.row, pos.col)), message);
        if !self.errors.contains(&diagnostic) {
            self.errors.push(diagnostic);
        }
    }

    fn finish_err(mut self) -> DictionaryError {
        self.errors.truncate(MAX_ERRORS);
        DictionaryError {
            diagnostics: self.errors,
        }
    }
}

fn section_node<'a, 'input>(root: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    root.children().find(|node| node.has_tag_name(name))
}

/// The element children of a top-level section, or nothing if it is absent.
fn section<'a, 'input>(
    root: Node<'a, 'input>,
    name: &str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    section_node(root, name)
        .into_iter()
        .flat_map(|node| node.children())
        .filter(Node::is_element)
}

#[cfg(test)]
mod tests;
