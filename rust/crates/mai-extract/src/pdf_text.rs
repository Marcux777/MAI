//! Leitura local de uma janela de páginas de um PDF já aberto pelo catálogo.
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::time::Duration;

use mai_core::text::clean_remote;
use regex::Regex;
use sha2::{Digest, Sha256};

pub(crate) const MAX_BYTES: u64 = 64 * 1024 * 1024;
const IO_ERROR: &str = "Não foi possível conferir o PDF local.";
const LIMIT: &str = "PDF acima do limite de 64 MiB.";

pub(crate) fn verified_copy(mut file: File, expected: &str) -> Result<File, &'static str> {
    if file.metadata().map_err(|_| IO_ERROR)?.len() > MAX_BYTES {
        return Err(LIMIT);
    }
    let mut copy = tempfile::tempfile().map_err(|_| IO_ERROR)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut size = 0;
    loop {
        let n = file.read(&mut buffer).map_err(|_| IO_ERROR)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > MAX_BYTES {
            return Err(LIMIT);
        }
        hash.update(&buffer[..n]);
        copy.write_all(&buffer[..n]).map_err(|_| IO_ERROR)?;
    }
    if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
        return Err("O arquivo mudou desde a importação. Confira o anexo na MAI.");
    }
    use std::io::Seek;
    copy.rewind().map_err(|_|IO_ERROR)?;
    Ok(copy)
}

pub(crate) fn snapshot(file:File,expected:&str)->Result<File,&'static str>{
    let copy=verified_copy(file,expected)?;
    use std::os::unix::fs::FileExt;
    let mut magic = [0; 5];
    if copy.read_exact_at(&mut magic, 0).is_err() || &magic != b"%PDF-" {
        return Err("O anexo não tem cabeçalho PDF.");
    }
    Ok(copy)
}

pub struct PageWindow {
    pub pages: Vec<String>,
    pub more: bool,
}

/// O helper abre apenas a cópia anônima já conferida, nunca o nome original.
pub fn extract_pages(
    file: File,
    sha: &str,
    start: u32,
    count: u32,
) -> Result<PageWindow, &'static str> {
    if start == 0 || !(1..=50).contains(&count) || start > i32::MAX as u32 - 50 {
        return Err("Intervalo de páginas inválido.");
    }
    let copy = snapshot(file, sha)?;
    window(&copy,start,count)
}

pub(super) fn all_pages(file:File,sha:&str)->Result<Vec<String>,&'static str>{
    let copy=snapshot(file,sha)?;
    let mut pages=Vec::new();
    let mut remaining=crate::content::TEXT_LIMIT;
    loop{
        let batch=window(&copy,pages.len() as u32+1,50)?;
        for page in batch.pages{
            remaining=remaining.checked_sub(page.len()).ok_or("Texto acima de 16 MiB.")?;
            pages.push(page);
        }
        if !batch.more {return Ok(pages);}
        if pages.len()>=crate::content::UNITS{return Err("PDF acima de 5 mil páginas.");}
    }
}

fn window(copy:&File,start:u32,count:u32)->Result<PageWindow,&'static str>{
    let path = format!("/proc/self/fd/{}", copy.as_raw_fd());
    let output = crate::ocr::run_command_with_timeout(
        "pdftotext",
        &["-enc","UTF-8","-f",&start.to_string(),"-l",&(start+count).to_string(),&path,"-"],
        Duration::from_secs(10),
        Some(copy.as_fd()),
    ).map_err(|_| "Não foi possível iniciar pdftotext. Confira o Poppler.")?
        .ok_or("Não foi possível ler o PDF. Confira a página inicial e se o arquivo é protegido ou inválido.")?;
    // Recusar bem antes do limite de 8 MiB do helper. Nunca apresentar uma saída parcial como completa.
    if output.len() > 4 * 1024 * 1024 || !output.ends_with('\x0c') {
        return Err("Extração incompleta. Tente menos páginas.");
    }
    let mut pages: Vec<_> = output.split_terminator('\x0c').collect();
    if pages.len() > count as usize + 1 {
        return Err("Não foi possível separar as páginas do PDF.");
    }
    let more = pages.len() > count as usize;
    pages.truncate(count as usize);
    Ok(PageWindow {
        pages: pages
            .into_iter()
            .map(|p| clean_remote(&p.replace('\t', " "), usize::MAX, true))
            .collect(),
        more,
    })
}

/// Consulta literal. A expressão é compilada uma vez por janela, sem sintaxe fornecida pelo cliente.
pub struct TextQuery(Regex);

impl TextQuery {
    pub fn new(query: &str) -> Result<Self, &'static str> {
        let query = collapse_spaces(query);
        if query.is_empty() || query.chars().count() > 200 {
            return Err("Informe de 1 a 200 caracteres para a busca.");
        }
        Regex::new(&format!("(?i){}", regex::escape(&query)))
            .map(Self)
            .map_err(|_| "Consulta inválida.")
    }

    pub fn excerpt(&self, text: &str) -> Option<String> {
        let line = collapse_spaces(text);
        let found = self.0.find(&line)?;
        let start = line[..found.start()]
            .char_indices()
            .rev()
            .nth(119)
            .map_or(0, |(i, _)| i);
        let end = line[found.end()..]
            .char_indices()
            .nth(120)
            .map_or(line.len(), |(i, _)| found.end() + i);
        Some(line[start..end].to_owned())
    }
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
