use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use mai_core::domain::ExtractedMetadata;
use mai_core::ids::{normalize_arxiv, normalize_doi, ARXIV_PREFIX, DOI_PREFIX};
use mai_core::ports::PortError;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesRef, Event};
use quick_xml::{Reader, XmlVersion};
use zip::ZipArchive;

pub const MAX_EPUB_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_EPUB_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

struct DecompressBudget {
    remaining: u64,
}

impl DecompressBudget {
    fn new(total_limit: u64) -> Self {
        Self {
            remaining: total_limit,
        }
    }

    fn read_entry(
        &mut self,
        archive: &mut ZipArchive<File>,
        name: &str,
    ) -> Result<Vec<u8>, PortError> {
        let entry = archive
            .by_name(name)
            .map_err(|e| PortError::InvalidInput(format!("missing zip entry '{name}': {e}")))?;

        let declared_size = entry.size();
        let entry_cap = MAX_EPUB_ENTRY_BYTES.min(self.remaining);
        if declared_size > MAX_EPUB_ENTRY_BYTES {
            return Err(PortError::InvalidInput(format!(
                "entrada EPUB '{name}' excede limite de descompressão ({declared_size} > {MAX_EPUB_ENTRY_BYTES} bytes)"
            )));
        }
        if declared_size > self.remaining {
            return Err(PortError::InvalidInput(format!(
                "orçamento total de descompressão EPUB excedido em '{name}' ({declared_size} > {} bytes restantes)",
                self.remaining
            )));
        }

        let mut bytes = Vec::with_capacity((declared_size as usize).min(1024 * 1024));
        let mut limited = entry.take(entry_cap + 1);
        limited
            .read_to_end(&mut bytes)
            .map_err(|e| PortError::Io(format!("failed to read zip entry '{name}': {e}")))?;

        if (bytes.len() as u64) > entry_cap {
            return Err(PortError::InvalidInput(format!(
                "entrada EPUB '{name}' excede limite real de descompressão ({} > {entry_cap} bytes)",
                bytes.len()
            )));
        }

        self.remaining -= bytes.len() as u64;
        Ok(bytes)
    }
}

pub fn extract_epub_meta(path: &Path, chars_per_page: usize) -> Result<ExtractedMetadata, PortError> {
    let file = File::open(path)
        .map_err(|e| PortError::Io(format!("failed to open EPUB {}: {e}", path.display())))?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| PortError::InvalidInput(format!("invalid EPUB zip {}: {e}", path.display())))?;

    let mut budget = DecompressBudget::new(MAX_EPUB_TOTAL_BYTES);
    let drm = detect_drm(&mut archive, &mut budget)?;
    let opf_path = find_opf_path(&mut archive, &mut budget)?;

    let opf_bytes = budget.read_entry(&mut archive, &opf_path)?;
    let opf_str = String::from_utf8_lossy(&opf_bytes);
    let parsed = parse_opf(&opf_str)?;

    let opf_dir = opf_path
        .rsplit_once('/')
        .map(|(dir, _)| dir)
        .unwrap_or("");

    let mut total_alnum = 0usize;
    if chars_per_page > 0 {
        let doc_hrefs = resolve_document_hrefs(&parsed);
        let mut visited = HashSet::new();
        for href in doc_hrefs {
            let resolved = resolve_relative_zip_path(opf_dir, &href);
            if !visited.insert(resolved.clone()) {
                continue;
            }
            if archive_contains(&mut archive, &resolved) {
                let bytes = budget.read_entry(&mut archive, &resolved)?;
                let text = String::from_utf8_lossy(&bytes);
                total_alnum += count_html_alnum(&text);
            }
        }
    }

    let pages = estimate_pages(total_alnum, chars_per_page);

    Ok(ExtractedMetadata {
        title: parsed.title,
        authors: parsed.authors,
        identifiers: with_doi_and_arxiv(parsed.identifiers),
        language: parsed.language,
        year: None,
        pages,
        format: Some("EPUB".to_string()),
        drm,
    })
}

/// M5: um `dc:identifier` que seja DOI ou arXiv ganha também a forma canônica.
fn with_doi_and_arxiv(mut identifiers: Vec<String>) -> Vec<String> {
    let doi = identifiers.iter().find_map(|raw| normalize_doi(raw));
    let arxiv = identifiers
        .iter()
        .find_map(|raw| raw.trim().to_ascii_lowercase().strip_prefix(ARXIV_PREFIX).and_then(normalize_arxiv));
    let canonical = [doi.map(|d| format!("{DOI_PREFIX}{d}")), arxiv.map(|a| format!("{ARXIV_PREFIX}{a}"))];
    for value in canonical.into_iter().flatten() {
        identifiers.retain(|raw| raw.trim() != value);
        identifiers.push(value);
    }
    identifiers
}

fn archive_contains(archive: &mut ZipArchive<File>, name: &str) -> bool {
    archive.by_name(name).is_ok()
}

fn detect_drm(archive: &mut ZipArchive<File>, budget: &mut DecompressBudget) -> Result<bool, PortError> {
    let mut enc_name = None;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            // a name that cannot be decoded is never the encryption manifest
            let Ok(name) = entry.name() else { continue };
            if name.eq_ignore_ascii_case("META-INF/encryption.xml") {
                enc_name = Some(name.to_string());
                break;
            }
        }
    }
    let Some(name) = enc_name else {
        return Ok(false);
    };
    let bytes = budget.read_entry(archive, &name)?;
    let xml = String::from_utf8_lossy(&bytes);
    Ok(xml.contains("EncryptedData") || xml.contains("EncryptionMethod"))
}

fn find_opf_path(archive: &mut ZipArchive<File>, budget: &mut DecompressBudget) -> Result<String, PortError> {
    if archive_contains(archive, "META-INF/container.xml") {
        let container_bytes = budget.read_entry(archive, "META-INF/container.xml")?;
        let xml = String::from_utf8_lossy(&container_bytes);
        let mut reader = Reader::from_str(&xml);
        reader.config_mut().trim_text(true);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Empty(e)) | Ok(Event::Start(e)) => {
                    let local = e.local_name();
                    if local.as_ref() == b"rootfile" {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"full-path" {
                                if let Ok(val) = attribute_value(&attr) {
                                    let s = val.trim().to_string();
                                    if !s.is_empty() {
                                        return Ok(s);
                                    }
                                }
                            }
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            let Ok(name) = entry.name() else { continue };
            if name.to_ascii_lowercase().ends_with(".opf") {
                return Ok(name.to_string());
            }
        }
    }

    Err(PortError::InvalidInput(
        "EPUB sem container.xml ou arquivo .opf".to_string(),
    ))
}

#[derive(Default)]
struct OpfData {
    title: Option<String>,
    authors: Vec<String>,
    identifiers: Vec<String>,
    language: Option<String>,
    manifest: HashMap<String, (String, String)>,
    spine_ids: Vec<String>,
}

fn parse_opf(xml: &str) -> Result<OpfData, PortError> {
    let mut data = OpfData::default();
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    reader.config_mut().allow_dangling_amp = true;

    let mut buf = Vec::new();
    let mut current_tag: Option<String> = None;
    let mut current_text = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if matches!(
                    local.as_str(),
                    "title" | "creator" | "identifier" | "language"
                ) {
                    current_tag = Some(local);
                    current_text.clear();
                } else if local == "item" {
                    record_manifest_item(&e, &mut data);
                } else if local == "itemref" {
                    record_spine_item(&e, &mut data);
                }
            }
            Ok(Event::Empty(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if local == "item" {
                    record_manifest_item(&e, &mut data);
                } else if local == "itemref" {
                    record_spine_item(&e, &mut data);
                }
            }
            Ok(Event::Text(e)) => {
                if current_tag.is_some() {
                    if let Ok(t) = e.decode() {
                        current_text.push_str(&t);
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if current_tag.is_some() {
                    match resolve_reference(&e) {
                        Some(text) => current_text.push_str(&text),
                        // unknown entity: kept as written, nothing is lost
                        None => {
                            if let Ok(name) = e.decode() {
                                current_text.push_str(&format!("&{name};"));
                            }
                        }
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if current_tag.is_some() {
                    current_text.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(e)) => {
                let local = String::from_utf8_lossy(e.local_name().as_ref()).to_lowercase();
                if current_tag.as_deref() == Some(local.as_str()) {
                    if !current_text.trim().is_empty() {
                        let val = current_text.clone();
                        match local.as_str() {
                            "title" => {
                                if data.title.is_none() {
                                    data.title = Some(val.trim().to_string());
                                }
                            }
                            "creator" => data.authors.push(val.trim().to_string()),
                            "identifier" => data.identifiers.push(val),
                            "language" if data.language.is_none() => {
                                data.language = Some(val.trim().to_string());
                            }
                            _ => {}
                        }
                    }
                    current_tag = None;
                    current_text.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(PortError::InvalidInput(format!("OPF XML inválido: {e}")));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(data)
}

fn attribute_value<'a>(attr: &Attribute<'a>) -> quick_xml::Result<Cow<'a, str>> {
    attr.normalized_value(XmlVersion::Implicit1_0)
}

/// The text an XML reference stands for: numeric, the five predefined ones, and `&nbsp;` (not
/// XML, but common in XHTML) as a plain space.
fn resolve_reference(reference: &BytesRef<'_>) -> Option<String> {
    if let Ok(Some(ch)) = reference.resolve_char_ref() {
        return Some(ch.to_string());
    }
    let name = reference.decode().ok()?;
    if name == "nbsp" {
        return Some(" ".to_string());
    }
    resolve_predefined_entity(&name).map(str::to_string)
}

fn record_manifest_item(e: &quick_xml::events::BytesStart<'_>, data: &mut OpfData) {
    let mut id = None;
    let mut href = None;
    let mut media_type = String::new();
    for attr in e.attributes().flatten() {
        let k = attr.key.as_ref();
        if let Ok(v) = attribute_value(&attr) {
            match k {
                b"id" => id = Some(v.to_string()),
                b"href" => href = Some(v.to_string()),
                b"media-type" => media_type = v.to_lowercase(),
                _ => {}
            }
        }
    }
    if let (Some(id), Some(href)) = (id, href) {
        data.manifest.insert(id, (href, media_type));
    }
}

fn record_spine_item(e: &quick_xml::events::BytesStart<'_>, data: &mut OpfData) {
    for attr in e.attributes().flatten() {
        if attr.key.as_ref() == b"idref" {
            if let Ok(v) = attribute_value(&attr) {
                data.spine_ids.push(v.to_string());
            }
        }
    }
}

fn resolve_document_hrefs(data: &OpfData) -> Vec<String> {
    let mut hrefs = Vec::new();
    for idref in &data.spine_ids {
        if let Some((href, mt)) = data.manifest.get(idref) {
            if mt.contains("html") || mt.contains("xml") || href.ends_with(".xhtml") || href.ends_with(".html") {
                hrefs.push(href.clone());
            }
        }
    }
    if hrefs.is_empty() {
        for (href, mt) in data.manifest.values() {
            if mt == "application/xhtml+xml" || mt == "text/html" {
                hrefs.push(href.clone());
            }
        }
    }
    hrefs
}

fn resolve_relative_zip_path(base_dir: &str, href: &str) -> String {
    let clean_href = href.split('#').next().unwrap_or(href);
    if base_dir.is_empty() {
        clean_href.trim_start_matches('/').to_string()
    } else {
        format!("{base_dir}/{}", clean_href.trim_start_matches('/'))
    }
}

fn count_html_alnum(html: &str) -> usize {
    let mut reader = Reader::from_str(html);
    reader.config_mut().trim_text(false);
    reader.config_mut().allow_dangling_amp = true;
    let mut buf = Vec::new();
    let mut count = 0usize;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Text(e)) => {
                if let Ok(t) = e.decode() {
                    count += t.chars().filter(|c| c.is_alphanumeric()).count();
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(t) = resolve_reference(&e) {
                    count += t.chars().filter(|c| c.is_alphanumeric()).count();
                }
            }
            Ok(Event::CData(e)) => {
                let t = String::from_utf8_lossy(e.as_ref());
                count += t.chars().filter(|c| c.is_alphanumeric()).count();
            }
            Ok(Event::Eof) => break,
            Err(_) => {
                let mut in_tag = false;
                let mut fallback = 0usize;
                for ch in html.chars() {
                    if ch == '<' {
                        in_tag = true;
                    } else if ch == '>' {
                        in_tag = false;
                    } else if !in_tag && ch.is_alphanumeric() {
                        fallback += 1;
                    }
                }
                return fallback;
            }
            _ => {}
        }
        buf.clear();
    }
    count
}

fn estimate_pages(char_count: usize, chars_per_page: usize) -> Option<i32> {
    if char_count == 0 || chars_per_page == 0 {
        return None;
    }
    let est = (char_count as f64 / chars_per_page as f64).round() as i32;
    Some(est.max(1))
}

/// Documentos na ordem da lombada. Nunca extrai o ZIP em disco.
pub(crate) fn documents(file:File)->Result<Vec<String>,&'static str>{
    let mut archive=ZipArchive::new(file).map_err(|_|"EPUB inválido.")?;
    let mut budget=DecompressBudget::new(MAX_EPUB_TOTAL_BYTES);
    if detect_drm(&mut archive,&mut budget).map_err(|_|"Proteção do EPUB indeterminada.")?{
        return Err("EPUB protegido.");
    }
    let opf=find_opf_path(&mut archive,&mut budget).map_err(|_|"Manifesto EPUB ausente.")?;
    let bytes=budget.read_entry(&mut archive,&opf).map_err(|_|"Não foi possível ler o manifesto.")?;
    let data=parse_opf(std::str::from_utf8(&bytes).map_err(|_|"Manifesto fora de UTF-8.")?).map_err(|_|"Manifesto EPUB inválido.")?;
    let base=opf.rsplit_once('/').map(|x|x.0).unwrap_or("");
    if data.spine_ids.is_empty() || data.spine_ids.len()>crate::content::UNITS {
        return Err("Ordem de leitura incompleta ou extensa demais.");
    }
    let paths=data.spine_ids.iter().map(|id|{
        let (href,media)=data.manifest.get(id).ok_or("Capítulo ausente do manifesto.")?;
        if !matches!(media.as_str(),"application/xhtml+xml"|"text/html"){return Err("Capítulo fora de HTML ou XHTML.");}
        Ok(href)
    }).collect::<Result<Vec<_>,&str>>()?;
    let mut remaining=crate::content::TEXT_LIMIT;
    paths.into_iter().map(|href|{
        let path=resolve_relative_zip_path(base,&href);
        let bytes=budget.read_entry(&mut archive,&path).map_err(|_|"Capítulo ausente ou acima do limite.")?;
        let text=crate::content::html(std::str::from_utf8(&bytes).map_err(|_|"Capítulo fora de UTF-8.")?)?;
        remaining=remaining.checked_sub(text.len()).ok_or("Texto acima de 16 MiB.")?;
        Ok(text)
    }).collect()
}
