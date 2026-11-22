/// Converts an ISBN-10 or ISBN-13 string into a validated canonical ISBN-13.
///
/// Only ASCII digits (`0..=9`) and `'X'`/`'x'` (only in the 10th position of ISBN-10)
/// are accepted. Non-ASCII digits (e.g. fullwidth) and invalid checksums return `None`.
pub fn isbn13(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .collect();

    match chars.len() {
        10 => {
            if !chars[..9].iter().all(|c| c.is_ascii_digit()) {
                return None;
            }
            if !validate_isbn10(&chars) {
                return None;
            }
            isbn10_to_13(&chars[..9])
        }
        13 => {
            if !chars.iter().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let candidate: String = chars.into_iter().collect();
            if validate_isbn13(&candidate) {
                Some(candidate)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn validate_isbn10(chars: &[char]) -> bool {
    if chars.len() != 10 {
        return false;
    }
    let mut sum: u32 = 0;
    for (idx, &ch) in chars.iter().enumerate() {
        let weight = (10 - idx) as u32;
        let val = if idx == 9 && (ch == 'X' || ch == 'x') {
            10
        } else if let Some(d) = ch.to_digit(10) {
            d
        } else {
            return false;
        };
        sum += val * weight;
    }
    sum.is_multiple_of(11)
}

fn isbn10_to_13(prefix9: &[char]) -> Option<String> {
    if prefix9.len() != 9 {
        return None;
    }
    let mut core = String::with_capacity(13);
    core.push_str("978");
    for &ch in prefix9 {
        if !ch.is_ascii_digit() {
            return None;
        }
        core.push(ch);
    }
    let mut check_sum: u32 = 0;
    for (idx, ch) in core.chars().enumerate() {
        let d = ch.to_digit(10)?;
        let weight = if idx % 2 == 0 { 1 } else { 3 };
        check_sum += d * weight;
    }
    let check_digit = (10 - (check_sum % 10)) % 10;
    core.push(char::from_digit(check_digit, 10)?);
    Some(core)
}

pub fn validate_isbn13(value: &str) -> bool {
    if value.len() != 13 || !value.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    // Reject all-zero 13-digit ISBNs? Wait: 9780000000000 has sum = 9*1+7*3+8*1 = 38, 38 % 10 != 0.
    // 0000000000000 has sum = 0; check 978/979 prefix or mod 10? Spec vector:
    // "9780000000000" fails mod 10 (9+21+8=38).
    let mut total: u32 = 0;
    for (idx, ch) in value.chars().enumerate() {
        let Some(d) = ch.to_digit(10) else {
            return false;
        };
        let weight = if idx % 2 == 0 { 1 } else { 3 };
        total += d * weight;
    }
    total.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::isbn13;

    #[test]
    fn reference_vectors_match_req1() {
        assert_eq!(isbn13("0441569595").as_deref(), Some("9780441569595"));
        assert_eq!(isbn13("123456789X").as_deref(), Some("9781234567897"));
        assert_eq!(isbn13("123456789x").as_deref(), Some("9781234567897"));
        assert_eq!(isbn13("978-0-306-40615-7").as_deref(), Some("9780306406157"));

        assert_eq!(isbn13(""), None);
        assert_eq!(isbn13("   "), None);
        assert_eq!(isbn13("9780000000000"), None);
        assert_eq!(isbn13("1234567890"), None);
        assert_eq!(isbn13("12X4567890"), None);
        assert_eq!(isbn13("９７８０３０６４０６１５７"), None);
    }

    proptest! {
        #[test]
        fn isbn13_never_panics_and_returns_valid_ascii_13_digits(s in ".*") {
            if let Some(res) = isbn13(&s) {
                prop_assert_eq!(res.len(), 13);
                prop_assert!(res.chars().all(|c| c.is_ascii_digit()));
            }
        }
    }
}
