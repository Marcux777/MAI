//! Capas do acervo (SPEC-P3, P1): anexar, trocar, remover, desfazer e baixar.
//!
//! Cada edição tem uma pasta `capas/e<id>-<created_at>/` ao lado do banco, com no máximo dois arquivos: a capa
//! atual (`edition.cover_path`) e a anterior, que só serve para o "Desfazer". Nenhum dado novo vai para o banco: a
//! "anterior" é o outro arquivo da pasta. O arquivo é gravado antes do banco; se o banco falhar, o arquivo novo some.
//! Toda escrita e todo `unlink` passam pelo descritor da pasta já conferida (`fs_anchored`), com nome exato
//! `<16 hex>.png|jpg`; nada segue link e nada fora da pasta da edição é apagado.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use mai_providers::covers::{fetch_cover, CoverError, CoverSource};
use mai_runtime::fs_anchored::{
    create_exclusive_tmp_mode, fsync_dir_fd, fstatat_regular_nofollow, list_dir_fd, open_dir_nofollow_chain,
    open_subdir_nofollow, renameat_replace, unlinkat_verified, verify_trusted_dir,
};
use ring::digest;

use crate::files::{image_dimensions, MAX_COVER_BYTES, MAX_COVER_SIDE};
use crate::{AppError, Library};

/// Por que uma capa foi recusada. Sem caminho nem texto de terceiros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverRefusal {
    /// Mais de 2 MiB.
    TooBig,
    /// Não é PNG nem JPEG pelos bytes.
    NotAnImage,
    /// Lado fora de 1 a 4096 px.
    BadSize,
    /// Não é um arquivo comum (link, pasta, atalho) ou sumiu.
    NotRegular,
    Unreadable,
    /// Consultas online desligadas: nenhuma conexão foi feita.
    Offline,
    /// Endereço, redirecionamento ou resposta recusados no download.
    Download(&'static str),
    /// Nada para desfazer.
    NoPrevious,
}

impl From<CoverError> for CoverRefusal {
    fn from(error: CoverError) -> Self {
        match error {
            CoverError::TooLarge => Self::TooBig,
            CoverError::NotAnImage => Self::NotAnImage,
            other => Self::Download(other.class()),
        }
    }
}

/// Uma imagem já conferida pelos bytes: só ela vai para a prévia da tela e para a gravação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverImage {
    bytes: Vec<u8>,
    name: String,
}

impl CoverImage {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// PNG ou JPEG, até 2 MiB, lados de 1 a 4096 px, conferidos pelos bytes e não pela extensão.
pub fn check_cover_bytes(bytes: Vec<u8>) -> Result<CoverImage, CoverRefusal> {
    if bytes.len() as u64 > MAX_COVER_BYTES {
        return Err(CoverRefusal::TooBig);
    }
    let (width, height) = image_dimensions(&bytes).ok_or(CoverRefusal::NotAnImage)?;
    let fits = |side: u32| (1..=MAX_COVER_SIDE).contains(&side);
    if !(fits(width) && fits(height)) {
        return Err(CoverRefusal::BadSize);
    }
    let extension = if bytes.starts_with(b"\x89PNG") { "png" } else { "jpg" };
    let hash = digest::digest(&digest::SHA256, &bytes);
    let hex: String = hash.as_ref()[..8].iter().map(|b| format!("{b:02x}")).collect();
    Ok(CoverImage { name: format!("{hex}.{extension}"), bytes })
}

/// Lê uma capa local: arquivo comum, sem link, até 2 MiB. O arquivo de origem pode ser apagado depois.
pub fn read_cover_file(path: &Path) -> Result<CoverImage, CoverRefusal> {
    // O_NOFOLLOW fecha a troca por link entre o exame e a abertura; O_NONBLOCK não prende em FIFO.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|_| CoverRefusal::NotRegular)?;
    if !file.metadata().map_err(|_| CoverRefusal::Unreadable)?.is_file() {
        return Err(CoverRefusal::NotRegular);
    }
    let mut bytes = Vec::new();
    file.take(MAX_COVER_BYTES + 1).read_to_end(&mut bytes).map_err(|_| CoverRefusal::Unreadable)?;
    check_cover_bytes(bytes)
}

/// Baixa a capa de um provedor. Com as consultas online desligadas recusa antes de qualquer rede. Bloqueia:
/// chamar fora da thread da interface.
pub fn fetch_online_cover(online: bool, url: &str) -> Result<CoverImage, CoverRefusal> {
    if !online {
        return Err(CoverRefusal::Offline);
    }
    check_cover_bytes(fetch_cover(&CoverSource::PRODUCTION, url)?)
}

fn valid_cover_name(name: &str) -> bool {
    name.strip_suffix(".png")
        .or_else(|| name.strip_suffix(".jpg"))
        .is_some_and(|stem| stem.len() == 16 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn is_tmp_name(name: &str) -> bool {
    name.strip_prefix(".tmp-").is_some_and(|rest| rest.len() == 32 && rest.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A pasta da capa de uma edição, já aberta e conferida.
struct CoverDir {
    fd: OwnedFd,
    path: PathBuf,
}

impl CoverDir {
    fn raw(&self) -> i32 {
        self.fd.as_raw_fd()
    }

    /// Arquivos de capa com nome exato (comuns, não link).
    fn covers(&self) -> Vec<String> {
        list_dir_fd(self.raw())
            .map(|all| all.into_iter().filter(|(name, _, regular)| *regular && valid_cover_name(name)).map(|e| e.0).collect())
            .unwrap_or_default()
    }

    /// A mais recente entre as capas que não são `current`.
    fn previous(&self, current: Option<&str>) -> Option<String> {
        self.covers()
            .into_iter()
            .filter(|name| Some(name.as_str()) != current)
            .max_by_key(|name| fs::symlink_metadata(self.path.join(name)).and_then(|m| m.modified()).ok())
    }

    fn contains(&self, name: &str) -> bool {
        fstatat_regular_nofollow(self.raw(), name).is_ok()
    }

    fn remove(&self, name: &str) {
        if let Ok(id) = fstatat_regular_nofollow(self.raw(), name) {
            let _ = unlinkat_verified(self.raw(), name, id.dev, id.ino);
        }
    }

    /// Apaga as capas fora de `keep` e os temporários de uma queda.
    fn keep_only(&self, keep: &[&str]) {
        for name in self.covers() {
            if !keep.contains(&name.as_str()) {
                self.remove(&name);
            }
        }
        for (name, _, regular) in list_dir_fd(self.raw()).unwrap_or_default() {
            if regular && is_tmp_name(&name) {
                self.remove(&name);
            }
        }
        let _ = fsync_dir_fd(self.raw());
    }

    /// Grava `image` com `0600`: arquivo temporário, `sync`, troca de nome. Devolve `true` se criou o arquivo.
    fn put(&self, image: &CoverImage) -> Result<bool, AppError> {
        if self.contains(&image.name) {
            return Ok(false);
        }
        let tmp = format!(".tmp-{}", uuid::Uuid::new_v4().simple());
        let (mut file, id) = create_exclusive_tmp_mode(self.raw(), &tmp, 0o600).map_err(|_| AppError::Io)?;
        let written = file.write_all(&image.bytes).and_then(|()| file.sync_all());
        drop(file);
        if written.is_err() || renameat_replace(self.raw(), &tmp, self.raw(), &image.name).is_err() {
            let _ = unlinkat_verified(self.raw(), &tmp, id.dev, id.ino);
            return Err(AppError::Io);
        }
        let _ = fsync_dir_fd(self.raw());
        Ok(true)
    }
}

impl Library {
    /// Pasta `capas/` ao lado do banco do acervo.
    pub(crate) fn covers_root(&self) -> Option<PathBuf> {
        self.config.db_path.parent().map(|dir| dir.join("capas"))
    }

    fn cover_state(&self, edition_id: i64) -> Result<(Option<String>, String), AppError> {
        let row = self
            .pool()
            .read(|conn| mai_db::books::cover_state_conn(conn, edition_id))?
            .ok_or(AppError::NotFound)?;
        // O `created_at` evita herdar a pasta de uma edição apagada cujo `id` o SQLite reusou.
        let stamp: String = row.1.unwrap_or_default().chars().filter(char::is_ascii_digit).collect();
        Ok((row.0, format!("e{edition_id}-{}", if stamp.is_empty() { "0" } else { &stamp })))
    }

    fn open_cover_dir(&self, folder: &str, create: bool) -> Result<Option<CoverDir>, AppError> {
        let root = self.covers_root().ok_or(AppError::Io)?;
        let path = root.join(folder);
        let refused = || AppError::Folder(root.clone(), "a pasta das capas precisa ser uma pasta real sua, sem atalhos");
        let missing = |p: &Path| matches!(fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if missing(&root) {
            if !create {
                return Ok(None);
            }
            fs::DirBuilder::new().mode(0o700).create(&root).map_err(|_| refused())?;
        }
        let root_fd = open_dir_nofollow_chain(&root).map_err(|_| refused())?;
        verify_trusted_dir(root_fd.as_raw_fd()).map_err(|_| refused())?;
        if missing(&path) {
            if !create {
                return Ok(None);
            }
            fs::DirBuilder::new().mode(0o700).create(&path).map_err(|_| refused())?;
        }
        let fd = open_subdir_nofollow(root_fd.as_raw_fd(), folder).map_err(|_| refused())?;
        verify_trusted_dir(fd.as_raw_fd()).map_err(|_| refused())?;
        Ok(Some(CoverDir { fd, path }))
    }

    fn write_cover_path(&self, edition_id: i64, path: Option<&Path>) -> Result<(), AppError> {
        let value = path.map(|p| p.to_string_lossy().into_owned());
        let changed = self.pool().write_immediate(|conn| mai_db::books::set_cover_path_tx(conn, edition_id, value.as_deref()))?;
        if changed == 1 { Ok(()) } else { Err(AppError::NotFound) }
    }

    /// Se a capa atual é um caminho de fora da pasta da edição (anterior a esta função) e ainda é válida, copia
    /// seus bytes para a pasta. Só pelo caminho do `cover_bytes`: nunca por um caminho qualquer vindo do banco.
    fn adopt_legacy(&self, dir: &CoverDir, cover_path: Option<&str>, created: &mut Vec<String>) -> Option<String> {
        let path = cover_path.filter(|p| Path::new(p).parent() != Some(dir.path.as_path()))?;
        let image = check_cover_bytes(self.cover_bytes(path)?).ok()?;
        if dir.put(&image).ok()? {
            created.push(image.name.clone());
        }
        Some(image.name)
    }

    /// Nome da capa atual dentro da pasta, se `cover_path` aponta para um arquivo dela.
    fn current_in(dir: &CoverDir, cover_path: Option<&str>) -> Option<String> {
        let path = Path::new(cover_path?);
        let name = path.file_name()?.to_str()?;
        (path.parent() == Some(dir.path.as_path()) && valid_cover_name(name)).then(|| name.to_owned())
    }

    /// Define a capa. A atual vira a anterior; a anterior antiga é apagada. O arquivo vai antes do banco.
    pub fn set_cover(&self, edition_id: i64, image: &CoverImage) -> Result<(), AppError> {
        let _guard = self.cover_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (cover_path, folder) = self.cover_state(edition_id)?;
        let dir = self.open_cover_dir(&folder, true)?.ok_or(AppError::Io)?;
        let mut created = Vec::new();
        let old_current = Self::current_in(&dir, cover_path.as_deref());
        let legacy = self.adopt_legacy(&dir, cover_path.as_deref(), &mut created);
        if dir.put(image)? {
            created.push(image.name.clone());
        }
        if let Err(error) = self.write_cover_path(edition_id, Some(&dir.path.join(&image.name))) {
            for name in &created {
                dir.remove(name);
            }
            return Err(error);
        }
        let mut keep = vec![image.name.as_str()];
        keep.extend(old_current.as_deref().or(legacy.as_deref()));
        dir.keep_only(&keep);
        Ok(())
    }

    /// Baixa as capas que um provedor indicou e que ainda não foram baixadas, até `limit` por chamada. Pula a
    /// edição que já tem pasta de capa (a pessoa tirou a capa: ela não volta sozinha) e a já tentada nesta
    /// abertura. Só com as consultas online ligadas. Bloqueia: chamar fora da thread da interface. Devolve
    /// quantas capas foram gravadas.
    pub fn download_missing_covers(&self, session: &crate::EnrichSession, limit: usize) -> usize {
        self.download_missing_covers_with(session, limit, &|url| fetch_online_cover(true, url))
    }

    fn download_missing_covers_with(
        &self,
        session: &crate::EnrichSession,
        limit: usize,
        fetch: &dyn Fn(&str) -> Result<CoverImage, CoverRefusal>,
    ) -> usize {
        use std::sync::atomic::Ordering;
        if !session.online() || session.covers_running.swap(true, Ordering::SeqCst) {
            return 0;
        }
        let mut saved = 0;
        // A lista vem um pouco maior que o limite para pular as já tentadas sem nova consulta.
        let missing = self.pool().read(|conn| mai_db::books::editions_missing_cover_conn(conn, limit * 4));
        for (edition_id, url) in missing.unwrap_or_default() {
            if saved >= limit || !session.online() || session.halted() {
                break;
            }
            if !session.covers_tried.lock().unwrap_or_else(|e| e.into_inner()).insert(edition_id) {
                continue;
            }
            let had_folder = self
                .cover_state(edition_id)
                .and_then(|(_, folder)| self.open_cover_dir(&folder, false))
                .map_or(true, |dir| dir.is_some());
            if had_folder {
                continue;
            }
            if let Ok(image) = fetch(&url) {
                if self.set_cover(edition_id, &image).is_ok() {
                    saved += 1;
                }
            }
        }
        session.covers_running.store(false, Ordering::SeqCst);
        saved
    }

    /// Tira a capa. A atual vira a anterior (o "Desfazer" a traz de volta).
    pub fn remove_cover(&self, edition_id: i64) -> Result<(), AppError> {
        let _guard = self.cover_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (cover_path, folder) = self.cover_state(edition_id)?;
        if cover_path.is_none() {
            return Ok(());
        }
        let dir = self.open_cover_dir(&folder, true)?.ok_or(AppError::Io)?;
        let mut created = Vec::new();
        let old_current = Self::current_in(&dir, cover_path.as_deref());
        let legacy = self.adopt_legacy(&dir, cover_path.as_deref(), &mut created);
        if let Err(error) = self.write_cover_path(edition_id, None) {
            for name in &created {
                dir.remove(name);
            }
            return Err(error);
        }
        let keep: Vec<&str> = old_current.as_deref().or(legacy.as_deref()).into_iter().collect();
        dir.keep_only(&keep);
        Ok(())
    }

    /// Volta para a capa anterior; a desfeita é apagada (não há "refazer").
    pub fn undo_cover(&self, edition_id: i64) -> Result<(), AppError> {
        let _guard = self.cover_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (cover_path, folder) = self.cover_state(edition_id)?;
        let dir = self.open_cover_dir(&folder, false)?.ok_or(AppError::Cover(CoverRefusal::NoPrevious))?;
        let current = Self::current_in(&dir, cover_path.as_deref());
        let previous = dir.previous(current.as_deref()).ok_or(AppError::Cover(CoverRefusal::NoPrevious))?;
        self.write_cover_path(edition_id, Some(&dir.path.join(&previous)))?;
        dir.keep_only(&[previous.as_str()]);
        Ok(())
    }

    /// Há capa anterior para o "Desfazer"? Vale também depois de reabrir o app.
    pub fn has_previous_cover(&self, edition_id: i64) -> bool {
        let Ok((cover_path, folder)) = self.cover_state(edition_id) else { return false };
        let Ok(Some(dir)) = self.open_cover_dir(&folder, false) else { return false };
        let current = Self::current_in(&dir, cover_path.as_deref());
        dir.previous(current.as_deref()).is_some()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mai_core::ports::PortError;
    use rusqlite::params;
    use crate::BookDraft;
    use std::os::unix::fs::symlink;

    /// Imagem mínima com as dimensões pedidas (só o cabeçalho que `image_dimensions` lê) e uma marca que muda o hash.
    pub(crate) fn png(width: u32, height: u32, mark: u8) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, mark]);
        bytes
    }

    fn jpeg(width: u16, height: u16, mark: u8) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8];
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, mark]);
        bytes
    }

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        library: Library,
        edition: i64,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let edition = library.register_book(BookDraft { title: "Torto Arado".into(), ..Default::default() }).unwrap();
        Fixture { _tmp: tmp, root, library, edition }
    }

    fn cover_path_of(fx: &Fixture) -> Option<String> {
        fx.library
            .pool()
            .read(|conn| {
                conn.query_row("SELECT cover_path FROM edition WHERE id = ?1", params![fx.edition], |r| r.get(0))
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap()
    }

    fn files_of(fx: &Fixture) -> Vec<String> {
        let (_, folder) = fx.library.cover_state(fx.edition).unwrap();
        let dir = fx.library.covers_root().unwrap().join(folder);
        let mut names: Vec<String> = fs::read_dir(dir).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        names.sort();
        names
    }

    fn set(fx: &Fixture, bytes: Vec<u8>) -> Result<(), AppError> {
        fx.library.set_cover(fx.edition, &check_cover_bytes(bytes).unwrap())
    }

    fn set_cover_url(fx: &Fixture, edition: i64) {
        fx.library
            .pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE edition SET cover_url = 'https://covers.openlibrary.org/x.jpg' WHERE id = ?1", params![edition])
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
    }

    /// QA F1: a capa indicada pelo provedor é baixada uma vez; a capa que a pessoa tirou não volta; offline nada é pedido.
    #[test]
    fn missing_covers_are_downloaded_once_and_removed_ones_stay_removed() {
        let fx = fixture();
        let removed = fx.library.register_book(BookDraft { title: "Vidas Secas".into(), ..Default::default() }).unwrap();
        fx.library.set_cover(removed, &check_cover_bytes(png(10, 10, 1)).unwrap()).unwrap();
        fx.library.remove_cover(removed).unwrap();
        set_cover_url(&fx, fx.edition);
        set_cover_url(&fx, removed);
        let asked = std::cell::RefCell::new(Vec::new());
        let fetch = |url: &str| {
            asked.borrow_mut().push(url.to_owned());
            check_cover_bytes(png(20, 30, 2))
        };

        let offline = crate::EnrichSession::new(false);
        assert_eq!(fx.library.download_missing_covers_with(&offline, 5, &fetch), 0);
        assert!(asked.borrow().is_empty());

        let session = crate::EnrichSession::new(true);
        assert_eq!(fx.library.download_missing_covers_with(&session, 5, &fetch), 1);
        assert_eq!(asked.borrow().len(), 1);
        assert!(cover_path_of(&fx).is_some());
        let removed_path: Option<String> = fx
            .library
            .pool()
            .read(|conn| {
                conn.query_row("SELECT cover_path FROM edition WHERE id = ?1", params![removed], |r| r.get(0))
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
        assert_eq!(removed_path, None);
        assert_eq!(fx.library.download_missing_covers_with(&session, 5, &fetch), 0);
        assert_eq!(asked.borrow().len(), 1);
    }

    /// T1: PNG e JPEG válidos são gravados e lidos pelo `cover_bytes` depois de apagar a origem; GIF, 2 MiB + 1,
    /// 4097 px e link são recusados sem mudar banco nem pasta.
    #[test]
    fn local_covers_are_copied_and_unsafe_files_change_nothing() {
        let fx = fixture();
        for (name, bytes) in [("capa.png", png(600, 900, 1)), ("capa.jpg", jpeg(600, 900, 2))] {
            let origin = fx.root.join(name);
            fs::write(&origin, &bytes).unwrap();
            let image = read_cover_file(&origin).unwrap();
            fx.library.set_cover(fx.edition, &image).unwrap();
            fs::remove_file(&origin).unwrap();
            let stored = cover_path_of(&fx).unwrap();
            assert!(stored.contains("/capas/e"), "{stored}");
            assert_eq!(fx.library.cover_bytes(&stored), Some(bytes), "{name}");
        }
        let (before_path, before_files) = (cover_path_of(&fx), files_of(&fx));

        let gif = fx.root.join("a.gif");
        fs::write(&gif, b"GIF89a\x01\0\x01\0").unwrap();
        let big = fx.root.join("grande.png");
        let mut oversize = png(10, 10, 3);
        oversize.resize(MAX_COVER_BYTES as usize + 1, 0);
        fs::write(&big, oversize).unwrap();
        let huge = fx.root.join("enorme.png");
        fs::write(&huge, png(4097, 10, 4)).unwrap();
        let link = fx.root.join("link.png");
        symlink(fx.root.join("nao-existe.png"), &link).unwrap();
        let real = fx.root.join("real.png");
        fs::write(&real, png(10, 10, 5)).unwrap();
        let via_link = fx.root.join("via-link.png");
        symlink(&real, &via_link).unwrap();
        assert_eq!(read_cover_file(&gif), Err(CoverRefusal::NotAnImage));
        assert_eq!(read_cover_file(&big), Err(CoverRefusal::TooBig));
        assert_eq!(read_cover_file(&huge), Err(CoverRefusal::BadSize));
        assert_eq!(read_cover_file(&link), Err(CoverRefusal::NotRegular));
        assert_eq!(read_cover_file(&via_link), Err(CoverRefusal::NotRegular));
        assert_eq!(read_cover_file(&fx.root), Err(CoverRefusal::NotRegular));
        assert_eq!(check_cover_bytes(png(0, 10, 6)), Err(CoverRefusal::BadSize));
        assert_eq!((cover_path_of(&fx), files_of(&fx)), (before_path, before_files));
    }

    /// T2: o ciclo trocar → trocar → remover → desfazer com no máximo 2 arquivos; a capa antiga de fora da pasta
    /// nunca é apagada; e a falha do banco deixa a capa anterior e leva embora o arquivo novo.
    #[test]
    fn cover_cycle_keeps_two_files_never_deletes_outside_and_survives_a_database_failure() {
        let fx = fixture();
        // Capa antiga de uma pasta autorizada (as da importação), fora da pasta de capas.
        let legacy = fx.library.config().uploads_dir.join("antiga.png");
        let legacy_bytes = png(300, 400, 9);
        fs::write(&legacy, &legacy_bytes).unwrap();
        fx.library
            .pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE edition SET cover_path = ?1", params![legacy.to_string_lossy()])
                    .map_err(|e| PortError::Storage(e.to_string()))
            })
            .unwrap();
        assert!(!fx.library.has_previous_cover(fx.edition));

        let (a, b, c) = (png(100, 100, 1), png(100, 100, 2), jpeg(100, 100, 3));
        set(&fx, a.clone()).unwrap();
        assert_eq!(files_of(&fx).len(), 2, "a nova e a antiga de fora, copiada");
        assert!(legacy.exists(), "a capa de fora nunca é apagada");
        assert_eq!(fx.library.cover_bytes(&cover_path_of(&fx).unwrap()), Some(a.clone()));
        set(&fx, b.clone()).unwrap();
        assert_eq!(files_of(&fx).len(), 2);
        set(&fx, c.clone()).unwrap();
        assert_eq!(files_of(&fx).len(), 2);
        assert_eq!(fx.library.cover_bytes(&cover_path_of(&fx).unwrap()), Some(c.clone()));
        assert!(fx.library.has_previous_cover(fx.edition));

        // Desfazer volta para a anterior (b) e apaga a desfeita (c).
        fx.library.undo_cover(fx.edition).unwrap();
        assert_eq!(fx.library.cover_bytes(&cover_path_of(&fx).unwrap()), Some(b.clone()));
        assert_eq!(files_of(&fx).len(), 1);
        assert!(!fx.library.has_previous_cover(fx.edition));
        assert_eq!(fx.library.undo_cover(fx.edition), Err(AppError::Cover(CoverRefusal::NoPrevious)));

        // Remover guarda a atual como anterior; desfazer a traz de volta.
        set(&fx, c.clone()).unwrap();
        fx.library.remove_cover(fx.edition).unwrap();
        assert_eq!(cover_path_of(&fx), None);
        assert_eq!(files_of(&fx).len(), 1);
        assert!(fx.library.has_previous_cover(fx.edition));
        fx.library.undo_cover(fx.edition).unwrap();
        assert_eq!(fx.library.cover_bytes(&cover_path_of(&fx).unwrap()), Some(c.clone()));

        // Falha do banco: a capa anterior continua e o arquivo novo some.
        let (before_path, before_files) = (cover_path_of(&fx), files_of(&fx));
        fx.library
            .pool()
            .write_immediate(|conn| mai_db::test_support::fail_cover_path_updates(conn, true))
            .unwrap();
        assert_eq!(set(&fx, png(100, 100, 77)), Err(AppError::Storage));
        assert_eq!((cover_path_of(&fx), files_of(&fx)), (before_path, before_files));
        assert_eq!(fx.library.cover_bytes(&cover_path_of(&fx).unwrap()), Some(c));

        // Só arquivos com o nome exato são apagados: um intruso na pasta fica.
        let (_, folder) = fx.library.cover_state(fx.edition).unwrap();
        let intruder = fx.library.covers_root().unwrap().join(folder).join("outro.txt");
        fs::write(&intruder, b"meu").unwrap();
        fx.library
            .pool()
            .write_immediate(|conn| mai_db::test_support::fail_cover_path_updates(conn, false))
            .unwrap();
        set(&fx, png(100, 100, 78)).unwrap();
        assert!(intruder.exists());
    }

    /// T3 (lado do app): com as consultas online desligadas não há conexão alguma.
    #[test]
    fn offline_cover_search_makes_no_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/capa.png", listener.local_addr().unwrap());
        assert_eq!(fetch_online_cover(false, &url).unwrap_err(), CoverRefusal::Offline);
        assert_eq!(fetch_online_cover(false, "https://covers.openlibrary.org/b/isbn/1-L.jpg").unwrap_err(), CoverRefusal::Offline);
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock, "ninguém conectou");
        // Online, um endereço fora da lista também não chega à rede.
        assert_eq!(fetch_online_cover(true, &url).unwrap_err(), CoverRefusal::Download("bad_url"));
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }
}
