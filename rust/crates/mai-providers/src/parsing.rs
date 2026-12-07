use std::collections::BTreeMap;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

fn non_alnum_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^A-Z0-9]+").unwrap())
}

fn non_isbn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[^0-9Xx]").unwrap())
}

fn series_pos_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)(?:#|book|vol(?:\.|ume)?|tome|no\.?)\s*(\d+(?:\.\d+)?)").unwrap())
}

fn series_in_parens_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\((?P<series>[^)]*?)\s*(?:#|book|vol(?:\.|ume)?|tome|no\.?)\s*(?P<num>\d+(?:\.\d+)?)\)")
            .unwrap()
    })
}

fn series_trailing_num_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?P<name>.+?)[\s,;:-]+(?P<num>\d+(?:\.\d+)?)$").unwrap())
}

fn float_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\d+(?:\.\d+)?").unwrap())
}

pub fn as_string_list(value: Option<&Value>) -> Vec<String> {
    let Some(val) = value else {
        return Vec::new();
    };
    match val {
        Value::String(s) => vec![s.clone()],
        Value::Array(arr) => {
            let mut items = Vec::new();
            for entry in arr {
                match entry {
                    Value::String(s) => items.push(s.clone()),
                    Value::Object(map) => {
                        if let Some(name) = map
                            .get("name")
                            .or_else(|| map.get("label"))
                            .or_else(|| map.get("value"))
                            .and_then(|v| v.as_str())
                        {
                            items.push(name.to_string());
                        }
                    }
                    _ => {}
                }
            }
            items
        }
        _ => Vec::new(),
    }
}

pub fn merge_categories(lists: &[Vec<String>]) -> Vec<String> {
    let mut merged = Vec::new();
    for seq in lists {
        for item in seq {
            if !item.is_empty() {
                merged.push(item.clone());
            }
        }
    }
    merged
}

pub fn first_identifier(value: Option<&Value>) -> Option<String> {
    let val = value?;
    match val {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        Value::Object(map) => {
            for key in ["value", "id", "key", "identifier"] {
                if let Some(found) = first_identifier(map.get(key)) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for entry in arr {
                if let Some(found) = first_identifier(Some(entry)) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

pub fn normalize_identifier_scheme(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let cleaned = non_alnum_re().replace_all(&raw.trim().to_uppercase(), "").to_string();
    if cleaned.contains("ISBN13") {
        Some("ISBN13".to_string())
    } else if cleaned.contains("ISBN10") {
        Some("ISBN10".to_string())
    } else if cleaned.contains("GOODREADS") {
        None
    } else if cleaned.contains("LIBRARYTHING") {
        Some("LIBRARYTHING".to_string())
    } else if cleaned.contains("MUSICBRAINZ") || cleaned == "MBID" {
        Some("MBID".to_string())
    } else if cleaned.contains("OPENLIBRARY") && cleaned.contains("WORK") {
        Some("OLWORK".to_string())
    } else if cleaned.contains("OPENLIBRARY") || cleaned == "OLID" {
        Some("OLID".to_string())
    } else if cleaned.contains("OCLC") {
        Some("OCLC".to_string())
    } else if cleaned.contains("LCCN") {
        Some("LCCN".to_string())
    } else if cleaned.contains("DOI") {
        Some("DOI".to_string())
    } else {
        let up = raw.trim().to_uppercase();
        if up.is_empty() { None } else { Some(up) }
    }
}

pub fn normalize_identifier_value(scheme: &str, value: &str) -> String {
    let text = value.trim();
    if scheme == "ISBN10" || scheme == "ISBN13" {
        non_isbn_re().replace_all(text, "").to_string()
    } else if scheme == "DOI" || scheme == "MBID" {
        text.to_lowercase()
    } else {
        text.to_string()
    }
}

pub fn add_identifier(
    target: &mut BTreeMap<String, String>,
    scheme: Option<&str>,
    value: Option<&Value>,
) {
    let Some(norm_scheme) = normalize_identifier_scheme(scheme) else {
        return;
    };
    let Some(raw_value) = first_identifier(value) else {
        return;
    };
    let cleaned = normalize_identifier_value(&norm_scheme, &raw_value);
    if cleaned.is_empty() {
        return;
    }
    target.entry(norm_scheme).or_insert(cleaned);
}

pub fn add_identifier_str(
    target: &mut BTreeMap<String, String>,
    scheme: Option<&str>,
    value: Option<&str>,
) {
    let Some(v) = value else {
        return;
    };
    let val = Value::String(v.to_string());
    add_identifier(target, scheme, Some(&val));
}

pub fn normalize_openlibrary_key(value: Option<&Value>) -> Option<String> {
    let raw = first_identifier(value)?;
    let text = raw.trim();
    let tail = text.rsplit('/').next().unwrap_or(text);
    if tail.is_empty() {
        None
    } else {
        Some(tail.to_string())
    }
}

pub fn extract_isbn_from_list(values: Option<&Value>) -> BTreeMap<String, String> {
    let mut ids = BTreeMap::new();
    let Some(val) = values else {
        return ids;
    };
    let items: Vec<&Value> = match val {
        Value::Array(arr) => arr.iter().collect(),
        other => vec![other],
    };
    // A lista pode juntar várias edições: só vale um ISBN quando há um único de cada tamanho.
    let distinct = |scheme: &str, len: usize| -> Vec<String> {
        let mut found: Vec<String> = items
            .iter()
            .filter_map(|item| first_identifier(Some(item)))
            .map(|raw| normalize_identifier_value(scheme, &raw))
            .filter(|v| v.len() == len && (scheme != "ISBN13" || v.chars().all(|c| c.is_ascii_digit())))
            .collect();
        found.sort();
        found.dedup();
        found
    };
    let thirteen = distinct("ISBN13", 13);
    if let [only] = thirteen.as_slice() {
        ids.insert("ISBN13".to_string(), only.clone());
    } else if thirteen.is_empty() {
        if let [only] = distinct("ISBN10", 10).as_slice() {
            ids.insert("ISBN10".to_string(), only.clone());
        }
    }
    ids
}

pub fn openlibrary_cover_url(ids: &BTreeMap<String, String>) -> Option<String> {
    if let Some(isbn) = ids.get("ISBN13").or_else(|| ids.get("ISBN10")) {
        return Some(format!("https://covers.openlibrary.org/b/isbn/{isbn}-L.jpg"));
    }
    if let Some(olid) = ids.get("OLID") {
        return Some(format!("https://covers.openlibrary.org/b/olid/{olid}-L.jpg"));
    }
    if let Some(lt) = ids.get("LIBRARYTHING") {
        return Some(format!("https://covers.openlibrary.org/b/librarything/{lt}-L.jpg"));
    }
    None
}

pub fn parse_page_count(value: Option<&Value>) -> Option<i32> {
    let val = value?;
    match val {
        Value::Number(n) => {
            let pages = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64))?;
            if pages > 0 { Some(pages as i32) } else { None }
        }
        Value::String(s) => {
            let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
            let pages = digits.parse::<i32>().ok()?;
            if pages > 0 { Some(pages) } else { None }
        }
        Value::Object(map) => {
            for key in ["pages", "pageCount", "numberOfPages", "number_of_pages"] {
                if let Some(p) = parse_page_count(map.get(key)) {
                    return Some(p);
                }
            }
            None
        }
        Value::Array(arr) => {
            for entry in arr {
                if let Some(p) = parse_page_count(Some(entry)) {
                    return Some(p);
                }
            }
            None
        }
        _ => None,
    }
}

pub fn year_from_date(value: Option<&str>) -> Option<i32> {
    let val = value?;
    let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 {
        digits[..4].parse::<i32>().ok()
    } else {
        None
    }
}

pub fn coerce_float(value: Option<&Value>) -> Option<f64> {
    let val = value?;
    match val {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

pub fn coerce_int(value: Option<&Value>) -> Option<i64> {
    let val = value?;
    match val {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => {
            let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
            digits.parse::<i64>().ok()
        }
        _ => None,
    }
}

fn parse_series_position(value: Option<&Value>) -> Option<f64> {
    let val = value?;
    match val {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => float_re().find(s)?.as_str().parse::<f64>().ok(),
        _ => None,
    }
}

fn parse_series_entry(raw: &str) -> (Option<String>, Option<f64>) {
    let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return (None, None);
    }
    if let Some(caps) = series_pos_re().captures(&text) {
        let pos = caps.get(1).and_then(|m| m.as_str().parse::<f64>().ok());
        let name = series_pos_re()
            .replace(&text, "")
            .trim_matches([' ', '-', '–', ':', ';', ',', '#', '(', ')', '[', ']'])
            .to_string();
        return (if name.is_empty() { None } else { Some(name) }, pos);
    }
    if let Some(caps) = series_trailing_num_re().captures(&text) {
        let name = caps
            .name("name")
            .map(|m| m.as_str().trim_matches([' ', '-', '–', ':', ';', ',', '#', '(', ')', '[', ']']).to_string())
            .unwrap_or_default();
        let pos = caps.name("num").and_then(|m| m.as_str().parse::<f64>().ok());
        return (if name.is_empty() { None } else { Some(name) }, pos);
    }
    (Some(text), None)
}

pub fn infer_series_from_title(title: Option<&str>) -> (Option<String>, Option<f64>) {
    let Some(t) = title else {
        return (None, None);
    };
    let Some(caps) = series_in_parens_re().captures(t) else {
        return (None, None);
    };
    let name = caps
        .name("series")
        .map(|m| m.as_str().trim_matches([' ', '-', '–', ':', ';', ',', '#', '(', ')', '[', ']']).to_string())
        .unwrap_or_default();
    let pos = caps.name("num").and_then(|m| m.as_str().parse::<f64>().ok());
    (if name.is_empty() { None } else { Some(name) }, pos)
}

pub fn extract_series(value: Option<&Value>) -> (Option<String>, Option<f64>) {
    let Some(val) = value else {
        return (None, None);
    };
    match val {
        Value::String(s) => parse_series_entry(s),
        Value::Object(map) => {
            let name = map
                .get("name")
                .or_else(|| map.get("title"))
                .or_else(|| map.get("series"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let pos = parse_series_position(
                map.get("position")
                    .or_else(|| map.get("number"))
                    .or_else(|| map.get("sequence"))
                    .or_else(|| map.get("orderNumber"))
                    .or_else(|| map.get("bookDisplayNumber")),
            );
            if name.is_some() {
                return (name, pos);
            }
            if let Some(nested) = map
                .get("series")
                .or_else(|| map.get("seriesList"))
                .or_else(|| map.get("volumeSeries"))
            {
                return extract_series(Some(nested));
            }
            (None, pos)
        }
        Value::Array(arr) => {
            for entry in arr {
                let (n, p) = extract_series(Some(entry));
                if n.is_some() {
                    return (n, p);
                }
            }
            (None, None)
        }
        _ => (None, None),
    }
}

pub fn collect_identifiers_from_set(target: &mut BTreeMap<String, String>, id_set: Option<&Value>) {
    let Some(val) = id_set else {
        return;
    };
    let identifiers = if let Some(map) = val.as_object() {
        let inner = map.get("identifiers").or_else(|| map.get("identifierSet"));
        if let Some(inner_obj) = inner.and_then(|v| v.as_object()) {
            inner_obj.get("identifiers")
        } else {
            inner
        }
    } else {
        Some(val)
    };
    let Some(arr) = identifiers.and_then(|v| v.as_array()) else {
        return;
    };
    for ident in arr {
        let Some(obj) = ident.as_object() else {
            continue;
        };
        let scheme = obj
            .get("type")
            .or_else(|| obj.get("scheme"))
            .and_then(|v| v.as_str());
        let value = obj.get("value").or_else(|| obj.get("identifier"));
        add_identifier(target, scheme, value);
    }
}

fn extract_musicbrainz_id(val: Option<&Value>) -> Option<String> {
    let val = val?;
    match val {
        Value::Object(map) => {
            for (k, item) in map {
                let kl = k.to_lowercase();
                if kl == "mbid" || kl.contains("musicbrainz") {
                    if let Some(found) = first_identifier(Some(item)) {
                        return Some(found);
                    }
                }
                if item.is_object() || item.is_array() {
                    if let Some(found) = extract_musicbrainz_id(Some(item)) {
                        return Some(found);
                    }
                }
            }
            None
        }
        Value::Array(arr) => {
            for entry in arr {
                if let Some(found) = extract_musicbrainz_id(Some(entry)) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

pub fn extract_bookbrainz_author_ids(entity: &Value) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut author_ids = BTreeMap::new();
    let Some(credits) = entity
        .get("creatorCredits")
        .or_else(|| entity.get("authorCredits"))
        .and_then(|v| v.as_array())
    else {
        return author_ids;
    };

    for credit in credits {
        let Some(obj) = credit.as_object() else {
            continue;
        };
        let name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .or_else(|| {
                obj.get("alias")
                    .and_then(|a| a.get("name"))
                    .and_then(|v| v.as_str())
            });
        let Some(name) = name else {
            continue;
        };

        let mut ids = BTreeMap::new();
        collect_identifiers_from_set(&mut ids, obj.get("identifierSet"));
        for key in ["creator", "author", "entity", "artist"] {
            collect_identifiers_from_set(&mut ids, obj.get(key));
        }
        if let Some(mbid) = extract_musicbrainz_id(Some(credit)) {
            add_identifier_str(&mut ids, Some("MBID"), Some(&mbid));
        }
        if let Some(mbid) = ids.get("MBID").cloned() {
            let mut filtered = BTreeMap::new();
            filtered.insert("MBID".to_string(), mbid);
            author_ids.insert(name.to_string(), filtered);
        }
    }

    author_ids
}
