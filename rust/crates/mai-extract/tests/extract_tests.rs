use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use mai_core::ports::{FileExtractor, PortError};
use mai_extract::{compute_sha256, ExtractConfig, LocalFileExtractor};
use serde::Deserialize;
use tempfile::TempDir;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

#[derive(Deserialize)]
struct BaselineFile {
    count: usize,
    entries: Vec<BaselineEntry>,
}

#[derive(Deserialize)]
struct BaselineEntry {
    path: String,
    sha256: String,
    metadata: BaselineMeta,
}

#[derive(Deserialize)]
struct BaselineMeta {
    title: Option<String>,
    authors: Vec<String>,
    identifiers: Vec<String>,
    language: Option<String>,
    year: Option<i32>,
    pages: Option<i32>,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn epub_with_encryption_xml_sets_drm_true() {
    let dir = TempDir::new().unwrap();
    let epub_path = dir.path().join("drm.epub");
    let file = fs::File::create(&epub_path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("META-INF/container.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
    )
    .unwrap();

    zip.start_file("META-INF/encryption.xml", opts).unwrap();
    zip.write_all(
        br#"<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><EncryptedData/></encryption>"#,
    )
    .unwrap();

    zip.start_file("OEBPS/content.opf", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Encrypted Book</dc:title>
    <dc:creator>DRM Author</dc:creator>
    <dc:language>en</dc:language>
  </metadata>
  <manifest/>
  <spine/>
</package>"#,
    )
    .unwrap();
    zip.finish().unwrap();

    let extractor = LocalFileExtractor::default();
    let meta = extractor.extract(epub_path.to_str().unwrap()).unwrap();
    assert!(meta.drm);
    assert_eq!(meta.title.as_deref(), Some("Encrypted Book"));
    assert_eq!(meta.authors, vec!["DRM Author"]);
}

fn build_synthetic_mobi(encryption_type: u16) -> Vec<u8> {
    // Build minimal PDB + Record 0 (PalmDOC + MOBI + EXTH)
    let mut exth = Vec::new();
    exth.extend_from_slice(b"EXTH");
    let mut records = Vec::new();
    let mut add_exth = |rec_type: u32, val: &[u8]| {
        let len = (8 + val.len()) as u32;
        records.extend_from_slice(&rec_type.to_be_bytes());
        records.extend_from_slice(&len.to_be_bytes());
        records.extend_from_slice(val);
    };
    add_exth(100, b"William Gibson");
    add_exth(113, b"B000FBJG4U");
    add_exth(503, b"Neuromancer");

    let exth_total_len = (12 + records.len()) as u32;
    exth.extend_from_slice(&exth_total_len.to_be_bytes());
    exth.extend_from_slice(&3u32.to_be_bytes());
    exth.extend_from_slice(&records);

    let mobi_hdr_len = 232u32;
    let mut rec0 = vec![0u8; 16 + mobi_hdr_len as usize];
    // PalmDOC encryption type at 12..14
    rec0[12..14].copy_from_slice(&encryption_type.to_be_bytes());
    // MOBI magic at 16..20
    rec0[16..20].copy_from_slice(b"MOBI");
    rec0[20..24].copy_from_slice(&mobi_hdr_len.to_be_bytes());
    // UTF-8 encoding = 65001 at 28..32
    rec0[28..32].copy_from_slice(&65001u32.to_be_bytes());
    // EXTH flag 0x40 at 128..132
    rec0[128..132].copy_from_slice(&0x40u32.to_be_bytes());
    rec0.extend_from_slice(&exth);

    let rec0_offset = 78 + 8u32;
    let mut pdb = vec![0u8; 78];
    pdb[76..78].copy_from_slice(&1u16.to_be_bytes());
    pdb.extend_from_slice(&rec0_offset.to_be_bytes());
    pdb.extend_from_slice(&[0u8; 4]);
    pdb.extend_from_slice(&rec0);
    pdb
}

#[test]
fn mobi_parses_exth_metadata_and_detects_drm() {
    let dir = TempDir::new().unwrap();
    let clean_path = dir.path().join("clean.mobi");
    fs::write(&clean_path, build_synthetic_mobi(0)).unwrap();

    let extractor = LocalFileExtractor::default();
    let meta = extractor.extract(clean_path.to_str().unwrap()).unwrap();
    assert!(!meta.drm);
    assert_eq!(meta.title.as_deref(), Some("Neuromancer"));
    assert_eq!(meta.authors, vec!["William Gibson"]);
    assert_eq!(meta.identifiers, vec!["B000FBJG4U"]);
    assert_eq!(meta.year, None);
    assert_eq!(meta.language, None);

    let drm_path = dir.path().join("locked.azw3");
    fs::write(&drm_path, build_synthetic_mobi(2)).unwrap();
    let drm_meta = extractor.extract(drm_path.to_str().unwrap()).unwrap();
    assert!(drm_meta.drm);
}

#[test]
fn nonexistent_and_corrupt_files_return_port_error_without_panic() {
    let extractor = LocalFileExtractor::default();
    let missing = extractor.extract("/tmp/definitely_missing_mai_file_12345.epub");
    assert!(matches!(missing, Err(PortError::NotFound(_))));

    let dir = TempDir::new().unwrap();
    let bad_epub = dir.path().join("bad.epub");
    fs::write(&bad_epub, b"not a zip").unwrap();
    assert!(matches!(
        extractor.extract(bad_epub.to_str().unwrap()),
        Err(PortError::InvalidInput(_))
    ));

    let bad_pdf = dir.path().join("bad.pdf");
    fs::write(&bad_pdf, b"not a pdf").unwrap();
    assert!(matches!(
        extractor.extract(bad_pdf.to_str().unwrap()),
        Err(PortError::InvalidInput(_))
    ));

    let bad_mobi = dir.path().join("bad.mobi");
    fs::write(&bad_mobi, b"tiny").unwrap();
    assert!(matches!(
        extractor.extract(bad_mobi.to_str().unwrap()),
        Err(PortError::InvalidInput(_))
    ));
}

#[test]
fn pdf_heuristics_override_suspicious_metadata_and_extract_isbn() {
    let text = "Compiladores\n2a edição\nPrincípios, técnicas e ferramentas\nAlfred V. Aho      Monica S. Lam      Ravi Sethi     Jeffrey D. Ullman\nISBN: 978-0-306-40615-7\n";
    let (title, authors) = mai_extract::pdf::infer_pdf_title_and_authors(text);
    assert_eq!(
        title.as_deref(),
        Some("Compiladores: Princípios, técnicas e ferramentas")
    );
    assert_eq!(
        authors,
        vec![
            "Alfred V. Aho",
            "Monica S. Lam",
            "Ravi Sethi",
            "Jeffrey D. Ullman"
        ]
    );

    let resolved_title = mai_extract::pdf::choose_pdf_title(
        Some("Iniciais_AHO.qxd"),
        title.as_deref(),
        Path::new("Ullman, Jeffrey D.pdf"),
    );
    assert_eq!(
        resolved_title.as_deref(),
        Some("Compiladores: Princípios, técnicas e ferramentas")
    );

    let resolved_authors = mai_extract::pdf::choose_pdf_authors(Some("erj"), authors);
    assert!(resolved_authors.contains(&"Jeffrey D. Ullman".to_string()));
    assert!(!resolved_authors.contains(&"erj".to_string()));

    let tokens = mai_extract::pdf::extract_isbn_tokens(text);
    assert_eq!(tokens, vec!["978-0-306-40615-7"]);
}

#[test]
fn pdf_parity_fixtures_match_pymupdf_baseline_exactly() {
    let root = repo_root();
    let baseline_path = root.join("tests/fixtures/pdf_parity_baseline.json");
    let raw = fs::read_to_string(&baseline_path).unwrap();
    let baseline: BaselineFile = serde_json::from_str(&raw).unwrap();
    assert_eq!(baseline.count, 4);

    // Disable pdftotext fallback to prove pure-Rust lopdf content-stream reconstruction works
    let cfg = ExtractConfig {
        pdftotext_enabled: false,
        ..Default::default()
    };
    let extractor = LocalFileExtractor::new(cfg);

    for entry in &baseline.entries {
        let full_path = root.join(&entry.path);
        let sha = compute_sha256(&full_path).unwrap();
        assert_eq!(sha, entry.sha256, "sha256 mismatch for {}", entry.path);

        let meta = extractor.extract(full_path.to_str().unwrap()).unwrap();
        assert_eq!(meta.title, entry.metadata.title, "title mismatch for {}", entry.path);
        assert_eq!(meta.authors, entry.metadata.authors, "authors mismatch for {}", entry.path);
        assert_eq!(
            meta.identifiers, entry.metadata.identifiers,
            "identifiers mismatch for {}",
            entry.path
        );
        assert_eq!(
            meta.language, entry.metadata.language,
            "language mismatch for {}",
            entry.path
        );
        assert_eq!(meta.year, entry.metadata.year, "year mismatch for {}", entry.path);
        assert_eq!(meta.pages, entry.metadata.pages, "pages mismatch for {}", entry.path);
    }
}

#[test]
fn epub_ignores_dc_date_for_python_parity_and_rejects_zip_bomb() {
    let dir = TempDir::new().unwrap();

    // 1. EPUB with dc:date still returns year = None (parity with extractors.py)
    let dated_epub = dir.path().join("dated.epub");
    {
        let file = fs::File::create(&dated_epub).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        )
        .unwrap();
        zip.start_file("content.opf", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Dated Book</dc:title>
    <dc:date>1984-07-01</dc:date>
  </metadata>
  <manifest/>
  <spine/>
</package>"#,
        )
        .unwrap();
        zip.finish().unwrap();
    }
    let extractor = LocalFileExtractor::default();
    let meta = extractor.extract(dated_epub.to_str().unwrap()).unwrap();
    assert_eq!(meta.title.as_deref(), Some("Dated Book"));
    assert_eq!(meta.year, None);

    // 2. EPUB with > 16 MiB compressed/decompressed spine entry triggers InvalidInput zip bomb guard
    let bomb_epub = dir.path().join("bomb.epub");
    {
        let file = fs::File::create(&bomb_epub).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("META-INF/container.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
        )
        .unwrap();
        zip.start_file("content.opf", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Bomb</dc:title></metadata>
  <manifest><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="c1"/></spine>
</package>"#,
        )
        .unwrap();
        zip.start_file("ch1.xhtml", opts).unwrap();
        let big = vec![b'a'; (mai_extract::epub::MAX_EPUB_ENTRY_BYTES as usize) + 1024];
        zip.write_all(&big).unwrap();
        zip.finish().unwrap();
    }
    let res = extractor.extract(bomb_epub.to_str().unwrap());
    assert!(matches!(res, Err(PortError::InvalidInput(_))));
}

/// EPUB with one content document; one counted character per estimated page, so `pages` is the
/// number of alphanumeric characters found in the document.
fn extract_one_document_epub(opf_metadata: &str, body: &str) -> mai_core::domain::ExtractedMetadata {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("book.epub");
    let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
    let opts = SimpleFileOptions::default();
    zip.start_file("META-INF/container.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OPS/book&amp;info.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#,
    )
    .unwrap();
    zip.start_file("OPS/book&info.opf", opts).unwrap();
    write!(
        zip,
        r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">{opf_metadata}</metadata>
  <manifest><item id="c&amp;1" href="cap&#49;.xhtml" media-type="application/xhtml+xml"/></manifest>
  <spine><itemref idref="c&amp;1"/></spine>
</package>"#
    )
    .unwrap();
    zip.start_file("OPS/cap1.xhtml", opts).unwrap();
    write!(zip, "<html><body>{body}</body></html>").unwrap();
    zip.finish().unwrap();

    let config = ExtractConfig {
        ebook_chars_per_page: 1,
        ..ExtractConfig::default()
    };
    LocalFileExtractor::new(config)
        .extract(path.to_str().unwrap())
        .unwrap()
}

#[test]
fn epub_entities_and_cdata_are_decoded_in_metadata_manifest_and_page_count() {
    let meta = extract_one_document_epub(
        r#"
    <dc:title>Tom &amp; Jerry &#233;&#x41; &lt;x&gt; &quot;q&quot; &apos;a&apos;</dc:title>
    <dc:creator><![CDATA[Ana & Bia]]></dc:creator>
    <dc:creator>Jos&#233; &amp; <![CDATA[Co.]]></dc:creator>
    <dc:identifier>urn:isbn:978&#45;0306406157</dc:identifier>
    <dc:language>pt&#45;BR</dc:language>"#,
        "<p>ab &amp; cd&#233;f<![CDATA[gh]]></p><p>&#x41;&lt;</p>",
    );
    assert_eq!(meta.title.as_deref(), Some("Tom & Jerry éA <x> \"q\" 'a'"));
    assert_eq!(meta.authors, vec!["Ana & Bia", "José & Co."]);
    assert_eq!(meta.identifiers, vec!["urn:isbn:978-0306406157"]);
    assert_eq!(meta.language.as_deref(), Some("pt-BR"));
    // a b c d é f g h A
    assert_eq!(meta.pages, Some(9));
}

/// An entity that XML does not define (`&nbsp;` is common in XHTML).
#[test]
fn epub_unknown_entity_in_title_and_page_count() {
    let meta = extract_one_document_epub(
        "<dc:title>Duas&nbsp;Cidades &foo; Fim</dc:title>",
        "<p>abc&nbsp;def</p><p>gh</p>",
    );
    // Only the unknown name stays as written. With quick-xml 0.37 (measured on 995550b) the whole
    // text piece was dropped: no title, 2 characters.
    assert_eq!(meta.title.as_deref(), Some("Duas Cidades &foo; Fim"));
    // abc def gh
    assert_eq!(meta.pages, Some(8));
}

/// A bare `&` (not well-formed XML, but found in real files) must not make the book unreadable.
#[test]
fn epub_bare_ampersand_does_not_fail_the_book() {
    let meta = extract_one_document_epub(
        "<dc:title>Pao & Cafe</dc:title><dc:creator>Ze</dc:creator>",
        "<p>ab & cd</p><p>ef</p>",
    );
    assert_eq!(meta.authors, vec!["Ze"]);
    // With quick-xml 0.37 (measured on 995550b) the whole text piece was dropped: no title,
    // 2 characters.
    assert_eq!(meta.title.as_deref(), Some("Pao & Cafe"));
    // ab cd ef
    assert_eq!(meta.pages, Some(6));
}
