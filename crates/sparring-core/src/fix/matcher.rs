//! Matching a received FIX message against what a `recv` expects.

use crate::fix::{
    codec::FixMessage,
    dictionary::Dictionary,
    session::type_label,
    spec::{Expect, Expected, Matcher},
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

    let failures: Vec<String> = expected
        .fields
        .iter()
        .filter(|(tag, expect)| !accepts(expect, message.get(*tag)))
        .map(|(tag, expect)| {
            let show = |value: &[u8]| shown(dictionary, *tag, value);
            let got = match message.get(*tag) {
                Some(value) => format!("got {}", show(value)),
                None => "missing".to_owned(),
            };
            format!(
                "  {}: expected {}; {got}",
                dictionary.field_label(*tag),
                wanted(expect, show)
            )
        })
        .collect();

    (!failures.is_empty()).then(|| {
        format!(
            "{} ({}) did not match:\n{}\n  received: {message}",
            expected.name,
            expected.msg_type,
            failures.join("\n")
        )
    })
}

/// Whether a field's value, or its absence, satisfies `expect`.
fn accepts(expect: &Expect, got: Option<&[u8]>) -> bool {
    match (expect, got) {
        (Expect::Matching(Matcher::Absent), got) => got.is_none(),
        (_, None) => false,
        (Expect::Equals(value), Some(got)) => got == value.as_bytes(),
        (Expect::Matching(Matcher::OneOf(values)), Some(got)) => {
            values.iter().any(|value| got == value.as_bytes())
        }
        (Expect::Matching(Matcher::Regex(regex)), Some(got)) => {
            std::str::from_utf8(got).is_ok_and(|got| regex.is_match(got))
        }
        (Expect::Matching(Matcher::Present), Some(_)) => true,
    }
}

/// What `expect` asks for, values shown through `show`.
fn wanted(expect: &Expect, show: impl Fn(&[u8]) -> String) -> String {
    match expect {
        Expect::Equals(value) => show(value.as_bytes()),
        Expect::Matching(Matcher::OneOf(values)) => {
            let values: Vec<String> = values.iter().map(|value| show(value.as_bytes())).collect();
            format!("one of {}", values.join(", "))
        }
        Expect::Matching(Matcher::Regex(regex)) => format!("to match /{regex}/"),
        Expect::Matching(Matcher::Present) => "present".to_owned(),
        Expect::Matching(Matcher::Absent) => "absent".to_owned(),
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
