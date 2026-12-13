//! Citeproc recebe somente estilos conhecidos e um documento sintético.
use crate::ocr::{private_tempdir, run_command_with_timeout};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, time::Duration};
pub const STYLES: [(&str, &str); 6] = [
    ("ABNT", "associacao-brasileira-de-normas-tecnicas.csl"),
    ("APA 7", "apa.csl"),
    ("IEEE", "ieee.csl"),
    ("Vancouver (NLM)", "nlm-citation-sequence.csl"),
    ("Chicago 18 · autor-data", "chicago-author-date.csl"),
    ("Harvard · Cite Them Right", "harvard-cite-them-right.csl"),
];
const MISSING: &str = "Instale os estilos locais com scripts/fetch-csl.";
const IO: &str = "Falha ao preparar arquivos privados para citação.";
const FAILED: &str = "Falha ou limite excedido na citação. Confira Pandoc com citeproc e prlimit.";
pub fn render(
    styles: &Path,
    style: usize,
    records: &[u8],
    count: usize,
) -> Result<(String, String), &'static str> {
    let (_, name) = STYLES.get(style).ok_or("Estilo inválido.")?;
    if !(1..=50).contains(&count) || records.len() > 1024 * 1024 {
        return Err("Selecione até 50 referências e 1 MiB.");
    }
    let mut bytes = Vec::new();
    let path = styles.join(name);
    if !path.is_file() {
        return Err(MISSING);
    }
    fs::File::open(path)
        .map_err(|_| MISSING)?
        .take(512 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| MISSING)?;
    let expected = format!("{:x}  {name}", Sha256::digest(&bytes));
    if !include_str!("styles.sha256").lines().any(|l| l == expected) {
        return Err("Estilo local incompatível. Confira a versão pelo scripts/fetch-csl.");
    }
    let dir = private_tempdir().map_err(|_| IO)?;
    let result = run(dir.path(), &bytes, records, count);
    dir.close()
        .map_err(|_| "Falha ao limpar a pasta privada de citações.")?;
    result
}
fn run(
    dir: &Path,
    style: &[u8],
    records: &[u8],
    count: usize,
) -> Result<(String, String), &'static str> {
    let refs = dir.join("refs.json");
    let csl = dir.join("style.csl");
    let input = dir.join("input.md");
    let tags = (1..=count)
        .map(|i| format!("@mai{i}"))
        .collect::<Vec<_>>()
        .join("; ");
    fs::write(&refs, records).map_err(|_| IO)?;
    fs::write(&csl, style).map_err(|_| IO)?;
    fs::write(&input, format!("[{tags}]\n")).map_err(|_| IO)?;
    let text = run_command_with_timeout(
        "prlimit",
        &[
            "--as=2147483648",
            "--cpu=14",
            "--",
            "pandoc",
            "--sandbox",
            "--citeproc",
            "--fail-if-warnings",
            "--wrap=none",
            "--bibliography",
            refs.to_str().ok_or(IO)?,
            "--csl",
            csl.to_str().ok_or(IO)?,
            "-f",
            "markdown",
            "-t",
            "plain",
            "--",
            input.to_str().ok_or(IO)?,
        ],
        Duration::from_secs(15),
        None,
    )
    .map_err(|_| FAILED)?
    .ok_or(FAILED)?;
    if text.len() > 256 * 1024 || text.contains('\0') {
        return Err(FAILED);
    }
    let (cite, bib) = text.trim().split_once("\n\n").ok_or(FAILED)?;
    if cite.trim().is_empty() || bib.trim().is_empty() {
        return Err(FAILED);
    }
    Ok((cite.trim().into(), bib.trim().into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_and_modified_styles_fail_before_running_pandoc() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(render(dir.path(), 0, b"[]", 1).unwrap_err(), MISSING);
        fs::write(dir.path().join(STYLES[0].1), b"<style/>").unwrap();
        assert!(render(dir.path(),0,b"[]",1).unwrap_err().contains("incompatível"));
        assert!(render(dir.path(),0,b"[]",51).is_err());
    }
}
