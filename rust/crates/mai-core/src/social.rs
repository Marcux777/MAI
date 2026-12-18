use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::isbn::isbn13;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SocialError {
    #[error("UTF-8 inválido no CSV")]
    InvalidUtf8,
    #[error("CSV sem cabecalhos")]
    MissingHeaders,
    #[error("erro ao ler CSV: {0}")]
    CsvParse(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoodreadsRow {
    pub title: String,
    pub authors: Vec<String>,
    pub isbn13: Option<String>,
    pub goodreads_id: Option<String>,
    pub exclusive_shelf: Option<String>,
    pub bookshelves: Vec<String>,
    pub rating: Option<f64>,
    pub publisher: Option<String>,
    pub pub_year: Option<i32>,
    pub pages: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoodreadsSyncOptions {
    pub create_missing: bool,
    pub apply_read_status: bool,
    pub force_read_status: bool,
    pub apply_rating: bool,
    pub overwrite_rating: bool,
    pub apply_tags: bool,
    pub include_bookshelves: bool,
    pub tag_prefix: Option<String>,
    pub apply_identifiers: bool,
    pub dry_run: bool,
}

impl Default for GoodreadsSyncOptions {
    fn default() -> Self {
        Self {
            create_missing: true,
            apply_read_status: true,
            force_read_status: false,
            apply_rating: true,
            overwrite_rating: false,
            apply_tags: true,
            include_bookshelves: false,
            tag_prefix: None,
            apply_identifiers: true,
            dry_run: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct GoodreadsSyncResult {
    pub total: usize,
    pub matched: usize,
    pub matched_goodreads_id: usize,
    pub matched_isbn: usize,
    pub matched_title: usize,
    pub created: usize,
    pub updated: usize,
    pub read_status_updates: usize,
    pub rating_updates: usize,
    pub tag_updates: usize,
    pub identifier_updates: usize,
    pub skipped_no_title: usize,
    pub skipped_missing: usize,
    pub unchanged: usize,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub dry_run: bool,
}

const HEADER_ALIASES: &[(&str, &[&str])] = &[
    ("title", &["title", "book title"]),
    ("author", &["author"]),
    ("additional_authors", &["additional authors"]),
    ("isbn", &["isbn"]),
    ("isbn13", &["isbn13"]),
    ("goodreads_id", &["book id", "goodreads id", "goodreads book id"]),
    ("exclusive_shelf", &["exclusive shelf"]),
    ("bookshelves", &["bookshelves"]),
    ("rating", &["my rating"]),
    ("publisher", &["publisher"]),
    ("pages", &["number of pages", "pages"]),
    ("pub_year", &["year published", "original publication year"]),
];

pub fn parse_goodreads_csv(bytes: &[u8]) -> Result<Vec<GoodreadsRow>, SocialError> {
    let text = std::str::from_utf8(bytes).map_err(|_| SocialError::InvalidUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_reader(text.as_bytes());

    let headers = reader
        .headers()
        .map_err(|e| SocialError::CsvParse(e.to_string()))?
        .clone();
    if headers.is_empty() {
        return Err(SocialError::MissingHeaders);
    }

    let normalized_headers: Vec<String> = headers.iter().map(normalize_header).collect();
    let mut rows = Vec::new();

    for record in reader.records() {
        let rec = record.map_err(|e| SocialError::CsvParse(e.to_string()))?;
        let mut map: HashMap<&str, &str> = HashMap::new();
        for (idx, h) in normalized_headers.iter().enumerate() {
            if let Some(val) = rec.get(idx) {
                map.insert(h.as_str(), val);
            }
        }

        let title = get_field(&map, "title");
        let author = get_field(&map, "author");
        let additional_authors = get_field(&map, "additional_authors");
        let authors = parse_authors(&author, &additional_authors);

        let isbn_raw = {
            let v = get_field(&map, "isbn13");
            if v.is_empty() {
                get_field(&map, "isbn")
            } else {
                v
            }
        };
        let isbn_value = if isbn_raw.is_empty() {
            None
        } else {
            isbn13(&isbn_raw)
        };

        let goodreads_id = non_empty(get_field(&map, "goodreads_id"));
        let exclusive_shelf = normalize_shelf(&get_field(&map, "exclusive_shelf"));
        let bookshelves = parse_bookshelves(&get_field(&map, "bookshelves"));
        let rating = parse_float(&get_field(&map, "rating"));
        let publisher = non_empty(get_field(&map, "publisher"));
        let pages = parse_int(&get_field(&map, "pages"));
        let pub_year = parse_int(&get_field(&map, "pub_year"));

        rows.push(GoodreadsRow {
            title,
            authors,
            isbn13: isbn_value,
            goodreads_id,
            exclusive_shelf,
            bookshelves,
            rating,
            publisher,
            pub_year,
            pages,
        });
    }

    Ok(rows)
}

impl GoodreadsRow {
    /// RF-IMP-01. O catálogo desktop distingue as duas estantes legadas de não lidos.
    pub fn desktop_status(&self) -> Option<crate::reading::ReadingStatus> {
        use crate::reading::ReadingStatus::*;
        match self.exclusive_shelf.as_deref()? {
            "read" => Some(Read),
            "currently-reading" => Some(Reading),
            "to-read" => Some(WantToRead),
            _ => None,
        }
    }
}

pub fn desired_read_status(exclusive_shelf: Option<&str>) -> Option<&'static str> {
    let shelf = exclusive_shelf?.trim().to_lowercase();
    match shelf.as_str() {
        "read" => Some("read"),
        "to-read" | "currently-reading" => Some("unread"),
        _ => None,
    }
}

pub fn shelf_tag(exclusive_shelf: Option<&str>) -> Option<&'static str> {
    let shelf = exclusive_shelf?.trim().to_lowercase();
    match shelf.as_str() {
        "to-read" => Some("to-read"),
        "currently-reading" => Some("currently-reading"),
        _ => None,
    }
}

pub fn build_tags(row: &GoodreadsRow, opts: &GoodreadsSyncOptions) -> Vec<String> {
    let mut tags = Vec::new();
    if let Some(st) = shelf_tag(row.exclusive_shelf.as_deref()) {
        tags.push(st.to_string());
    }
    if opts.include_bookshelves {
        tags.extend(row.bookshelves.iter().cloned());
    }
    let prefixed: Vec<String> = tags
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(|t| apply_tag_prefix(&t, opts.tag_prefix.as_deref()))
        .collect();
    dedupe_ci(prefixed)
}

pub fn merge_tags(existing: &[String], new_tags: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = existing.iter().map(|t| t.to_lowercase()).collect();
    let mut merged = existing.to_vec();
    for tag in new_tags {
        let key = tag.to_lowercase();
        if seen.insert(key) {
            merged.push(tag.clone());
        }
    }
    merged
}

pub fn dedupe_authors(authors: &[String]) -> Vec<String> {
    dedupe_ci(authors.iter().cloned())
}

fn apply_tag_prefix(tag: &str, prefix: Option<&str>) -> String {
    let Some(raw_prefix) = prefix else {
        return tag.to_string();
    };
    let trimmed = raw_prefix.trim();
    if trimmed.is_empty() {
        return tag.to_string();
    }
    let normalized_prefix = if trimmed.ends_with(':') || trimmed.ends_with('/') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:")
    };
    if tag
        .to_lowercase()
        .starts_with(&normalized_prefix.to_lowercase())
    {
        tag.to_string()
    } else {
        format!("{normalized_prefix}{tag}")
    }
}

fn dedupe_ci(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let cleaned = clean_text(&item);
        if cleaned.is_empty() {
            continue;
        }
        let key = cleaned.to_lowercase();
        if seen.insert(key) {
            out.push(cleaned);
        }
    }
    out
}

fn parse_authors(author: &str, additional: &str) -> Vec<String> {
    let mut authors = Vec::new();
    if !author.is_empty() {
        authors.push(clean_text(author));
    }
    if !additional.is_empty() {
        // Split on `,`, `;`, `&`, or ` and ` (matching `\s*(?:,|;|&| and )\s*`).
        for part in split_additional_authors(additional) {
            let name = clean_text(part);
            if !name.is_empty() {
                authors.push(name);
            }
        }
    }
    dedupe_ci(authors)
}

fn split_additional_authors(input: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut start = 0;
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if matches!(bytes[i], b',' | b';' | b'&') {
            result.push(&input[start..i]);
            i += 1;
            start = i;
        } else if input[i..].starts_with(" and ") {
            result.push(&input[start..i]);
            i += 5;
            start = i;
        } else {
            let ch_len = input[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
            i += ch_len;
        }
    }
    if start <= input.len() {
        result.push(&input[start..]);
    }
    result
}

fn parse_bookshelves(raw: &str) -> Vec<String> {
    if raw.is_empty() {
        return Vec::new();
    }
    dedupe_ci(raw.split(',').map(|s| s.to_string()))
}

fn normalize_header(value: &str) -> String {
    value
        .trim()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn get_field(map: &HashMap<&str, &str>, key: &str) -> String {
    let aliases = HEADER_ALIASES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, a)| *a)
        .unwrap_or(&[]);
    for alias in aliases {
        if let Some(&val) = map.get(alias) {
            let cleaned = clean_text(val);
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
    }
    String::new()
}

fn clean_text(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value)
    }
}

fn normalize_shelf(value: &str) -> Option<String> {
    if value.is_empty() {
        return None;
    }
    let shelf = clean_text(value).to_lowercase().replace(' ', "-");
    if shelf.is_empty() {
        None
    } else {
        Some(shelf)
    }
}

fn parse_int(value: &str) -> Option<i32> {
    let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i32>().ok()
}

fn parse_float(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let num: f64 = trimmed.parse().ok()?;
    if num <= 0.0 {
        None
    } else {
        Some(num)
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_goodreads_csv, SocialError};

    #[test]
    fn parses_bom_headers_and_additional_authors() {
        let csv = "\u{feff}Book Id,Title,Author,Additional Authors,ISBN,ISBN13,My Rating,Bookshelves,Exclusive Shelf\n\
                   999,Neuromancer,William Gibson,\"Bruce Sterling, John Shirley & Pat Cadigan and Rudy Rucker\",0441569595,,5,\"sci-fi, cyberpunk\",to-read\n";
        let rows = parse_goodreads_csv(csv.as_bytes()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].isbn13.as_deref(), Some("9780441569595"));
        assert_eq!(
            rows[0].authors,
            vec![
                "William Gibson",
                "Bruce Sterling",
                "John Shirley",
                "Pat Cadigan",
                "Rudy Rucker"
            ]
        );
        assert_eq!(rows[0].exclusive_shelf.as_deref(), Some("to-read"));
        assert_eq!(rows[0].bookshelves, vec!["sci-fi", "cyberpunk"]);
    }

    #[test]
    fn rejects_empty_or_invalid_utf8_csv() {
        assert_eq!(parse_goodreads_csv(b""), Err(SocialError::MissingHeaders));
        assert_eq!(parse_goodreads_csv(&[0xff, 0xfe]), Err(SocialError::InvalidUtf8));
    }
}
