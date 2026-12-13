//! Citeproc recebe somente estilos conhecidos e um documento sintético.
use crate::ocr::{command_exists, private_tempdir, run_command_with_timeout};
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
    let group = (1..=count.min(51)).collect::<Vec<_>>();
    render_groups(styles, style, records, count, &[group])
}

pub fn render_groups(
    styles: &Path,
    style: usize,
    records: &[u8],
    count: usize,
    groups: &[Vec<usize>],
) -> Result<(String, String), &'static str> {
    if !(1..=200).contains(&groups.len())
        || groups
            .iter()
            .any(|g| g.is_empty() || g.len() > 50 || g.iter().any(|i| *i == 0 || *i > count))
    {
        return Err("Grupos de citação inválidos.");
    }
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
    if !command_exists("pandoc") {
        return Err("Pandoc não encontrado. Instale o Pandoc com suporte a citeproc para gerar citações.");
    }
    if !command_exists("prlimit") {
        return Err("prlimit não encontrado. Instale o pacote util-linux para gerar citações.");
    }
    let dir = private_tempdir().map_err(|_| IO)?;
    let result = run(dir.path(), &bytes, records, groups);
    dir.close()
        .map_err(|_| "Falha ao limpar a pasta privada de citações.")?;
    result
}
fn run(
    dir: &Path,
    style: &[u8],
    records: &[u8],
    groups: &[Vec<usize>],
) -> Result<(String, String), &'static str> {
    let refs = dir.join("refs.json");
    let csl = dir.join("style.csl");
    let input = dir.join("input.md");
    let mut markdown = String::new();
    for (index, group) in groups.iter().enumerate() {
        let tags = group
            .iter()
            .map(|i| format!("@mai{i}"))
            .collect::<Vec<_>>()
            .join("; ");
        markdown.push_str(&format!("MAI{} [{tags}]\n\n", index + 1));
    }
    markdown.push_str("MAI-BIB\n");
    fs::write(&refs, records).map_err(|_| IO)?;
    fs::write(&csl, style).map_err(|_| IO)?;
    fs::write(&input, markdown).map_err(|_| IO)?;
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
    let (body, bib) = text.trim().split_once("\n\nMAI-BIB\n\n").ok_or(FAILED)?;
    let mut lines = body.split("\n\n");
    let mut values = Vec::new();
    for index in 1..=groups.len() {
        let value = lines
            .next()
            .and_then(|v| v.strip_prefix(&format!("MAI{index} ")))
            .ok_or(FAILED)?;
        if value.trim().is_empty() || value.contains('\n') {
            return Err(FAILED);
        }
        values.push(value);
    }
    if lines.next().is_some() {
        return Err(FAILED);
    }
    let cite = values.join("\n");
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
        assert!(render(dir.path(), 0, b"[]", 1)
            .unwrap_err()
            .contains("incompatível"));
        assert!(render(dir.path(), 0, b"[]", 51).is_err());
    }
}
