//! Renderização de uma página verificada. Sem arquivos duráveis nem acesso à rede.
use crate::ocr::{command_exists, private_tempdir, run_command_with_timeout};
use std::{
    fs::File,
    os::fd::{AsFd, AsRawFd},
    time::Duration,
};
pub struct Page {
    pub png: Vec<u8>,
    pub recognized: Option<String>,
}
pub fn render(
    file: File,
    sha: &str,
    unit: u32,
    language: Option<&str>,
) -> Result<Page, &'static str> {
    if !(1..=5000).contains(&unit) || !matches!(language, None | Some("por" | "eng")) {
        return Err("Página ou idioma inválido.");
    }
    let copy = crate::pdf_text::snapshot(file, sha)?;
    if language.is_some() && !command_exists("tesseract") {
        return Err("Tesseract não encontrado. Para usar o OCR, instale o Tesseract e os dados do idioma escolhido.");
    }
    if !command_exists("pdftoppm") {
        return Err("O leitor de PDF precisa do pdftoppm, incluído no Poppler.");
    }
    if !command_exists("prlimit") {
        return Err("O leitor de PDF precisa do prlimit, incluído no util-linux.");
    }
    let dir = private_tempdir().map_err(|_| "Não foi possível preparar a pasta privada.")?;
    let prefix = dir.path().join("pagina");
    let path = prefix.with_extension("png");
    let page = unit.to_string();
    let fd = format!("/proc/self/fd/{}", copy.as_raw_fd());
    let error = "Falha ou tempo excedido ao desenhar a página. Confira Poppler e prlimit.";
    run_command_with_timeout(
        "prlimit",
        &[
            "--as=1073741824",
            "--fsize=20971520",
            "--",
            "pdftoppm",
            "-png",
            "-singlefile",
            "-scale-to",
            "2000",
            "-f",
            &page,
            "-l",
            &page,
            &fd,
            prefix.to_str().ok_or(error)?,
        ],
        Duration::from_secs(12),
        Some(copy.as_fd()),
    )
    .map_err(|_| error)?
    .ok_or(error)?;
    let png = std::fs::read(&path).map_err(|_| error)?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.len() > 20 * 1024 * 1024 {
        return Err(error);
    }
    let recognized = if let Some(lang) = language {
        let error = "Falha ou tempo excedido no OCR. Confira Tesseract e o idioma instalado.";
        let text = run_command_with_timeout(
            "prlimit",
            &[
                "--as=1073741824",
                "--fsize=20971520",
                "--",
                "tesseract",
                path.to_str().ok_or(error)?,
                "stdout",
                "-l",
                lang,
                "--psm",
                "6",
            ],
            Duration::from_secs(25),
            None,
        )
        .map_err(|_| error)?
        .ok_or(error)?;
        if text.trim().is_empty() {
            return Err("OCR não reconheceu texto nesta página.");
        }
        if text.len() > 256 * 1024 || text.contains('\0') {
            return Err("Saída de OCR inválida ou acima de 256 KiB.");
        }
        Some(text)
    } else {
        None
    };
    Ok(Page { png, recognized })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn render_checks_source_page_and_language() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/fixtures/pdf_parity/acentos.pdf");
        let sha = crate::hash::compute_sha256(&path).unwrap();
        let read = |hash: &str, n, lang| render(File::open(&path).unwrap(), hash, n, lang);
        assert!(read(&sha, 0, None).is_err());
        assert!(read(&sha, 1, Some("outro")).is_err());
        assert!(read("bad", 1, None).is_err());
        assert!(read(&sha, 2, None).is_err());
        let page = read(&sha, 1, None).unwrap();
        assert!(page.png.len() > 1000 && page.recognized.is_none());
    }
}
