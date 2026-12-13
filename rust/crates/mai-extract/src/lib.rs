#[cfg(not(target_os = "linux"))]
compile_error!("mai-extract is Linux-only: OCR helpers use pre_exec, prctl, close_range (MP-1)");
pub mod epub;
pub mod content;
pub mod hash;
pub mod mobi;
#[cfg(target_os = "linux")]
pub mod ocr;
pub mod pdf;
pub mod pdf_text;
pub mod page;
pub mod zotero;

use std::os::fd::BorrowedFd;
use std::path::Path;

use mai_core::domain::ExtractedMetadata;
use mai_core::ports::{FileExtractor, PortError};

pub use hash::compute_sha256;

#[derive(Debug, Clone)]
pub struct ExtractConfig {
    pub ebook_chars_per_page: usize,
    pub pdftotext_enabled: bool,
    pub pdftotext_timeout_seconds: f64,
    pub pdf_ocr_enabled: bool,
    pub pdf_ocr_lang: String,
    pub pdf_ocr_max_pages: usize,
    pub pdf_ocr_dpi: u32,
    pub pdf_ocr_timeout_seconds: f64,
    pub pdf_ocr_trigger_text_chars: usize,
}

impl Default for ExtractConfig {
    fn default() -> Self {
        Self {
            ebook_chars_per_page: 2400,
            pdftotext_enabled: true,
            pdftotext_timeout_seconds: 10.0,
            pdf_ocr_enabled: false,
            pdf_ocr_lang: "eng".to_string(),
            pdf_ocr_max_pages: 3,
            pdf_ocr_dpi: 200,
            pdf_ocr_timeout_seconds: 10.0,
            pdf_ocr_trigger_text_chars: 40,
        }
    }
}

impl ExtractConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(val) = std::env::var("MAI_EBOOK_CHARS_PER_PAGE") {
            if let Ok(n) = val.parse() {
                cfg.ebook_chars_per_page = n;
            }
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_ENABLED") {
            cfg.pdf_ocr_enabled = matches!(val.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on");
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_LANG") {
            if !val.trim().is_empty() {
                cfg.pdf_ocr_lang = val;
            }
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_MAX_PAGES") {
            if let Ok(n) = val.parse() {
                cfg.pdf_ocr_max_pages = n;
            }
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_DPI") {
            if let Ok(n) = val.parse() {
                cfg.pdf_ocr_dpi = n;
            }
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_TIMEOUT_SECONDS") {
            if let Ok(n) = val.parse() {
                cfg.pdf_ocr_timeout_seconds = n;
            }
        }
        if let Ok(val) = std::env::var("MAI_PDF_OCR_TRIGGER_TEXT_CHARS") {
            if let Ok(n) = val.parse() {
                cfg.pdf_ocr_trigger_text_chars = n;
            }
        }
        cfg
    }
}

#[derive(Debug, Clone, Default)]
pub struct LocalFileExtractor {
    config: ExtractConfig,
}

impl LocalFileExtractor {
    pub fn new(config: ExtractConfig) -> Self {
        Self { config }
    }
}

impl FileExtractor for LocalFileExtractor {
    fn extract(&self, path: &str) -> Result<ExtractedMetadata, PortError> {
        self.extract_from(path, None)
    }

    /// C4: the pinned descriptor goes TYPED to the helpers (never parsed back from `path`).
    fn extract_pinned(
        &self,
        path: &str,
        source: BorrowedFd<'_>,
    ) -> Result<ExtractedMetadata, PortError> {
        self.extract_from(path, Some(source))
    }

    fn extract_pinned_with_type(
        &self,
        path: &str,
        source: BorrowedFd<'_>,
    ) -> Result<(ExtractedMetadata, Option<&'static str>), PortError> {
        self.extract_typed_from(path, Some(source))
    }
}

impl LocalFileExtractor {
    fn extract_from(
        &self,
        path: &str,
        source: Option<BorrowedFd<'_>>,
    ) -> Result<ExtractedMetadata, PortError> {
        self.extract_typed_from(path, source).map(|(meta, _)| meta)
    }

    /// Os metadados e o palpite de tipo (LA-3, só PDF).
    fn extract_typed_from(
        &self,
        path: &str,
        source: Option<BorrowedFd<'_>>,
    ) -> Result<(ExtractedMetadata, Option<&'static str>), PortError> {
        let p = Path::new(path);
        if !p.exists() {
            return Err(PortError::NotFound(format!("arquivo não encontrado: {path}")));
        }

        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| format!(".{}", s.to_ascii_lowercase()))
            .unwrap_or_default();

        let untyped = match ext.as_str() {
            ".pdf" => return pdf::extract_pdf_meta_typed(p, &self.config, source),
            ".epub" => epub::extract_epub_meta(p, self.config.ebook_chars_per_page),
            ".mobi" | ".azw" | ".azw3" => mobi::extract_mobi_meta(p),
            _ => Ok(ExtractedMetadata {
                title: p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string()),
                authors: Vec::new(),
                identifiers: Vec::new(),
                language: None,
                year: None,
                pages: None,
                format: None,
                drm: false,
            }),
        };
        untyped.map(|meta| (meta, None))
    }
}
pub mod citation;
