use std::collections::{BTreeMap, HashSet};
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use lopdf::content::Content;
use lopdf::{Document, Encoding, Object, ObjectId};
use quick_xml::events::Event;
use mai_core::csl::guess_pdf_type;
use mai_core::domain::ExtractedMetadata;
use mai_core::ids::{find_arxiv, find_doi, ARXIV_PREFIX, DOI_PREFIX};
use mai_core::ports::PortError;
use regex::Regex;

use crate::ocr::{ocr_pdf_pages, run_pdftotext};
use crate::ExtractConfig;

fn isbn_token_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\bisbn(?:-1[03])?\s*[:：]?\s*([0-9Xx][0-9Xx \t-]{8,20}[0-9Xx])").unwrap()
    })
}

fn isbn13_bare_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b97[89][0-9 \t-]{10,17}[0-9]\b").unwrap())
}

fn bad_title_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\.(qxd|docx?|indd|pptx?|xlsx?|ps)$").unwrap())
}

fn edition_line_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(ed[ií][cç][aã]o|edition|ed\.)\b").unwrap())
}

fn uuid_prefix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^[0-9a-f]{32}_(.+)$").unwrap())
}

fn multi_space_sep_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s{2,}|\t+").unwrap())
}

#[derive(Default)]
struct PdfInfo {
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    keywords: Option<String>,
    creation_date: Option<String>,
}

pub fn extract_pdf_meta(path: &Path, config: &ExtractConfig) -> Result<ExtractedMetadata, PortError> {
    extract_pdf_meta_pinned(path, config, None)
}

/// C4: `source` is the pinned descriptor behind `path`, handed TYPED to the helpers that read the
/// source (`pdftotext`, `pdftoppm`); if it cannot be handed over the extraction fails closed with
/// `PortError::SourcePinUnavailable`.
pub fn extract_pdf_meta_pinned(
    path: &Path,
    config: &ExtractConfig,
    source: Option<BorrowedFd<'_>>,
) -> Result<ExtractedMetadata, PortError> {
    extract_pdf_meta_typed(path, config, source).map(|(meta, _)| meta)
}

/// LA-3: os metadados e o palpite de tipo CSL (`mai_core::csl::guess_pdf_type`) do texto já lido.
pub fn extract_pdf_meta_typed(
    path: &Path,
    config: &ExtractConfig,
    source: Option<BorrowedFd<'_>>,
) -> Result<(ExtractedMetadata, Option<&'static str>), PortError> {
    let doc = Document::load(path)
        .map_err(|e| PortError::InvalidInput(format!("PDF inválido {}: {e}", path.display())))?;

    let info = read_pdf_info(&doc);
    let page_map = doc.get_pages();
    let total_pages = page_map.len();
    let pages = if total_pages > 0 {
        Some(total_pages as i32)
    } else {
        None
    };

    let mut page_texts: Vec<String> = Vec::new();
    let max_preview_pages = total_pages.min(3);
    for (&page_num, &page_id) in page_map.iter().take(max_preview_pages) {
        let _ = page_num;
        let txt = extract_page_text_with_lines(&doc, page_id);
        page_texts.push(txt);
    }

    // Fallback to pdftotext if pure-Rust extraction yielded no text on the first pages
    if config.pdftotext_enabled && page_texts.iter().all(|t| t.trim().is_empty()) && total_pages > 0 {
        if let Some(txt) = run_pdftotext(
            path,
            max_preview_pages,
            Duration::from_secs_f64(config.pdftotext_timeout_seconds.max(1.0)),
            source,
        )
        .map_err(|_| PortError::SourcePinUnavailable)?
        {
            if !txt.trim().is_empty() {
                page_texts = txt
                    .split('\x0c')
                    .take(max_preview_pages)
                    .map(|s| s.to_string())
                    .collect();
            }
        }
    }

    let first_page_text = page_texts.first().map(|s| s.as_str()).unwrap_or("");
    let (inferred_title, inferred_authors) = infer_pdf_title_and_authors(first_page_text);
    let mut identifiers = extract_isbn_tokens_from_pdf(path, &info, &page_texts, config, source)?;
    // M5: um DOI (XMP, depois Info, depois páginas 1 e 2) e o carimbo do arXiv.
    let first_pages = page_texts.iter().take(2);
    let doi = xmp_packet(&doc)
        .and_then(|xmp| doi_from_xmp(&xmp))
        .or_else(|| doi_from_info(&doc))
        .or_else(|| first_pages.clone().find_map(|text| find_doi(text)));
    identifiers.extend(doi.map(|doi| format!("{DOI_PREFIX}{doi}")));
    identifiers.extend(first_pages.clone().find_map(|text| find_arxiv(text)).map(|id| format!("{ARXIV_PREFIX}{id}")));

    let resolved_title = choose_pdf_title(info.title.as_deref(), inferred_title.as_deref(), path);
    let resolved_authors = choose_pdf_authors(info.author.as_deref(), inferred_authors);
    let year = info.creation_date.as_deref().and_then(year_from_date);
    let texts: Vec<&str> = page_texts.iter().map(String::as_str).collect();
    let guessed = guess_pdf_type(pages, &identifiers, &texts);

    let meta = ExtractedMetadata {
        title: resolved_title,
        authors: resolved_authors,
        identifiers,
        language: None,
        year,
        pages,
        format: Some("PDF".to_string()),
        // A lopdf 0.42 decifra sozinha o PDF de senha vazia e tira `Encrypt` do trailer:
        // `was_encrypted` guarda que o arquivo veio protegido.
        drm: doc.is_encrypted() || doc.was_encrypted(),
    };
    Ok((meta, guessed))
}

fn obj_as_f64(obj: &Object) -> Option<f64> {
    match *obj {
        Object::Integer(i) => Some(i as f64),
        Object::Real(f) => Some(f as f64),
        _ => None,
    }
}

fn collect_pdf_text(text: &mut String, encoding: Option<&Encoding<'_>>, operands: &[Object]) {
    for operand in operands {
        match *operand {
            Object::String(ref bytes, _) => {
                if let Some(enc) = encoding {
                    if let Ok(decoded) = Document::decode_text(enc, bytes) {
                        text.push_str(&decoded);
                        continue;
                    }
                }
                for &b in bytes {
                    text.push(b as char);
                }
            }
            Object::Array(ref arr) => {
                collect_pdf_text(text, encoding, arr);
            }
            Object::Integer(i) => {
                if i < -100 && !text.ends_with([' ', '\n']) {
                    text.push(' ');
                }
            }
            Object::Real(f) if f < -100.0 && !text.ends_with([' ', '\n']) => {
                text.push(' ');
            }
            _ => {}
        }
    }
}

fn extract_page_text_with_lines(doc: &Document, page_id: ObjectId) -> String {
    let Ok(fonts) = doc.get_page_fonts(page_id) else {
        return String::new();
    };
    let mut encodings: BTreeMap<Vec<u8>, Encoding<'_>> = BTreeMap::new();
    for (name, font) in fonts {
        if let Ok(enc) = font.get_font_encoding(doc) {
            encodings.insert(name, enc);
        }
    }
    let Ok(content_data) = doc.get_page_content(page_id) else {
        return String::new();
    };
    let Ok(content) = Content::decode(&content_data) else {
        return String::new();
    };

    let mut text = String::new();
    let mut current_encoding: Option<&Encoding<'_>> = None;
    let mut text_x = 0.0_f64;
    let mut text_y = 0.0_f64;
    let mut prev_y: Option<f64> = None;
    let mut leading = 0.0_f64;

    for op in &content.operations {
        match op.operator.as_str() {
            "BT" => {
                text_x = 0.0;
                text_y = 0.0;
                prev_y = None;
            }
            "ET" => {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
            }
            "Tf" => {
                if let Some(Ok(name)) = op.operands.first().map(Object::as_name) {
                    current_encoding = encodings.get(name);
                }
            }
            "TL" => {
                if let Some(v) = op.operands.first().and_then(obj_as_f64) {
                    leading = v;
                }
            }
            "Tm" => {
                if op.operands.len() >= 6 {
                    if let (Some(e), Some(f)) = (
                        obj_as_f64(&op.operands[4]),
                        obj_as_f64(&op.operands[5]),
                    ) {
                        text_x = e;
                        text_y = f;
                    }
                }
            }
            "Td" => {
                if op.operands.len() >= 2 {
                    if let (Some(tx), Some(ty)) = (
                        obj_as_f64(&op.operands[0]),
                        obj_as_f64(&op.operands[1]),
                    ) {
                        text_x += tx;
                        text_y += ty;
                    }
                }
            }
            "TD" => {
                if op.operands.len() >= 2 {
                    if let (Some(tx), Some(ty)) = (
                        obj_as_f64(&op.operands[0]),
                        obj_as_f64(&op.operands[1]),
                    ) {
                        leading = -ty;
                        text_x += tx;
                        text_y += ty;
                    }
                }
            }
            "T*" => {
                text_y -= leading;
            }
            "Tj" | "TJ" => {
                if let Some(py) = prev_y {
                    if (text_y - py).abs() > 1.0 && !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                }
                let before_len = text.len();
                collect_pdf_text(&mut text, current_encoding, &op.operands);
                if text.len() > before_len {
                    prev_y = Some(text_y);
                }
            }
            "'" => {
                text_y -= leading;
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                let before_len = text.len();
                collect_pdf_text(&mut text, current_encoding, &op.operands);
                if text.len() > before_len {
                    prev_y = Some(text_y);
                }
            }
            "\"" => {
                text_y -= leading;
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                if op.operands.len() >= 3 {
                    let before_len = text.len();
                    collect_pdf_text(&mut text, current_encoding, &op.operands[2..3]);
                    if text.len() > before_len {
                        prev_y = Some(text_y);
                    }
                }
            }
            _ => {}
        }
    }
    let _ = text_x;
    text
}

fn read_pdf_info(doc: &Document) -> PdfInfo {
    let mut info = PdfInfo::default();
    let Ok(info_ref) = doc.trailer.get(b"Info") else {
        return info;
    };
    let dict = match info_ref {
        Object::Reference(id) => doc.get_dictionary(*id).ok(),
        Object::Dictionary(d) => Some(d),
        _ => None,
    };
    let Some(dict) = dict else {
        return info;
    };

    info.title = get_dict_string(dict, b"Title");
    info.author = get_dict_string(dict, b"Author");
    info.subject = get_dict_string(dict, b"Subject");
    info.keywords = get_dict_string(dict, b"Keywords");
    info.creation_date = get_dict_string(dict, b"CreationDate");
    info
}

/// XMP é lido até 1 MiB já descomprimido. A biblioteca não tem teto na descompressão, então o
/// teto vem da entrada: só um `FlateDecode` sem parâmetros e com no máximo 8 KiB, o que limita a
/// saída a cerca de 8 MiB; outro filtro ou cadeia de filtros fica sem leitura.
const MAX_XMP_BYTES: usize = 1024 * 1024;
const MAX_XMP_COMPRESSED_BYTES: usize = 8 * 1024;
const MAX_INFO_TEXT_BYTES: usize = 4 * 1024;

fn xmp_packet(doc: &Document) -> Option<String> {
    let reference = doc.catalog().ok()?.get(b"Metadata").ok()?.as_reference().ok()?;
    let stream = doc.get_object(reference).ok()?.as_stream().ok()?;
    let bytes = if stream.dict.get(b"Filter").is_err() {
        (stream.content.len() <= MAX_XMP_BYTES).then(|| stream.content.clone())?
    } else {
        let flate_only = stream.filters().ok().is_some_and(|filters| filters == [b"FlateDecode".as_slice()]);
        if !flate_only || stream.dict.get(b"DecodeParms").is_ok() || stream.content.len() > MAX_XMP_COMPRESSED_BYTES {
            return None;
        }
        stream.decompressed_content().ok()?
    };
    (bytes.len() <= MAX_XMP_BYTES).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

fn is_doi_property(name: &[u8]) -> bool {
    [b"prism:doi".as_slice(), b"dc:identifier", b"pdfx:doi", b"crossmark:doi"]
        .iter()
        .any(|property| name.eq_ignore_ascii_case(property))
}

/// O primeiro DOI em `prism:doi`, `dc:identifier`, `pdfx:doi` ou `crossmark:DOI`, como elemento
/// (inclusive dentro de listas RDF) ou como atributo.
pub fn doi_from_xmp(xml: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut inside: Option<Vec<u8>> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                for attribute in element.attributes().flatten() {
                    if is_doi_property(attribute.key.as_ref()) {
                        if let Some(doi) = find_doi(&String::from_utf8_lossy(&attribute.value)) {
                            return Some(doi);
                        }
                    }
                }
                if inside.is_none() && is_doi_property(element.name().as_ref()) {
                    inside = Some(element.name().as_ref().to_vec());
                }
            }
            Ok(Event::Text(text)) if inside.is_some() => {
                if let Some(doi) = find_doi(&String::from_utf8_lossy(&text)) {
                    return Some(doi);
                }
            }
            Ok(Event::End(element)) if inside.as_deref() == Some(element.name().as_ref()) => inside = None,
            Ok(Event::Eof) | Err(_) => return None,
            _ => {}
        }
    }
}

fn doi_from_info(doc: &Document) -> Option<String> {
    let info = match doc.trailer.get(b"Info").ok()? {
        Object::Reference(id) => doc.get_dictionary(*id).ok()?,
        Object::Dictionary(dict) => dict,
        _ => return None,
    };
    let mut entries: Vec<(&Vec<u8>, &Object)> = info.iter().collect();
    // Uma chave `doi` própria vale mais que um DOI citado no assunto.
    entries.sort_by_key(|(key, _)| !key.eq_ignore_ascii_case(b"doi"));
    entries.into_iter().find_map(|(_, value)| match value {
        Object::String(bytes, _) => find_doi(&decode_pdf_bytes(&bytes[..bytes.len().min(MAX_INFO_TEXT_BYTES)])),
        _ => None,
    })
}

fn get_dict_string(dict: &lopdf::Dictionary, key: &[u8]) -> Option<String> {
    let Ok(obj) = dict.get(key) else {
        return None;
    };
    let bytes = match obj {
        Object::String(b, _) => b.as_slice(),
        _ => return None,
    };
    Some(decode_pdf_bytes(bytes))
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let u16s: Vec<u16> = chunks.iter().map(|c| u16::from_be_bytes(*c)).collect();
        return String::from_utf16_lossy(&u16s);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let u16s: Vec<u16> = chunks.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&u16s);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

fn year_from_date(value: &str) -> Option<i32> {
    let digits: String = value.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 {
        digits[..4].parse::<i32>().ok()
    } else {
        None
    }
}

pub fn choose_pdf_title(
    title: Option<&str>,
    inferred_title: Option<&str>,
    path: &Path,
) -> Option<String> {
    let candidate = title.unwrap_or("").trim();
    if !candidate.is_empty() && !is_suspicious_pdf_title(candidate) {
        return Some(candidate.to_string());
    }
    if let Some(inf) = inferred_title.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(inf.to_string());
    }
    let fallback = filename_hint(path);
    if !fallback.is_empty() {
        Some(fallback)
    } else if !candidate.is_empty() {
        Some(candidate.to_string())
    } else {
        None
    }
}

pub fn choose_pdf_authors(author: Option<&str>, inferred_authors: Vec<String>) -> Vec<String> {
    let candidate = author.unwrap_or("").trim();
    if !candidate.is_empty() && !is_suspicious_pdf_author(candidate) {
        return vec![candidate.to_string()];
    }
    if !inferred_authors.is_empty() {
        return inferred_authors;
    }
    if !candidate.is_empty() {
        vec![candidate.to_string()]
    } else {
        Vec::new()
    }
}

fn is_suspicious_pdf_title(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() || bad_title_suffix_re().is_match(v) {
        return true;
    }
    v.contains('_') && !v.contains(' ')
}

fn is_suspicious_pdf_author(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() {
        return true;
    }
    if !v.contains(' ') && v.chars().count() <= 3 {
        return true;
    }
    v.chars().all(|c| !c.is_uppercase()) && v.chars().count() <= 6
}

fn filename_hint(path: &Path) -> String {
    let mut stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    if let Some(caps) = uuid_prefix_re().captures(&stem) {
        if let Some(m) = caps.get(1) {
            stem = m.as_str().to_string();
        }
    }
    stem = stem.replace(['_', '-'], " ");
    stem.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn infer_pdf_title_and_authors(text: &str) -> (Option<String>, Vec<String>) {
    let raw_lines: Vec<String> = text
        .lines()
        .map(|l| l.replace('\u{00a0}', " ").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if raw_lines.is_empty() {
        return (None, Vec::new());
    }

    let author_line = find_pdf_author_line(&raw_lines);
    let authors = author_line
        .as_deref()
        .map(parse_pdf_authors)
        .unwrap_or_default();

    let mut title_lines = Vec::new();
    for line in raw_lines.iter().take(10) {
        let normalized_line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if author_line.as_deref() == Some(line.as_str()) {
            break;
        }
        if edition_line_re().is_match(&normalized_line) {
            continue;
        }
        if isbn_token_re().is_match(&normalized_line) || isbn13_bare_re().is_match(&normalized_line)
        {
            continue;
        }
        title_lines.push(normalized_line);
        if title_lines.len() >= 3 {
            break;
        }
    }

    (join_title_lines(&title_lines), authors)
}

fn find_pdf_author_line(lines: &[String]) -> Option<String> {
    for line in lines.iter().take(20) {
        let parts: Vec<&str> = multi_space_sep_re()
            .split(line)
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 2 && parts.iter().all(|p| p.chars().any(|c| c.is_alphabetic())) {
            return Some(line.clone());
        }
    }
    None
}

fn parse_pdf_authors(line: &str) -> Vec<String> {
    let parts = multi_space_sep_re()
        .split(line)
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let mut cleaned = Vec::new();
    for part in parts {
        let collapsed = part.split_whitespace().collect::<Vec<_>>().join(" ");
        let trimmed = collapsed.trim_matches([' ', ',', ';']).to_string();
        if trimmed.chars().count() < 3 {
            continue;
        }
        cleaned.push(trimmed);
    }
    dedupe_preserve_order(cleaned)
}

fn join_title_lines(lines: &[String]) -> Option<String> {
    let parts: Vec<&str> = lines
        .iter()
        .map(|l| l.trim_matches([' ', '-', '–', '—']))
        .filter(|l| !l.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let joined = if parts.len() == 1 {
        parts[0].to_string()
    } else {
        format!("{}: {}", parts[0], parts[1..].join(" "))
    };
    Some(joined.chars().take(180).collect())
}

fn extract_isbn_tokens_from_pdf(
    path: &Path,
    info: &PdfInfo,
    page_texts: &[String],
    config: &ExtractConfig,
    source: Option<BorrowedFd<'_>>,
) -> Result<Vec<String>, PortError> {
    let mut tokens = Vec::new();
    for val in [&info.subject, &info.keywords, &info.title].into_iter().flatten() {
        if !val.trim().is_empty() {
            tokens.extend(extract_isbn_tokens(val));
        }
    }
    if !tokens.is_empty() {
        return Ok(dedupe_preserve_order(tokens));
    }

    let mut text_chars = 0usize;
    for text in page_texts {
        if text.is_empty() {
            continue;
        }
        text_chars += text.chars().filter(|c| c.is_alphanumeric()).count();
        tokens.extend(extract_isbn_tokens(text));
        if !tokens.is_empty() {
            return Ok(dedupe_preserve_order(tokens));
        }
    }

    if !config.pdf_ocr_enabled || text_chars >= config.pdf_ocr_trigger_text_chars {
        return Ok(Vec::new());
    }

    let ocr_texts = ocr_pdf_pages(
        path,
        config.pdf_ocr_max_pages,
        config.pdf_ocr_dpi,
        &config.pdf_ocr_lang,
        Duration::from_secs_f64(config.pdf_ocr_timeout_seconds.max(1.0)),
        source,
    )
    .map_err(|_| PortError::SourcePinUnavailable)?;
    for text in ocr_texts {
        tokens.extend(extract_isbn_tokens(&text));
        if !tokens.is_empty() {
            return Ok(dedupe_preserve_order(tokens));
        }
    }

    Ok(Vec::new())
}

pub fn extract_isbn_tokens(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for caps in isbn_token_re().captures_iter(text) {
        if let Some(m) = caps.get(1) {
            let tok = m.as_str().trim();
            if is_isbn_like(tok) {
                results.push(tok.to_string());
            }
        }
    }
    for m in isbn13_bare_re().find_iter(text) {
        let tok = m.as_str().trim();
        if is_isbn_like(tok) {
            results.push(tok.to_string());
        }
    }
    dedupe_preserve_order(results)
}

fn is_isbn_like(token: &str) -> bool {
    let count = token
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X' || *c == 'x')
        .count();
    count == 10 || count == 13
}

fn dedupe_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extract(bytes: &[u8]) -> Result<ExtractedMetadata, PortError> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("livro.pdf");
        std::fs::write(&path, bytes).unwrap();
        let config = ExtractConfig { pdftotext_enabled: false, ..ExtractConfig::default() };
        extract_pdf_meta(&path, &config)
    }

    /// PDF com restrições de uso e senha de abertura vazia: a biblioteca o decifra sozinha ao
    /// carregar, mas o arquivo continua protegido e a ficha precisa dizer isso.
    #[test]
    fn a_pdf_encrypted_with_an_empty_user_password_is_still_flagged_as_protected() {
        let meta = extract(include_bytes!("testdata/cifrado-sem-senha.pdf")).unwrap();
        assert!(meta.drm);
        assert_eq!(meta.pages, Some(1));
    }

    /// PDF que só abre com senha: nada é lido, e ele entra marcado como protegido ou é recusado.
    #[test]
    fn a_pdf_that_needs_a_password_is_flagged_or_refused() {
        match extract(include_bytes!("testdata/cifrado-com-senha.pdf")) {
            Ok(meta) => assert!(meta.drm),
            Err(error) => assert!(matches!(error, PortError::InvalidInput(_)), "{error:?}"),
        }
    }

    /// PDF de uma página com o texto dado, o Info e, se houver, o XMP (comprimido ou não).
    fn article(lines: &[&str], info_subject: Option<&str>, xmp: Option<(&str, bool)>) -> Vec<u8> {
        use lopdf::content::Operation;
        use lopdf::{dictionary, Stream};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" });
        let mut operations = vec![
            Operation::new("BT", vec![]),
            Operation::new("Tf", vec!["F1".into(), 12.into()]),
        ];
        for line in lines {
            operations.push(Operation::new("Td", vec![0.into(), (-14).into()]));
            operations.push(Operation::new("Tj", vec![Object::string_literal(*line)]));
        }
        operations.push(Operation::new("ET", vec![]));
        let content = doc.add_object(Stream::new(dictionary! {}, Content { operations }.encode().unwrap()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }));
        let mut catalog = dictionary! { "Type" => "Catalog", "Pages" => pages_id };
        if let Some((packet, compress)) = xmp {
            let mut stream = Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, packet.as_bytes().to_vec());
            if compress {
                stream.compress().unwrap();
                assert!(stream.dict.get(b"Filter").is_ok(), "o pacote precisa sair comprimido");
            }
            catalog.set("Metadata", doc.add_object(stream));
        }
        let catalog = doc.add_object(catalog);
        doc.trailer.set("Root", catalog);
        if let Some(subject) = info_subject {
            let info = doc.add_object(dictionary! { "Subject" => Object::string_literal(subject) });
            doc.trailer.set("Info", info);
        }
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    fn ids_of(bytes: &[u8]) -> Vec<String> {
        extract(bytes).unwrap().identifiers
    }

    #[test]
    fn t1_doi_and_arxiv_come_from_xmp_info_and_the_first_pages_and_the_isbn_stays() {
        let page = ["ISBN 978-0-306-40615-7", "https://doi.org/10.1000/Page.One.", "10.1000/second", "arXiv:2101.00001v2 [cs.LG]"];
        assert_eq!(
            ids_of(&article(&page, None, None)),
            ["978-0-306-40615-7", "doi:10.1000/page.one", "arxiv:2101.00001"]
        );
        assert_eq!(ids_of(&article(&page[1..2], Some("doi:10.2000/info"), None)), ["doi:10.2000/info"]);

        let xmp = "<x:xmpmeta><rdf:Description xmlns:prism='p'><dc:identifier>urn:uuid:1</dc:identifier>\
                   <prism:doi>10.3000/XMP</prism:doi></rdf:Description></x:xmpmeta>";
        for compress in [false, true] {
            let padded = format!("{xmp}{}", " ".repeat(2000));
            assert_eq!(
                ids_of(&article(&page[1..2], Some("10.2000/info"), Some((&padded, compress)))),
                ["doi:10.3000/xmp"],
                "comprimido: {compress}"
            );
        }
        // Acima de 1 MiB já descomprimido o XMP não é lido.
        let huge = format!("{xmp}{}", " ".repeat(2 * 1024 * 1024));
        assert_eq!(ids_of(&article(&[], None, Some((&huge, true)))), Vec::<String>::new());
    }
}
