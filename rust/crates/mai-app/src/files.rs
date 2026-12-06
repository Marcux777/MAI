//! Arquivos do acervo: só o que está catalogado e dentro das pastas autorizadas.

use std::io::Read;
use std::path::{Path, PathBuf};

use mai_db::organize::SqliteOrganizeStore;
use mai_runtime::fs_anchored::open_regular_in_roots;
use mai_runtime::RuntimeError;

use crate::Library;

pub const MAX_COVER_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_COVER_SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRefusal {
    NotCatalogued,
    OutsideFolders,
    Unsafe,
    NotABook,
}

impl FileRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::NotCatalogued => "Arquivo não está no acervo.",
            Self::OutsideFolders => "Fora das pastas autorizadas. Ajuste as pastas em Dados.",
            Self::Unsafe => "O arquivo sumiu, é um link ou não é um arquivo comum.",
            Self::NotABook => "Só arquivos de livro (EPUB, PDF, MOBI, AZW) são abertos.",
        }
    }
}

/// Largura e altura declaradas por um PNG ou JPEG; outro formato é `None`.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if bytes.get(12..16)? != b"IHDR" {
            return None;
        }
        let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
        let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
        return Some((width, height));
    }
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2usize;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        while *bytes.get(at)? == 0xFF {
            at += 1;
        }
        let marker = *bytes.get(at)?;
        at += 1;
        match marker {
            0x01 | 0xD0..=0xD7 => continue,
            0xD8..=0xDA => return None,
            _ => {}
        }
        let length = usize::from(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = u16::from_be_bytes(bytes.get(at + 3..at + 5)?.try_into().ok()?);
            let width = u16::from_be_bytes(bytes.get(at + 5..at + 7)?.try_into().ok()?);
            return Some((u32::from(width), u32::from(height)));
        }
        if length < 2 {
            return None;
        }
        at += length;
    }
}

impl Library {
    fn folders(&self) -> Vec<PathBuf> {
        let mut all = self.roots.source_roots.clone();
        all.extend(self.roots.organizer_roots.iter().cloned());
        all
    }

    fn open_in_folders(&self, path: &Path) -> Result<std::fs::File, FileRefusal> {
        match open_regular_in_roots(&self.folders(), path) {
            Ok((file, _)) => Ok(file),
            Err(RuntimeError::ForbiddenRoot) => Err(FileRefusal::OutsideFolders),
            Err(_) => Err(FileRefusal::Unsafe),
        }
    }

    /// Caminho de um arquivo catalogado que pode ser entregue ao app do sistema.
    pub fn openable_file(&self, file_id: i64) -> Result<PathBuf, FileRefusal> {
        let path = SqliteOrganizeStore::new(self.pool())
            .get_file_path_by_id(file_id)
            .map_err(|_| FileRefusal::NotCatalogued)?
            .map(PathBuf::from)
            .ok_or(FileRefusal::NotCatalogued)?;
        // Um banco adulterado não faz a interface abrir script, atalho ou outro tipo de arquivo.
        if !mai_runtime::watcher::is_supported_ebook_path(&path) {
            return Err(FileRefusal::NotABook);
        }
        self.open_in_folders(&path)?;
        Ok(path)
    }

    /// Bytes de uma capa local aceitável (PNG ou JPEG, tamanho e dimensões limitados).
    pub fn cover_bytes(&self, cover_path: &str) -> Option<Vec<u8>> {
        // Capas valem também na pasta `capas/` do acervo; livros e `openable_file` não.
        let mut folders = self.folders();
        folders.extend(self.covers_root());
        let file = open_regular_in_roots(&folders, Path::new(cover_path)).ok().map(|(file, _)| file)?;
        let mut bytes = Vec::new();
        file.take(MAX_COVER_BYTES + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() as u64 > MAX_COVER_BYTES {
            return None;
        }
        let (width, height) = image_dimensions(&bytes)?;
        let fits = |side: u32| (1..=MAX_COVER_SIDE).contains(&side);
        (fits(width) && fits(height)).then_some(bytes)
    }
}
