//! Matching a received FIX message against what a `recv` expects.

use crate::fix::{
    codec::{FixMessage, Scope},
    dictionary::Dictionary,
    session::type_label,
    spec::{Expect, Expected, Group, Matcher},
};

/// `None` when `message` matches; otherwise every failing field, then the
/// message as received.
pub(crate) fn mismatch(
    expected: &Expected,
    message: &FixMessage,
    dictionary: &Dictionary,
) -> Option<String> {
    let msg_type = String::from_utf8_lossy(message.msg_type().unwrap_or_default());
    if msg_type != expected.msg_type {
        return Some(format!(
            "expected {} ({}), got {}\n  received: {message}",
            expected.name,
            expected.msg_type,
            type_label(dictionary, &msg_type)
        ));
    }

    let mut failures = Vec::new();
    check(
        &expected.fields,
        message.scope(),
        "",
        dictionary,
        &mut failures,
    );
    (!failures.is_empty()).then(|| {
        format!(
            "{} ({}) did not match:\n{}\n  received: {message}",
            expected.name,
            expected.msg_type,
            failures.join("\n")
        )
    })
}

/// A field check other than a group.
#[derive(Clone, Copy)]
enum Leaf<'e> {
    Equals(&'e str),
    Matching(&'e Matcher),
}

/// Adds a failure line for each of `fields` that `scope` does not satisfy.
/// `prefix` names the group entry, as in `NoPartyIDs (453)[1] `.
fn check(
    fields: &[(u32, Expect)],
    scope: Scope,
    prefix: &str,
    dictionary: &Dictionary,
    failures: &mut Vec<String>,
) {
    for (tag, expect) in fields {
        let label = format!("{prefix}{}", dictionary.field_label(*tag));
        let leaf = match expect {
            Expect::Equals(value) => Leaf::Equals(value),
            Expect::Matching(matcher) => Leaf::Matching(matcher),
            Expect::Group(group) => {
                check_group(*tag, group, scope, &label, dictionary, failures);
                continue;
            }
        };
        let got = scope.get(*tag);
        if accepts(leaf, got) {
            continue;
        }
        let show = |value: &[u8]| shown(dictionary, *tag, value);
        let got = match got {
            Some(value) => format!("got {}", show(value)),
            None => "missing".to_owned(),
        };
        failures.push(format!("  {label}: expected {}; {got}", wanted(leaf, show)));
    }
}

/// Checks a group: its count field agrees with the entries that follow it,
/// there are as many entries as `group` lists, and each one matches.
fn check_group(
    tag: u32,
    group: &Group<(u32, Expect)>,
    scope: Scope,
    label: &str,
    dictionary: &Dictionary,
    failures: &mut Vec<String>,
) {
    let Some(count) = scope.get(tag) else {
        if !group.entries.is_empty() {
            let wanted = entries(group.entries.len());
            failures.push(format!("  {label}: expected {wanted}; missing"));
        }
        return;
    };
    let got = scope.entries(tag).unwrap_or_default();
    let counted = std::str::from_utf8(count)
        .ok()
        .and_then(|count| count.parse().ok());
    if counted != Some(got.len()) {
        let verb = if got.len() == 1 { "starts" } else { "start" };
        failures.push(format!(
            "  {label}: count {}, but {} {verb} with {}",
            String::from_utf8_lossy(count),
            entries(got.len()),
            dictionary.field_label(group.delimiter)
        ));
    } else if got.len() != group.entries.len() {
        let wanted = entries(group.entries.len());
        failures.push(format!("  {label}: expected {wanted}; got {}", got.len()));
    } else {
        for (index, (entry, fields)) in got.iter().zip(&group.entries).enumerate() {
            let prefix = format!("{label}[{index}] ");
            check(fields, *entry, &prefix, dictionary, failures);
        }
    }
}

/// `1 entry`, `2 entries`.
fn entries(count: usize) -> String {
    if count == 1 {
        "1 entry".to_owned()
    } else {
        format!("{count} entries")
    }
}

/// Whether a field's value, or its absence, satisfies `leaf`.
fn accepts(leaf: Leaf, got: Option<&[u8]>) -> bool {
    match (leaf, got) {
        (Leaf::Matching(Matcher::Absent), got) => got.is_none(),
        (_, None) => false,
        (Leaf::Equals(value), Some(got)) => got == value.as_bytes(),
        (Leaf::Matching(Matcher::OneOf(values)), Some(got)) => {
            values.iter().any(|value| got == value.as_bytes())
        }
        (Leaf::Matching(Matcher::Regex(regex)), Some(got)) => {
            std::str::from_utf8(got).is_ok_and(|got| regex.is_match(got))
        }
        (Leaf::Matching(Matcher::Present), Some(_)) => true,
    }
}

/// What `leaf` asks for, values shown through `show`.
fn wanted(leaf: Leaf, show: impl Fn(&[u8]) -> String) -> String {
    match leaf {
        Leaf::Equals(value) => show(value.as_bytes()),
        Leaf::Matching(Matcher::OneOf(values)) => {
            let values: Vec<String> = values.iter().map(|value| show(value.as_bytes())).collect();
            format!("one of {}", values.join(", "))
        }
        Leaf::Matching(Matcher::Regex(regex)) => format!("to match /{regex}/"),
        Leaf::Matching(Matcher::Present) => "present".to_owned(),
        Leaf::Matching(Matcher::Absent) => "absent".to_owned(),
    }
}

/// A value with its enum description when it has one: `1 (BUY)`.
fn shown(dictionary: &Dictionary, tag: u32, value: &[u8]) -> String {
    let text = String::from_utf8_lossy(value);
    match dictionary
        .field_by_tag(tag)
        .and_then(|field| field.describe(&text))
    {
        Some(description) => format!("{text} ({description})"),
        None => text.into_owned(),
    }
}
