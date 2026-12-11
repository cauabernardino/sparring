//! Durations as written in scenarios and on the command line: an integer
//! followed by a unit, e.g. `250ms`, `10s`, `2m`.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct DurationError(String);

/// Parses a duration such as `500ms`, `2s` or `1m`. A bare number is rejected,
/// since `2` could mean seconds or milliseconds.
pub fn parse_duration(text: &str) -> Result<Duration, DurationError> {
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(digits);

    if number.is_empty() {
        return Err(DurationError(format!(
            "invalid duration '{text}', expected e.g. '500ms', '2s' or '1m'"
        )));
    }
    let too_large = || DurationError(format!("duration '{text}' is too large"));
    let value: u64 = number.parse().map_err(|_| too_large())?;

    match unit {
        "ms" => Ok(Duration::from_millis(value)),
        "s" => Ok(Duration::from_secs(value)),
        "m" => value
            .checked_mul(60)
            .map(Duration::from_secs)
            .ok_or_else(too_large),
        "" => Err(DurationError(format!(
            "duration '{text}' needs a unit, e.g. '{text}s' or '{text}000ms'"
        ))),
        _ => Err(DurationError(format!(
            "unknown unit '{unit}' in duration '{text}', use 'ms', 's' or 'm'"
        ))),
    }
}

/// Formats a duration the way scenarios write it, picking the largest exact unit.
pub(crate) fn format_duration(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis % 60_000 == 0 && millis > 0 {
        format!("{}m", millis / 60_000)
    } else if millis % 1000 == 0 {
        format!("{}s", millis / 1000)
    } else {
        format!("{millis}ms")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(parse_duration("250ms"), Ok(Duration::from_millis(250)));
        assert_eq!(parse_duration("10s"), Ok(Duration::from_secs(10)));
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
        assert_eq!(parse_duration("0ms"), Ok(Duration::ZERO));
    }

    #[test]
    fn bare_number_asks_for_a_unit() {
        let err = parse_duration("2").unwrap_err().to_string();
        assert_eq!(err, "duration '2' needs a unit, e.g. '2s' or '2000ms'");
    }

    #[test]
    fn rejects_malformed() {
        for text in ["", "s", "1.5s", "-1s", "1 s", "1h", "1sec"] {
            assert!(parse_duration(text).is_err(), "{text:?} should be rejected");
        }
        assert!(parse_duration("99999999999999999999s").is_err());
    }

    #[test]
    fn formats_with_largest_exact_unit() {
        assert_eq!(format_duration(Duration::from_millis(1500)), "1500ms");
        assert_eq!(format_duration(Duration::from_secs(10)), "10s");
        assert_eq!(format_duration(Duration::from_secs(120)), "2m");
        assert_eq!(format_duration(Duration::ZERO), "0s");
    }
}
