//! Hex dumps used in failure details and warnings.

/// Most bytes shown on one dump line.
const MAX_SHOWN: usize = 256;

/// `48 45 4c 4c 4f`, cut to [`MAX_SHOWN`] bytes with a trailing `…`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    dump(bytes, 0, bytes.len().min(MAX_SHOWN), None)
}

/// Index of the first byte where `received` stops agreeing with `expected`.
/// Only compares the bytes both have.
pub(crate) fn first_difference(expected: &[u8], received: &[u8]) -> Option<usize> {
    expected.iter().zip(received).position(|(e, r)| e != r)
}

/// Two aligned dump lines with the differing byte bracketed, windowed around it
/// when either side is longer than [`MAX_SHOWN`].
pub(crate) fn mismatch(expected: &[u8], received: &[u8], at: usize) -> String {
    let longest = expected.len().max(received.len());
    let start = at
        .saturating_sub(MAX_SHOWN / 2)
        .min(longest.saturating_sub(MAX_SHOWN));
    let line = |bytes: &[u8]| {
        let end = bytes.len().min(start + MAX_SHOWN);
        dump(bytes, start.min(end), end, Some(at))
    };
    format!(
        "  expected: {}\n  received: {}",
        line(expected),
        line(received)
    )
}

fn dump(bytes: &[u8], start: usize, end: usize, mark: Option<usize>) -> String {
    let shown: Vec<String> = bytes[start..end]
        .iter()
        .enumerate()
        .map(|(offset, byte)| {
            if Some(start + offset) == mark {
                format!("[{byte:02x}]")
            } else {
                format!("{byte:02x}")
            }
        })
        .collect();
    let before = if start > 0 { "… " } else { "" };
    let after = if end < bytes.len() { " …" } else { "" };
    format!("{before}{}{after}", shown.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_dump() {
        assert_eq!(hex(b"HI\n"), "48 49 0a");
        assert_eq!(hex(&[0u8; 300]).matches("00").count(), MAX_SHOWN);
        assert!(hex(&[0u8; 300]).ends_with(" …"));
    }

    #[test]
    fn marks_first_difference() {
        let expected = b"\x14\x00user1";
        let received = b"\x14\x00admin";
        let at = first_difference(expected, received).unwrap();
        assert_eq!(at, 2);
        assert_eq!(
            mismatch(expected, received, at),
            "  expected: 14 00 [75] 73 65 72 31\n  received: 14 00 [61] 64 6d 69 6e"
        );
    }

    #[test]
    fn windows_long_messages_around_the_difference() {
        let expected = vec![0u8; 1000];
        let mut received = expected.clone();
        received[700] = 1;
        let text = mismatch(&expected, &received, 700);
        assert!(text.contains("[01]"), "{text}");
        assert!(text.lines().all(|line| line.contains("… ")), "{text}");
    }

    #[test]
    fn no_difference_in_shared_prefix() {
        assert_eq!(first_difference(b"PING", b"PI"), None);
    }
}
