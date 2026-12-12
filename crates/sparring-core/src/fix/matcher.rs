//! Matching a received FIX message against what a `recv` expects (spec §5).

use crate::fix::{
    codec::FixMessage,
    dictionary::Dictionary,
    session::type_label,
    spec::{FixSpec, Rule},
};

/// `None` when `message` matches `spec`; otherwise every failing field, then
/// the message as received.
pub(crate) fn mismatch(
    spec: &FixSpec,
    message: &FixMessage,
    dictionary: &Dictionary,
) -> Option<String> {
    let msg_type = String::from_utf8_lossy(message.msg_type().unwrap_or_default());
    if msg_type != spec.msg_type {
        return Some(format!(
            "expected {} ({}), got {}\n  received: {message}",
            spec.name,
            spec.msg_type,
            type_label(dictionary, &msg_type)
        ));
    }

    let mut failures = Vec::new();
    for field in &spec.fields {
        let got = message.get(field.tag);
        let matches = match (&field.rule, got) {
            (Rule::Absent, got) => got.is_none(),
            (_, None) => false,
            (Rule::Value(value), Some(got)) => got == value.as_bytes(),
            (Rule::OneOf(values), Some(got)) => values.iter().any(|value| got == value.as_bytes()),
            (Rule::Regex(regex), Some(got)) => {
                std::str::from_utf8(got).is_ok_and(|got| regex.is_match(got))
            }
            (Rule::Present, Some(_)) => true,
            // Rejected when loading: templates only work in `send`.
            (Rule::Template(_), Some(_)) => true,
        };
        if matches {
            continue;
        }

        let show = |value: &[u8]| shown(dictionary, field.tag, value);
        let expected = match &field.rule {
            Rule::Value(value) => show(value.as_bytes()),
            Rule::OneOf(values) => format!(
                "one of {}",
                values
                    .iter()
                    .map(|value| show(value.as_bytes()))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Rule::Regex(regex) => format!("to match /{regex}/"),
            Rule::Present => "present".to_owned(),
            Rule::Absent => "absent".to_owned(),
            Rule::Template(_) => "a templated value".to_owned(),
        };
        let got = match got {
            Some(value) => format!("got {}", show(value)),
            None => "missing".to_owned(),
        };
        let name = match dictionary.field_by_tag(field.tag) {
            Some(known) => format!("{} ({})", known.name, field.tag),
            None => format!("tag {}", field.tag),
        };
        failures.push(format!("  {name}: expected {expected}; {got}"));
    }

    (!failures.is_empty()).then(|| {
        format!(
            "{} ({}) did not match:\n{}\n  received: {message}",
            spec.name,
            spec.msg_type,
            failures.join("\n")
        )
    })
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
