//! Allocation-free, panic-free number parsing for AT responses.

/// Parses an unsigned decimal integer of at most `max_digits` digits
/// (no sign, no whitespace, no empty string).
fn unsigned(text: &str, max_digits: usize) -> Option<u64> {
    if text.is_empty() || text.len() > max_digits {
        return None;
    }
    let mut value = 0_u64;
    for byte in text.bytes() {
        let digit = byte.checked_sub(b'0').filter(|digit| *digit <= 9)?;
        value = value.checked_mul(10)?.checked_add(u64::from(digit))?;
    }
    Some(value)
}

/// Parses a decimal `u8`.
#[must_use]
pub fn u8_dec(text: &str) -> Option<u8> {
    unsigned(text, 3).and_then(|value| u8::try_from(value).ok())
}

/// Parses a decimal `u16`.
#[must_use]
pub fn u16_dec(text: &str) -> Option<u16> {
    unsigned(text, 5).and_then(|value| u16::try_from(value).ok())
}

/// Parses a decimal `u32`.
#[must_use]
pub fn u32_dec(text: &str) -> Option<u32> {
    unsigned(text, 10).and_then(|value| u32::try_from(value).ok())
}

/// Parses a hexadecimal `u32` without a prefix, in either case.
#[must_use]
pub fn u32_hex(text: &str) -> Option<u32> {
    // `from_str_radix` would also take a sign.
    if !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(text, 16).ok()
}

/// Parses a signed decimal number such as `-34.6037125` into an integer
/// scaled by `10^frac_digits`, rounding half away from zero on the first
/// dropped digit. No floating point is involved, so the result is exact.
///
/// Accepts an optional leading `+`/`-`, at least one digit, and at most one
/// `.`; at most 9 integer digits (keeps every intermediate within `i64`).
#[must_use]
pub fn fixed_point(text: &str, frac_digits: u32) -> Option<i64> {
    let (negative, body) = match text.as_bytes().first() {
        Some(b'-') => (true, text.get(1..)?),
        Some(b'+') => (false, text.get(1..)?),
        _ => (false, text),
    };
    let (int_part, frac_part) = match body.split_once('.') {
        Some((int_part, frac_part)) => (int_part, frac_part),
        None => (body, ""),
    };
    if int_part.is_empty() && frac_part.is_empty() {
        return None;
    }
    if int_part.len() > 9 || frac_part.len() > 18 {
        return None;
    }

    let mut value: i64 = 0;
    for byte in int_part.bytes() {
        value = value.checked_mul(10)?.checked_add(digit(byte)?)?;
    }
    let mut kept = 0;
    let mut round_up = false;
    for (index, byte) in frac_part.bytes().enumerate() {
        let digit = digit(byte)?;
        if index < frac_digits as usize {
            value = value.checked_mul(10)?.checked_add(digit)?;
            kept += 1;
        } else if index == frac_digits as usize {
            round_up = digit >= 5;
        }
    }
    while kept < frac_digits {
        value = value.checked_mul(10)?;
        kept += 1;
    }
    if round_up {
        value = value.checked_add(1)?;
    }
    Some(if negative { -value } else { value })
}

fn digit(byte: u8) -> Option<i64> {
    byte.checked_sub(b'0')
        .filter(|digit| *digit <= 9)
        .map(i64::from)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn integers() {
        assert_eq!(u8_dec("255"), Some(255));
        assert_eq!(u8_dec("256"), None);
        assert_eq!(u8_dec(""), None);
        assert_eq!(u8_dec("-1"), None);
        assert_eq!(u8_dec("1 "), None);
        assert_eq!(u16_dec("65535"), Some(65_535));
        assert_eq!(u16_dec("65536"), None);
        assert_eq!(u32_dec("4294967295"), Some(u32::MAX));
        assert_eq!(u32_dec("4294967296"), None);
        assert_eq!(u32_dec("99999999999"), None);
        assert_eq!(u32_hex("1a2B"), Some(0x1A2B));
        assert_eq!(u32_hex("FFFFFFFF"), Some(u32::MAX));
        for bad in ["", "100000000", "+1", "-1", "0x1", "g", "1 "] {
            assert_eq!(u32_hex(bad), None, "{bad}");
        }
    }

    #[test]
    fn fixed_point_scaling_and_rounding() {
        assert_eq!(fixed_point("-34.603712", 6), Some(-34_603_712));
        assert_eq!(fixed_point("58.3816", 6), Some(58_381_600));
        assert_eq!(fixed_point("0.0", 6), Some(0));
        assert_eq!(fixed_point("+1.5", 1), Some(15));
        assert_eq!(fixed_point("1.2345675", 6), Some(1_234_568));
        assert_eq!(fixed_point("-1.2345675", 6), Some(-1_234_568));
        assert_eq!(fixed_point("1.2345674999", 6), Some(1_234_567));
        assert_eq!(fixed_point("7", 2), Some(700));
        assert_eq!(fixed_point(".5", 1), Some(5));
        assert_eq!(fixed_point("5.", 1), Some(50));
        assert_eq!(fixed_point("999999999.999", 3), Some(999_999_999_999));
        for bad in [
            "",
            "-",
            ".",
            "1.2.3",
            "1e5",
            "nan",
            "--1",
            "1,0",
            " 1",
            "1234567890",
        ] {
            assert_eq!(fixed_point(bad, 3), None, "{bad}");
        }
    }

    proptest! {
        #[test]
        fn fixed_point_matches_integer_formatting(micro in -180_000_000_i64..=180_000_000) {
            let sign = if micro < 0 { "-" } else { "" };
            let text = format!("{sign}{}.{:06}", micro.abs() / 1_000_000, micro.abs() % 1_000_000);
            prop_assert_eq!(fixed_point(&text, 6), Some(micro));
        }

        #[test]
        fn fixed_point_never_panics(text in "[-+0-9.]{0,30}", digits in 0_u32..=8) {
            let _ = fixed_point(&text, digits);
        }
    }
}
