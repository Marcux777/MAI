use chrono::{DateTime, NaiveDateTime, Utc};

pub fn now_utc_sqlite() -> String {
    Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn now_utc_iso() -> String {
    Utc::now().to_rfc3339()
}

/// Parses legacy SQLite timestamps (`YYYY-MM-DD HH:MM:SS` with optional fractional seconds)
/// as well as ISO-8601 / RFC3339 strings into `DateTime<Utc>`.
pub fn parse_sqlite_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }

    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(DateTime::from_naive_utc_and_offset(naive, Utc));
        }
    }

    None
}

pub fn normalize_timestamp_opt(raw: Option<String>) -> Option<String> {
    let val = raw?;
    if let Some(dt) = parse_sqlite_timestamp(&val) {
        Some(dt.to_rfc3339())
    } else if val.trim().is_empty() {
        None
    } else {
        Some(val)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_sqlite_timestamp;

    #[test]
    fn parses_legacy_and_iso_timestamps() {
        assert!(parse_sqlite_timestamp("2025-09-29 21:47:00").is_some());
        assert!(parse_sqlite_timestamp("2025-09-29 21:47:00.123456").is_some());
        assert!(parse_sqlite_timestamp("2025-09-29T21:47:00Z").is_some());
        assert!(parse_sqlite_timestamp("2025-09-29T21:47:00+00:00").is_some());
        assert!(parse_sqlite_timestamp("not-a-timestamp").is_none());
    }
}
