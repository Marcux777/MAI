//! Texto para o índice e o leitor. O conteúdo não é executado ou renderizado como HTML.
use quick_xml::{escape::resolve_predefined_entity, events::Event, Reader};
use std::{fs::File, io::Read};
pub const MAX_DOCUMENT_BYTES: u64 = crate::pdf_text::MAX_BYTES;
pub(super) const TEXT_LIMIT: usize = 16 * 1024 * 1024;
pub(super) const UNITS: usize = 5000;
type Error = &'static str;

pub fn extract(file: File, sha: &str, ext: &str) -> Result<Vec<String>, Error> {
    if ext == "pdf" {
        return crate::pdf_text::all_pages(file, sha);
    }
    let copy = crate::pdf_text::verified_copy(file, sha)?;
    if ext == "epub" {
        return crate::epub::documents(copy);
    }
    let mut raw = String::new();
    copy.take(TEXT_LIMIT as u64 + 1)
        .read_to_string(&mut raw)
        .map_err(|_| "Use um arquivo em UTF-8.")?;
    if raw.len() > TEXT_LIMIT || raw.contains('\0') {
        return Err("Arquivo binário ou acima de 16 MiB.");
    }
    let text = match ext {
        "txt" => raw,
        "html" | "htm" => html(&raw)?,
        _ => return Err("Formato sem extração de texto."),
    };
    let mut pages = vec![];
    let mut page = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && i % 4000 == 0 {
            pages.push(std::mem::take(&mut page));
        }
        page.push(c);
    }
    pages.push(page);
    Ok(pages)
}

pub(crate) fn html(raw: &str) -> Result<String, Error> {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_dangling_amp = true;
    reader.config_mut().allow_unmatched_ends = true;
    let mut out = String::new();
    let mut hidden = Vec::new();
    loop {
        match reader.read_event().map_err(|_| "HTML inválido.")? {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_ascii_lowercase();
                if matches!(
                    name.as_slice(),
                    b"head" | b"style" | b"script" | b"template" | b"noscript"
                ) {
                    if hidden.len() >= 64 {
                        return Err("HTML muito aninhado.");
                    }
                    hidden.push(name);
                } else if hidden.is_empty()
                    && matches!(
                        name.as_slice(),
                        b"p" | b"div" | b"li" | b"br" | b"td" | b"h1" | b"h2" | b"h3" | b"section"
                    )
                {
                    out.push('\n');
                }
            }
            Event::End(e) => {
                if hidden
                    .last()
                    .is_some_and(|t| e.local_name().as_ref().eq_ignore_ascii_case(t))
                {
                    hidden.pop();
                }
            }
            Event::Empty(e) if e.local_name().as_ref().eq_ignore_ascii_case(b"br") => {
                out.push('\n')
            }
            Event::Text(e) if hidden.is_empty() => {
                out.push_str(&e.decode().map_err(|_| "Texto HTML inválido.")?)
            }
            Event::CData(e) if hidden.is_empty() => {
                out.push_str(&e.decode().map_err(|_| "Texto HTML inválido.")?)
            }
            Event::GeneralRef(e) if hidden.is_empty() => {
                if let Ok(Some(c)) = e.resolve_char_ref() {
                    out.push(c);
                } else {
                    let name = e.decode().map_err(|_| "Referência HTML inválida.")?;
                    if name == "nbsp" {
                        out.push(' ');
                    } else if let Some(t) = resolve_predefined_entity(&name) {
                        out.push_str(t);
                    } else {
                        out.push('&');
                        out.push_str(&name);
                        out.push(';');
                    }
                }
            }
            Event::Eof => break,
            _ => (),
        }
        if out.len() > TEXT_LIMIT {
            return Err("Texto acima de 16 MiB.");
        }
    }
    if !hidden.is_empty() || out.contains('\0') {
        return Err("HTML incompleto.");
    }
    Ok(out.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Seek, Write};
    fn units(data: &[u8], ext: &str) -> Vec<String> {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(data).unwrap();
        f.rewind().unwrap();
        extract(f, &format!("{:x}", Sha256::digest(data)), ext).unwrap()
    }
    #[test]
    fn text_and_documents() {
        let text = format!("{}ñ", "ç".repeat(4000));
        assert_eq!(units(text.as_bytes(), "txt")[1], "ñ");
        let html =
            "<head><style>bad</style></head><p>Ação &amp; B</p><script>secret()</script><p>Fim</p>";
        assert_eq!(units(html.as_bytes(), "html"), ["Ação & B\nFim"]);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (path, content) in [
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="content.opf"/></rootfiles></container>"#,
            ),
            (
                "content.opf",
                r#"<package><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="b"/><itemref idref="a"/></spine></package>"#,
            ),
            ("a.xhtml", "<p>Segundo</p>"),
            ("b.xhtml", "<p>Primeiro</p>"),
        ] {
            zip.start_file(path, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        let epub = zip.finish().unwrap().into_inner();
        assert_eq!(units(&epub, "epub"), ["Primeiro", "Segundo"]);
        assert!(units(
            include_bytes!("../../../../tests/fixtures/pdf_parity/acentos.pdf"),
            "pdf"
        )[0]
        .contains("Introdução"));
        assert!(extract(tempfile::tempfile().unwrap(), "errado", "txt").is_err());
    }
}
