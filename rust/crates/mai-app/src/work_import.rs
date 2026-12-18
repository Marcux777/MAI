//! Artigo por DOI ou arXiv (SPEC-DB, parte A) e exportação BibTeX (parte B).

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use mai_core::bibtex;
use mai_core::csl::{self, Csl, CslInput, CslName};
use mai_core::domain::{BookPatch, Candidate, LocalMetadata};
use mai_core::ids::{parse_work_id, WorkId, DOI_PREFIX, WORK_ID_HELP};
use mai_core::ports::MetadataProvider;
use mai_core::domain::FileRow;
use mai_core::ports::PortError;
use mai_core::text::clean_remote;
use mai_db::article::{self as rows, AttachRow};
use mai_providers::download::{DownloadError, OpenDownload};
use mai_providers::{candidate_csl, plugins, ProviderConfig};

use crate::{AppError, Library};

/// O que os catálogos sabem do trabalho, para a pessoa conferir antes de "Adicionar".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkMatch {
    pub id: WorkId,
    pub title: String,
    pub authors: Vec<String>,
    pub container: Option<String>,
    pub year: Option<i32>,
    /// Tipo CSL (`article-journal`, `article`, `paper-conference`…).
    pub item_type: &'static str,
    pub publisher: Option<String>,
    pub source: &'static str,
    pub csl: Csl,
}

/// DB-3: o cadastro novo, ou a edição que já tem o mesmo DOI ou arXiv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterOutcome {
    Added(i64),
    Exists(i64),
}

/// DB-4: onde está o PDF aberto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfSource {
    Url(String),
    /// O OpenAlex não conhece PDF aberto direto.
    NoPdf,
    /// O plugin OpenAlex está desligado em Dados.
    PluginOff,
    /// O OpenAlex não respondeu.
    Unavailable,
}

/// DB-6: o arquivo anexado, ou a edição que já tem o mesmo PDF (`None`: arquivo solto).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachOutcome {
    Attached,
    SameFile(Option<i64>),
}

/// O baixador visto pelo serviço (DB-5): o real é [`OpenDownload`]; os testes usam um falso.
pub trait PdfFetcher: Sync {
    fn fetch(&self, url: &str, sink: &mut (dyn Write + Send)) -> Result<u64, DownloadError>;
}

impl PdfFetcher for OpenDownload {
    fn fetch(&self, url: &str, sink: &mut (dyn Write + Send)) -> Result<u64, DownloadError> {
        OpenDownload::fetch(self, url, sink)
    }
}

/// O baixador de verdade, ligado à chave viva do modo online: desligada, nada novo é pedido e o corpo para
/// no próximo pedaço; uma conexão parada só cai no teto de 60 s.
pub fn open_download(online: &Arc<AtomicBool>) -> OpenDownload {
    OpenDownload::new(Arc::clone(online))
}

/// DB-1: o texto digitado vira DOI ou arXiv.
pub fn parse_work(text: &str) -> Result<WorkId, AppError> {
    let text = text.trim();
    if text.is_empty() || text.len() > 400 || text.chars().any(char::is_control) {
        return Err(AppError::BookInput(WORK_ID_HELP));
    }
    parse_work_id(text).ok_or(AppError::BookInput(WORK_ID_HELP))
}

fn strict_config(online: &Arc<AtomicBool>) -> ProviderConfig {
    ProviderConfig { strict: true, online: Some(Arc::clone(online)), ..ProviderConfig::default() }
}

/// DB-2: Crossref e, sem resposta útil dele, DataCite. Offline, nada sai da máquina.
pub fn lookup_work(id: &WorkId, online: &Arc<AtomicBool>) -> Result<WorkMatch, AppError> {
    if !online.load(Ordering::SeqCst) {
        return Err(AppError::Offline);
    }
    match lookup_work_with(&strict_config(online), id) {
        // Desligada no meio da consulta: a falha é por estar offline, não do catálogo.
        Err(AppError::CatalogLookup) if !online.load(Ordering::SeqCst) => Err(AppError::Offline),
        other => other,
    }
}

pub(crate) fn lookup_work_with(config: &ProviderConfig, id: &WorkId) -> Result<WorkMatch, AppError> {
    let doi = id.doi();
    let local = LocalMetadata {
        title: None,
        authors: Vec::new(),
        identifiers: vec![format!("{DOI_PREFIX}{doi}")],
        language: None,
        year: None,
        pages: None,
    };
    let crossref = config.crossref().search(&local);
    if let Ok(found) = &crossref {
        if let Some(found) = found.iter().find_map(|c| work_match(id, c, "Crossref")) {
            return Ok(found);
        }
    }
    let datacite = config.datacite().search(&local);
    if let Ok(found) = &datacite {
        if let Some(found) = found.iter().find_map(|c| work_match(id, c, "DataCite")) {
            return Ok(found);
        }
    }
    if crossref.is_err() || datacite.is_err() {
        Err(AppError::CatalogLookup)
    } else {
        Err(AppError::WorkUnknown)
    }
}

/// O registro CSL do catálogo; sem tipo no payload, um registro mínimo com o que veio.
fn work_match(id: &WorkId, candidate: &Candidate, source: &'static str) -> Option<WorkMatch> {
    let clean = |text: &str, max: usize| Some(clean_remote(text, max, false)).map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let title = clean(candidate.title.as_deref()?, 400)?;
    let authors: Vec<String> = candidate.authors.iter().filter_map(|name| clean(name, 400)).take(50).collect();
    let fallback = || {
        csl::build(&CslInput {
            item_type: Some(if matches!(id, WorkId::Arxiv { .. }) { "article" } else { "article-journal" }),
            title: Some(title.clone()),
            authors: authors.iter().map(|n| CslName { literal: Some(n.clone()), ..Default::default() }).collect(),
            issued: candidate.year.map(|y| (y, None, None)),
            publisher: candidate.publisher.clone(),
            doi: Some(id.doi()),
            ..Default::default()
        })
    };
    let csl = candidate_csl(candidate).or_else(fallback)?;
    Some(WorkMatch {
        id: id.clone(),
        authors,
        container: csl.container_title.clone(),
        year: csl.year.or(candidate.year).filter(|y| (1..=9999).contains(y)),
        item_type: csl.item_type,
        publisher: candidate.publisher.as_deref().and_then(|p| clean(p, 200)),
        source,
        title,
        csl,
    })
}

/// A2d: a escolha explícita vale apenas para DOIs comuns.
pub fn find_europe_pmc_pdf(doi: &str, online: &Arc<AtomicBool>) -> Result<PdfSource, AppError> {
    if !online.load(Ordering::SeqCst) { return Err(AppError::Offline); }
    match mai_providers::europe_pmc::pdf_url(doi, Arc::clone(online)) {
        Ok(Some(url)) => Ok(PdfSource::Url(url)),
        Ok(None) => Ok(PdfSource::NoPdf),
        Err(PortError::InvalidInput(_)) => Err(AppError::BookInput("DOI incompatível com o Europe PMC.")),
        Err(_) if !online.load(Ordering::SeqCst) => Err(AppError::Offline),
        Err(_) => Ok(PdfSource::Unavailable),
    }
}

/// DB-4: o endereço do PDF aberto. arXiv vai direto; DOI pergunta ao OpenAlex, se o plugin estiver ligado.
pub fn find_open_pdf(id: &WorkId, online: &Arc<AtomicBool>) -> Result<PdfSource, AppError> {
    if !online.load(Ordering::SeqCst) {
        return Err(AppError::Offline);
    }
    match id {
        WorkId::Arxiv { id, version } => {
            let version = version.map(|v| format!("v{v}")).unwrap_or_default();
            Ok(PdfSource::Url(format!("https://arxiv.org/pdf/{id}{version}")))
        }
        WorkId::Doi(doi) => {
            let Some(locator) = plugins::oa_pdf_locator(&strict_config(online), Arc::clone(online)) else {
                return Ok(PdfSource::PluginOff);
            };
            Ok(match locator.pdf_url(doi) {
                Ok(Some(url)) => PdfSource::Url(url),
                Ok(None) => PdfSource::NoPdf,
                Err(_) => PdfSource::Unavailable,
            })
        }
    }
}

/// Grava no staging e calcula o SHA-256 do que passa.
struct HashingSink<'a> {
    staged: Option<&'a mut mai_runtime::StagedUploadFile>,
    digest: ring::digest::Context,
}

impl Write for HashingSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(staged) = self.staged.as_mut() {
            staged.write_all(buf).map_err(|_| std::io::Error::other("staging"))?;
        }
        self.digest.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// O nome do arquivo vem só da chave de citação (já em `[A-Za-z0-9:_-]`), sem `:`.
fn pdf_name(key: Option<&str>) -> String {
    let stem: String = key.unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).take(80).collect();
    let stem = if stem.is_empty() { "artigo".to_owned() } else { stem };
    format!("{}_{stem}.pdf", uuid::Uuid::new_v4().simple())
}

fn local_pdf(path: &Path, sink: &mut dyn Write) -> Result<u64, AppError> {
    let invalid = AppError::BookInput("Escolha um arquivo PDF com extensão .pdf e assinatura %PDF-.");
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
        return Err(invalid);
    }
    let file = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path).map_err(|_| AppError::Io)?;
    copy_pdf(file, sink, Some(path))
}

fn copy_pdf(mut file: fs::File, sink: &mut dyn Write, local: Option<&Path>) -> Result<u64, AppError> {
    const MAX: u64 = mai_providers::download::MAX_PDF_BYTES;
    let invalid = AppError::BookInput("Assinatura PDF inválida.");
    let large = AppError::BookInput("O PDF ultrapassa o limite de 50 MiB.");
    let before = file.metadata().map_err(|_| AppError::Io)?;
    if local.is_none() && before.nlink() != 1 {
        return Err(AppError::Io);
    }
    if !before.is_file() {
        return Err(invalid);
    }
    if before.len() > MAX {
        return Err(large);
    }
    let mut magic = [0; 5];
    if file.read_exact(&mut magic).is_err() || &magic != b"%PDF-" {
        return Err(invalid);
    }
    sink.write_all(&magic).map_err(|_| AppError::Io)?;
    let size = 5 + std::io::copy(&mut (&mut file).take(MAX - 4), sink).map_err(|_| AppError::Io)?;
    if size > MAX {
        return Err(large);
    }
    let after = match local {
        Some(path) => fs::symlink_metadata(path),
        None => file.metadata(),
    }.map_err(|_| AppError::Io)?;
    let identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    if size != before.len() || identity(&before) != identity(&after) {
        return Err(AppError::BookInput("O arquivo mudou durante a cópia. Selecione-o de novo."));
    }
    Ok(size)
}

fn attachment_error(error: PortError) -> AppError {
    match error {
        PortError::Conflict(_) => AppError::BookInput("O vínculo mudou ou está protegido pelo organizador. Confira a ficha."),
        PortError::Io(_) => AppError::Io,
        other => other.into(),
    }
}

impl Library {
    /// Mesma escolha de duplicata do cadastro, antes de consultar os catálogos.
    pub fn find_work(&self, work: &WorkId) -> Result<Option<i64>, AppError> {
        self.pool().read(|conn| {
            let mut ids = mai_db::shelf::edition_ids_by_doi_conn(conn, &work.doi())?;
            if let WorkId::Arxiv { id, .. } = work {
                ids.extend(rows::edition_ids_by_arxiv_conn(conn, id)?);
            }
            Ok(ids.into_iter().min())
        }).map_err(AppError::from)
    }

    /// DB-3: grava a edição, os identificadores e o registro CSL numa transação. Duplicata (DOI ou arXiv) não grava.
    pub fn register_work(&self, work: &WorkMatch) -> Result<RegisterOutcome, AppError> {
        self.register_work_in(work, None)
    }

    /// Com `shelf`, o vínculo entra na mesma transação, também para a duplicata. Estante ausente não grava nada.
    pub fn register_work_in(&self, work: &WorkMatch, shelf: Option<i64>) -> Result<RegisterOutcome, AppError> {
        let doi = work.id.doi();
        let arxiv = match &work.id {
            WorkId::Arxiv { id, .. } => Some(id.clone()),
            WorkId::Doi(_) => None,
        };
        let identifiers: Vec<(String, String)> =
            std::iter::once(("DOI".to_owned(), doi.clone())).chain(arxiv.iter().map(|id| ("ARXIV".to_owned(), id.clone()))).collect();
        let patch = BookPatch {
            authors: Some(work.authors.clone()),
            identifiers: Some(identifiers),
            publisher: work.publisher.clone(),
            pub_year: work.year,
            ..Default::default()
        };
        self.pool()
            .write_immediate(|conn| {
                let file_in = |id| shelf.map_or(Ok(()), |s| mai_db::collections::set_items_tx(conn, s, &[id], true));
                let mut known = mai_db::shelf::edition_ids_by_doi_conn(conn, &doi)?;
                if let Some(id) = &arxiv {
                    known.extend(rows::edition_ids_by_arxiv_conn(conn, id)?);
                }
                if let Some(existing) = known.into_iter().min() {
                    file_in(existing)?;
                    return Ok(RegisterOutcome::Exists(existing));
                }
                let id = mai_db::books::register_edition_tx(conn, &work.title, &patch)?;
                mai_db::csl::set_csl_tx(conn, id, &work.csl)?;
                file_in(id)?;
                Ok(RegisterOutcome::Added(id))
            })
            .map_err(|error| match error {
                PortError::NotFound(_) if shelf.is_some() => AppError::ShelfMissing,
                other => other.into(),
            })
    }

    /// DB-6: baixa `url` para o staging da pasta de importação e liga o PDF à edição, sem extração.
    pub fn attach_pdf(&self, edition_id: i64, fetcher: &dyn PdfFetcher, url: &str) -> Result<AttachOutcome, AppError> {
        let host = crate::download_host(url).ok();
        self.store_pdf(edition_id, None, None, ("download", host.as_deref()), |sink| fetcher.fetch(url, sink).map_err(AppError::Download))
    }

    pub fn attach_local_pdf(&self, edition: i64, source: &Path, replace: Option<&FileRow>) -> Result<AttachOutcome, AppError> {
        self.store_pdf(edition, source.to_str(), replace, ("copy", None), |sink| local_pdf(source, sink))
    }

    pub(crate) fn attach_migrated_pdf(&self, edition: i64, file: fs::File) -> Result<AttachOutcome, AppError> {
        self.store_pdf(edition, None, None, ("copy", None), |sink| copy_pdf(file, sink, None))
    }

    pub(crate) fn attach_inbox_pdf(&self, edition: i64, file: fs::File) -> Result<AttachOutcome, AppError> {
        self.store_pdf(edition, None, None, ("inbox", None), |sink| copy_pdf(file, sink, None))
    }

    /// Vincula sem copiar. O original permanece fora do controle do organizador.
    pub fn link_pdf(&self, edition: i64, source: &Path) -> Result<AttachOutcome, AppError> {
        if !source.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            return Err(AppError::BookInput("Escolha um PDF."));
        }
        self.link_ebook(edition, source)
    }

    /// RF-CAT-05: vincula o original à edição existente sem recadastrar o livro.
    pub fn link_ebook(&self, edition: i64, source: &Path) -> Result<AttachOutcome, AppError> {
        use mai_runtime::fs_anchored::{lexical_normalize, open_regular_in_roots};
        let epub = source.extension().is_some_and(|e| e.eq_ignore_ascii_case("epub"));
        let denied = AppError::BookInput("Escolha um PDF ou EPUB de uma pasta de origem autorizada, fora das pastas de importação e organização.");
        if !(epub || source.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
            || lexical_normalize(source).as_os_str() != source.as_os_str()
            || source.starts_with(&self.config.uploads_dir)
            || self.roots.organizer_roots.iter().any(|dir| source.starts_with(dir)) {
            return Err(denied);
        }
        let path = source.to_str().ok_or(AppError::Io)?;
        self.reconcile_on_open()?;
        let _guard = self.op_lock.acquire_blocking();
        let open = || open_regular_in_roots(&self.config.source_dirs, source).map_err(|_| denied.clone());
        let (file, before) = open()?;
        let change = |f: &fs::File| f.metadata().map(|m| (m.ctime(), m.ctime_nsec())).map_err(|_| AppError::Io);
        let stamp = change(&file)?;
        let mut sink = HashingSink { staged: None, digest: ring::digest::Context::new(&ring::digest::SHA256) };
        let size = if epub {
            if file.metadata().map_err(|_| AppError::Io)?.nlink() != 1 {
                return Err(denied);
            }
            let mut limited = file.take(mai_extract::content::MAX_DOCUMENT_BYTES + 1);
            let bytes = std::io::copy(&mut limited, &mut sink).map_err(|_| AppError::Io)?;
            if bytes > mai_extract::content::MAX_DOCUMENT_BYTES {
                return Err(AppError::BookInput("O EPUB excede o limite de 64 MiB do leitor."));
            }
            bytes
        } else {
            copy_pdf(file, &mut sink, None)?
        };
        let sha = hex(sink.digest.finish().as_ref());
        if epub {
            let (input, _) = open()?;
            mai_extract::content::extract(input, &sha, "epub").map_err(AppError::BookInput)?;
        }
        let (current, after) = open()?;
        if (before.dev, before.ino, before.size, stamp) != (after.dev, after.ino, after.size, change(&current)?) {
            return Err(AppError::BookInput("O arquivo mudou durante a leitura."));
        }
        match self.pool().write_immediate(|conn| rows::link_original_tx(conn, edition, path, size, &sha)).map_err(attachment_error)? {
            AttachRow::Inserted => Ok(AttachOutcome::Attached),
            AttachRow::SameHash(owner) => Ok(AttachOutcome::SameFile(owner)),
        }
    }

    pub fn unlink_file(&self, edition: i64, file: &FileRow) -> Result<(), AppError> {
        let _guard = self.op_lock.acquire_blocking();
        self.pool().write_immediate(|conn| rows::unlink_tx(conn, edition, file)).map_err(attachment_error)
    }

    pub(crate) fn attach_capture(&self, edition: i64, pdf: &[u8]) -> Result<AttachOutcome, AppError> {
        if !pdf.starts_with(b"%PDF-") || pdf.len() > 12 * 1024 * 1024 {
            return Err(AppError::BookInput("PDF da captura inválido."));
        }
        self.store_pdf(edition, None, None, ("copy", None), |sink| {
            sink.write_all(pdf).map_err(|_| AppError::Io)?;
            Ok(pdf.len() as u64)
        })
    }

    fn store_pdf(
        &self, edition_id: i64, source: Option<&str>, replace: Option<&FileRow>,
        origin: (&str, Option<&str>),
        copy: impl FnOnce(&mut (dyn Write + Send)) -> Result<u64, AppError>,
    ) -> Result<AttachOutcome, AppError> {
        let staging = self.prepare_import()?;
        let mut staged = staging
            .create_staged(&format!(".mai-upload-{}.part", uuid::Uuid::new_v4().simple()))
            .map_err(|_| AppError::Io)?;
        let mut sink = HashingSink { staged: Some(&mut staged), digest: ring::digest::Context::new(&ring::digest::SHA256) };
        let size = copy(&mut sink)?;
        let sha256 = hex(sink.digest.finish().as_ref());
        staged.sync_all().map_err(|_| AppError::Io)?;

        let key = self.pool().read(|conn| rows::citation_key_conn(conn, edition_id))?;
        let final_name = pdf_name(key.as_deref());
        let target = self.config.uploads_dir.join(&final_name);
        let path = target.to_str().ok_or(AppError::Io)?.to_owned();

        // O staging publicado deve cair antes da trava em caso de rollback.
        let _guard = self.op_lock.acquire_blocking();
        let mut staged = staged;
        let mut published = false;
        let result = self.pool().write_immediate(|conn| {
            let recovered = match source {
                Some(src) => rows::relink_pdf_tx(conn, edition_id, src, &sha256, false)?,
                None => false,
            };
            if !recovered {
                if let AttachRow::SameHash(owner) = rows::attach_pdf_tx(conn, edition_id, &path, size, &sha256)? {
                    return Ok(AttachOutcome::SameFile(owner));
                }
                rows::set_origin_tx(conn, &path, origin.0, origin.1)?;
            }
            if let Some(old) = replace {
                rows::unlink_tx(conn, edition_id, old)?;
            }
            if !recovered {
                staged.publish(&final_name).map_err(|_| PortError::Io("publicação do PDF".into()))?;
                published = true;
            }
            Ok(AttachOutcome::Attached)
        }).map_err(attachment_error)?;
        if published {
            staged.persist();
        }
        Ok(result)
    }

    /// DB-8: grava o `.bib` das edições `ids` em `dest`, de forma atômica. Só cria as chaves que faltam.
    pub fn export_bibtex(&self, ids: &[i64], dest: &Path) -> Result<bibtex::BibOutput, AppError> {
        if ids.is_empty() {
            return Err(AppError::Export("nenhum item selecionado"));
        }
        let refs = self.pool().write_immediate(|conn| {
            for &id in ids {
                rows::ensure_key_from_edition_tx(conn, id)?;
            }
            rows::bib_refs_conn(conn, ids)
        })?;
        // Nenhum item ainda existe (apagado depois da seleção): não substitui um `.bib` por um vazio.
        if refs.is_empty() {
            return Err(AppError::Export("nenhum dos itens marcados existe mais"));
        }
        let output = bibtex::entries(&refs);
        if output.text.is_empty() {
            return Err(AppError::Export("nenhum item tem chave de citação válida"));
        }
        write_atomic(dest, output.text.as_bytes())?;
        Ok(output)
    }
}

/// Arquivo temporário na mesma pasta (`O_EXCL`, `O_NOFOLLOW`, modo do destino ou 0644), `fsync`, `rename` e
/// `fsync` da pasta. Destino que é link simbólico é recusado; falha não toca o arquivo anterior.
pub(crate) fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let dir = dest.parent().filter(|d| !d.as_os_str().is_empty()).ok_or(AppError::Export("caminho sem pasta"))?;
    let name = dest.file_name().and_then(|n| n.to_str()).ok_or(AppError::Export("nome de arquivo inválido"))?;
    let mode = match fs::symlink_metadata(dest) {
        Ok(meta) if meta.file_type().is_symlink() => return Err(AppError::Export("o destino é um atalho (link)")),
        Ok(meta) if !meta.is_file() => return Err(AppError::Export("o destino não é um arquivo comum")),
        Ok(meta) => meta.mode() & 0o777,
        Err(_) => 0o644,
    };
    let temp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, dest)
    })();
    written.map_err(|_| {
        let _ = fs::remove_file(&temp);
        AppError::Export("falha ao gravar o arquivo")
    })?;
    // O arquivo novo já está no lugar; o `fsync` da pasta só reforça a durabilidade do `rename`.
    let _ = fs::File::open(dir).and_then(|d| d.sync_all());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;

    fn library() -> (tempfile::TempDir, Library) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        (tmp, library)
    }

    fn arxiv_match() -> WorkMatch {
        let id = parse_work("arXiv:1706.03762v5").unwrap();
        let candidate = Candidate {
            source: "datacite".into(),
            title: Some("Attention Is All You Need".into()),
            authors: vec!["Ashish Vaswani".into(), "Noam Shazeer".into()],
            year: Some(2017),
            publisher: Some("arXiv".into()),
            language: None,
            ids: Default::default(),
            cover_url: None,
            pages: None,
            author_ids: Default::default(),
            categories: Vec::new(),
            series: None,
            series_position: None,
            payload_json: None,
        };
        work_match(&id, &candidate, "DataCite").unwrap()
    }

    struct FakeFetcher(Mutex<Result<Vec<u8>, DownloadError>>);

    impl PdfFetcher for FakeFetcher {
        fn fetch(&self, _url: &str, sink: &mut (dyn Write + Send)) -> Result<u64, DownloadError> {
            let body = self.0.lock().unwrap().clone()?;
            sink.write_all(&body).map_err(|_| DownloadError::Write)?;
            Ok(body.len() as u64)
        }
    }

    fn uploads(library: &Library) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&library.config.uploads_dir)
            .map(|d| d.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn db3_registers_once_with_record_identifiers_and_key() {
        let (_tmp, library) = library();
        let work = arxiv_match();
        let RegisterOutcome::Added(id) = library.register_work(&work).unwrap() else { panic!("devia cadastrar") };
        let detail = library.detail(id).unwrap();
        assert_eq!(detail.title, "Attention Is All You Need");
        let ids: Vec<_> = detail.identifiers.iter().map(|r| (r.scheme.as_str(), r.value.as_str())).collect();
        assert!(ids.contains(&("DOI", "10.48550/arxiv.1706.03762")), "{ids:?}");
        assert!(ids.contains(&("ARXIV", "1706.03762")), "{ids:?}");
        assert_eq!(library.register_work(&work).unwrap(), RegisterOutcome::Exists(id));
        // A estante pode sumir durante a consulta aos catálogos: nada é gravado.
        let other = WorkMatch { id: WorkId::Doi("10.1000/sem-estante".into()), ..work.clone() };
        assert_eq!(library.register_work_in(&other, Some(99)), Err(AppError::ShelfMissing));
        assert_eq!(library.find_work(&other.id).unwrap(), None);
        // O mesmo trabalho pelo DOI do arXiv também é duplicata.
        let mut by_doi = work.clone();
        by_doi.id = WorkId::Doi("10.48550/arxiv.1706.03762".into());
        assert_eq!(library.register_work(&by_doi).unwrap(), RegisterOutcome::Exists(id));
        let (key, item_type): (Option<String>, String) = library
            .pool()
            .read(|c| c.query_row("SELECT citation_key, item_type FROM edition WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| PortError::Storage(e.to_string())))
            .unwrap();
        assert_eq!((key.as_deref(), item_type.as_str()), (Some("vaswani2017attention"), "article"));
    }

    #[test]
    fn db2_offline_sends_nothing() {
        let id = parse_work("10.1000/xyz").unwrap();
        assert_eq!(lookup_work(&id, &Arc::new(AtomicBool::new(false))), Err(AppError::Offline));
        assert_eq!(find_open_pdf(&id, &Arc::new(AtomicBool::new(false))), Err(AppError::Offline));
        assert!(matches!(parse_work("não é um id"), Err(AppError::BookInput(_))));
    }

    #[tokio::test]
    async fn db2_crossref_first_then_datacite() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let crossref = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"message": {
                "title": ["Filas de prioridade"], "DOI": "10.1000/cr", "type": "journal-article",
                "author": [{"given": "Ana", "family": "Silva"}], "container-title": ["Revista X"],
            }})))
            .mount(&crossref)
            .await;
        let datacite = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"data": {"attributes": {
                "doi": "10.1000/dc", "titles": [{"title": "Conjunto de dados"}], "creators": [{"name": "Grupo Y"}],
                "publicationYear": 2020, "types": {"resourceTypeGeneral": "Dataset"},
            }}})))
            .mount(&datacite)
            .await;
        let empty = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&empty).await;
        let config = |cr: String, dc: String| ProviderConfig {
            crossref_base_url: format!("{cr}/works"),
            datacite_base_url: format!("{dc}/dois"),
            ..ProviderConfig::default()
        };
        let both = config(crossref.uri(), datacite.uri());
        let only_datacite = config(empty.uri(), datacite.uri());
        let (from_crossref, from_datacite) = tokio::task::spawn_blocking(move || {
            (
                lookup_work_with(&both, &parse_work("10.1000/cr").unwrap()),
                lookup_work_with(&only_datacite, &parse_work("10.1000/dc").unwrap()),
            )
        })
        .await
        .unwrap();
        let cr = from_crossref.unwrap();
        assert_eq!((cr.source, cr.title.as_str(), cr.authors.as_slice()), ("Crossref", "Filas de prioridade", &["Ana Silva".to_string()][..]));
        assert_eq!(datacite.received_requests().await.unwrap().len(), 1, "o DataCite só é consultado sem resposta útil do Crossref");
        let dc = from_datacite.unwrap();
        assert_eq!((dc.source, dc.title.as_str(), dc.year), ("DataCite", "Conjunto de dados", Some(2020)));
    }

    #[tokio::test]
    async fn db2_unknown_differs_from_unavailable() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(404)).mount(&server).await;
        let config = |base: String| ProviderConfig {
            crossref_base_url: format!("{base}/works"),
            datacite_base_url: format!("{base}/dois"),
            ..ProviderConfig::default()
        };
        let id = parse_work("10.1000/nada").unwrap();
        let (known, down) = (config(server.uri()), config("http://127.0.0.1:9".into()));
        let (id2, id3) = (id.clone(), id.clone());
        let unknown = tokio::task::spawn_blocking(move || lookup_work_with(&known, &id2)).await.unwrap();
        let unavailable = tokio::task::spawn_blocking(move || lookup_work_with(&down, &id3)).await.unwrap();
        assert_eq!(unknown, Err(AppError::WorkUnknown));
        assert_eq!(unavailable, Err(AppError::CatalogLookup));
    }

    #[test]
    fn db4_arxiv_pdf_comes_from_arxiv_without_openalex() {
        let id = parse_work("https://arxiv.org/abs/1706.03762v5").unwrap();
        assert_eq!(find_open_pdf(&id, &Arc::new(AtomicBool::new(true))), Ok(PdfSource::Url("https://arxiv.org/pdf/1706.03762v5".into())));
    }

    #[test]
    fn linking_epub_keeps_the_existing_reading_and_sessions() {
        let (tmp, lib) = library();
        let home = tmp.path().canonicalize().unwrap().join("home");
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let root = dirs.home.join("originais");
        fs::create_dir(&root).unwrap();
        let path = root.join("livro.EPUB");
        let id = lib.register_book(crate::BookDraft {
            title: "Livro físico".into(), pages: Some(200), ..Default::default()
        }).unwrap();
        lib.set_reading_status(id, mai_core::reading::ReadingStatus::Reading).unwrap();
        lib.create_reading_session(id, 1, "2020-01-01", 0, 35, 900).unwrap();
        let history = lib.reading_sessions(id, 1).unwrap();
        let mut config = lib.config().clone();
        config.source_dirs.push(root);
        drop(lib);
        let lib = Library::open(&dirs, config.clone()).unwrap();
        fs::write(&path, b"invalid").unwrap();
        assert!(lib.link_ebook(id, &path).is_err());
        assert!(lib.detail(id).unwrap().files.is_empty());

        let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, content) in [
            ("mimetype", "application/epub+zip"),
            ("META-INF/container.xml", r#"<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#),
            ("book.opf", r#"<package><metadata/><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/></spine></package>"#),
            ("a.xhtml", "<html><body>Capítulo inicial</body></html>"),
        ] {
            archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            archive.write_all(content.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        let alias = path.with_file_name("alias.epub");
        fs::hard_link(&path, &alias).unwrap();
        assert!(lib.link_ebook(id, &alias).is_err());
        fs::remove_file(alias).unwrap();
        assert_eq!(lib.link_ebook(id, &path), Ok(AttachOutcome::Attached));
        assert_eq!(lib.link_ebook(id, &path), Ok(AttachOutcome::SameFile(Some(id))));
        let row = lib.detail(id).unwrap().files.remove(0);
        assert_eq!(row.ext.as_deref(), Some("epub"));
        assert_eq!(row.origin.as_deref(), Some("linked"));
        lib.unlink_file(id, &row).unwrap();
        assert!(path.exists());
        assert_eq!(lib.link_ebook(id, &path), Ok(AttachOutcome::Attached));
        drop(lib);
        let lib = Library::open(&dirs, config).unwrap();
        assert_eq!(lib.detail(id).unwrap().files.len(), 1);
        assert!(lib.document(id, row.id).unwrap().text(1).unwrap().contains("Capítulo inicial"));
        assert_eq!(lib.reading(id, 1).unwrap().current_page, Some(35));
        assert_eq!(lib.reading_sessions(id, 1).unwrap(), history);
    }

    #[test]
    fn linked_pdf_preserves_original_across_reopen_rescan_and_delete() {
        use std::os::unix::fs::symlink;
        let (tmp, lib) = library();
        let home = tmp.path().canonicalize().unwrap().join("home");
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let root = dirs.home.join("originais");
        fs::create_dir(&root).unwrap();
        let pdf = root.join("origem.pdf");
        let bytes = include_bytes!("../../../../tests/fixtures/pdf_parity/acentos.pdf");
        fs::write(&pdf, bytes).unwrap();
        let RegisterOutcome::Added(id) = lib.register_work(&arxiv_match()).unwrap() else { panic!() };
        assert!(lib.link_pdf(id, &pdf).is_err());
        let mut config = lib.config().clone();
        drop(lib);
        config.source_dirs.push(root.clone());
        let lib = Library::open(&dirs, config.clone()).unwrap();
        symlink(&pdf, root.join("link.pdf")).unwrap();
        assert!(lib.link_pdf(id, &root.join("link.pdf")).is_err());
        assert_eq!(lib.link_pdf(id, &pdf), Ok(AttachOutcome::Attached));
        assert_eq!(lib.attach_local_pdf(id, &pdf, None), Ok(AttachOutcome::SameFile(Some(id))));
        assert!(uploads(&lib).is_empty());
        let row = lib.detail(id).unwrap().files.remove(0);
        assert_eq!(row.origin.as_deref(), Some("linked"));
        assert_eq!(lib.openable_file(row.id).unwrap(), pdf);
        let store = mai_db::organize::SqliteOrganizeStore::new(lib.pool());
        assert!(store.list_files_for_preview(None).unwrap().is_empty());
        assert!(store.touches_original("/outro", &row.path).unwrap());
        lib.unlink_file(id, &row).unwrap();
        assert_eq!(lib.attach_local_pdf(id, &pdf, None), Ok(AttachOutcome::SameFile(None)));
        assert_eq!(lib.link_pdf(id, &pdf), Ok(AttachOutcome::Attached));
        drop(lib);
        let lib = Library::open(&dirs, config.clone()).unwrap();
        assert!(lib.pdf_pages(id, Some(row.id), 1, 1).is_ok());
        fs::write(&pdf, b"%PDF-mudou").unwrap();
        assert!(lib.pdf_pages(id, Some(row.id), 1, 1).is_err());
        let other = root.join("nova.pdf");
        fs::write(&other, bytes).unwrap();
        fs::remove_file(&pdf).unwrap();
        assert!(matches!(mai_runtime::ingest::ingest_file_blocking(
            lib.pool(), &lib.roots, &lib.op_lock, &crate::local_extractor(), &[], &other, None,
        ), Err(mai_runtime::RuntimeError::NotFound)));
        fs::write(&pdf, bytes).unwrap();
        drop(lib);
        config.source_dirs.clear();
        let lib = Library::open(&dirs, config).unwrap();
        assert!(lib.openable_file(row.id).is_err());
        let (deleted, paths) = lib.pool().write_immediate(|conn| mai_db::books::delete_editions_tx(conn, &[id])).unwrap();
        assert_eq!(deleted, 1);
        assert!(paths.is_empty());
        assert_eq!(fs::read(&pdf).unwrap(), bytes);
    }

    #[test]
    fn file_origin_upgrade_preserves_old_attachments() {
        let (tmp, lib) = library();
        let home = tmp.path().canonicalize().unwrap().join("home");
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let RegisterOutcome::Added(id) = lib.register_work(&arxiv_match()).unwrap() else { panic!() };
        let fake = FakeFetcher(Mutex::new(Ok(b"%PDF-legacy".to_vec())));
        lib.attach_pdf(id, &fake, "https://arxiv.org/pdf/1706.03762").unwrap();
        let file = lib.detail(id).unwrap().files.remove(0);
        assert_eq!(file.download_host.as_deref(), Some("arxiv.org"));
        lib.pool().write_immediate(|conn| conn.execute_batch("DROP TABLE file_origin")
            .map_err(|e| PortError::Storage(e.to_string()))).unwrap();
        let config = lib.config().clone();
        drop(lib);
        assert!(matches!(Library::open(&dirs, config.clone()), Err(AppError::Catalog("db_upgrade_requires_authorization"))));
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        let (upgraded, backup) = Library::open_upgrading(&dirs, config, &plan, &dirs.default_backups()).unwrap();
        assert!(backup.is_file());
        let old = upgraded.detail(id).unwrap().files.remove(0);
        assert_eq!(old.origin, None);
        assert_eq!(old.path, file.path);
        assert_eq!(old.sha256, file.sha256);
    }

    #[test]
    fn local_pdf_copy_replace_unlink_and_recover() {
        let (tmp, library) = library();
        let RegisterOutcome::Added(id) = library.register_work(&arxiv_match()).unwrap() else { panic!() };
        let src = tmp.path().join("Artigo.PDF");
        fs::write(&src, b"%PDF-original").unwrap();
        let attach = |old: Option<&FileRow>| library.attach_local_pdf(id, &src, old);
        let files = || library.detail(id).unwrap().files;
        assert_eq!(attach(None), Ok(AttachOutcome::Attached));
        let old = files().remove(0);
        assert_ne!(Path::new(&old.path), src);
        assert_eq!(attach(Some(&old)), Ok(AttachOutcome::SameFile(Some(id))));
        assert!(library.unlink_file(id + 1, &old).is_err());
        fs::write(&src, b"%PDF-new").unwrap();
        for stale in [FileRow { sha256: None, ..old.clone() }, FileRow { path: "outro".into(), ..old.clone() }] {
            assert!(attach(Some(&stale)).is_err());
            assert_eq!(files(), vec![old.clone()]);
            assert_eq!(uploads(&library).len(), 1);
        }
        assert_eq!(attach(Some(&old)), Ok(AttachOutcome::Attached));
        let new = files().remove(0);
        assert_ne!(old.id, new.id);
        assert!(library.unlink_file(id, &old).is_err());
        library.unlink_file(id, &new).unwrap();
        assert!(files().is_empty());
        assert_eq!(fs::read(&old.path).unwrap(), b"%PDF-original");
        assert_eq!(fs::read(&new.path).unwrap(), fs::read(&src).unwrap());
        assert!(matches!(mai_runtime::ingest::ingest_file_blocking(
            &library.pool(), &library.roots, &library.op_lock, &crate::local_extractor(), &[], Path::new(&old.path), None,
        ), Err(mai_runtime::RuntimeError::AlreadyExists)));
        assert_eq!(attach(None), Ok(AttachOutcome::SameFile(None)));
        assert_eq!(library.attach_local_pdf(id, Path::new(&old.path), None), Ok(AttachOutcome::Attached));
        assert_eq!(files(), vec![old.clone()]);
        // Simular falha de COMMIT após o rename com uma chave estrangeira adiada.
        library.pool().write_immediate(mai_db::test_support::fail_pdf_commit).unwrap();
        fs::write(&src, b"%PDF-rollback").unwrap();
        assert_eq!(attach(Some(&old)), Err(AppError::Storage));
        assert_eq!(files(), vec![old]);
        assert_eq!(uploads(&library).len(), 2);
    }

    #[test]
    fn local_pdf_rejects_false_signature_link_growth_and_oversize() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("doc.pdf");
        let link = tmp.path().join("link.pdf");
        let check = || local_pdf(&path, &mut std::io::sink());
        fs::write(&path, b"html").unwrap();
        assert!(check().is_err());
        fs::write(&path, b"%PDF-ok").unwrap();
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(local_pdf(&link, &mut std::io::sink()).is_err());
        let file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        struct Change(fs::File);
        impl Write for Change {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.set_len(10)?;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        assert!(local_pdf(&path, &mut Change(file.try_clone().unwrap())).is_err());
        file.set_len(mai_providers::download::MAX_PDF_BYTES + 1).unwrap();
        assert!(check().is_err());
    }

    #[test]
    fn db6_attaches_by_hash_and_failure_leaves_nothing() {
        let (_tmp, library) = library();
        let RegisterOutcome::Added(id) = library.register_work(&arxiv_match()).unwrap() else { panic!() };
        let pdf = b"%PDF-1.7 corpo".to_vec();
        let fake = FakeFetcher(Mutex::new(Ok(pdf.clone())));
        assert_eq!(library.attach_pdf(id, &fake, "https://arxiv.org/pdf/1706.03762").unwrap(), AttachOutcome::Attached);
        let detail = library.detail(id).unwrap();
        assert_eq!(detail.files.len(), 1);
        let names = uploads(&library);
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].ends_with("_vaswani2017attention.pdf"), "{names:?}");
        assert_eq!(fs::read(library.config.uploads_dir.join(&names[0])).unwrap(), pdf);

        // O mesmo PDF de novo: nada gravado, a resposta nomeia a edição.
        assert_eq!(library.attach_pdf(id, &fake, "u").unwrap(), AttachOutcome::SameFile(Some(id)));
        assert_eq!(uploads(&library), names);

        // Falha no download: cadastro mantido, sem staging nem linha nova.
        let failing = FakeFetcher(Mutex::new(Err(DownloadError::NotPdf("exemplo.org".into()))));
        let RegisterOutcome::Added(other) = library
            .register_work(&WorkMatch { id: WorkId::Doi("10.1000/b".into()), ..arxiv_match() })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(library.attach_pdf(other, &failing, "u"), Err(AppError::Download(DownloadError::NotPdf("exemplo.org".into()))));
        assert_eq!(uploads(&library), names);
        assert!(library.detail(other).unwrap().files.is_empty());
    }

    #[test]
    fn db8_export_is_atomic_refuses_links_and_creates_keys() {
        let (tmp, library) = library();
        let RegisterOutcome::Added(article) = library.register_work(&arxiv_match()).unwrap() else { panic!() };
        let book = library
            .register_book(crate::BookDraft { title: "Dom Casmurro".into(), authors: vec!["Machado de Assis".into()], year: Some(1899), ..Default::default() })
            .unwrap();
        let dest = tmp.path().join("referencias-mai.bib");
        let out = library.export_bibtex(&[article, book], &dest).unwrap();
        let text = fs::read_to_string(&dest).unwrap();
        assert_eq!(text, out.text);
        assert!(text.contains("@book{assis1899dom,"), "{text}");
        assert!(text.contains("@misc{vaswani2017attention,"), "{text}");
        assert!(text.contains("eprint = {1706.03762}"), "{text}");
        assert!(out.skipped.is_empty());

        let link = tmp.path().join("link.bib");
        std::os::unix::fs::symlink(&dest, &link).unwrap();
        assert!(matches!(library.export_bibtex(&[book], &link), Err(AppError::Export(_))));
        assert_eq!(fs::read_to_string(&dest).unwrap(), text, "o alvo do link continua igual");
        assert!(matches!(library.export_bibtex(&[], &dest), Err(AppError::Export(_))));
        // Itens que não existem mais não substituem o arquivo por um vazio.
        assert!(matches!(library.export_bibtex(&[999_999], &dest), Err(AppError::Export(_))));
        assert_eq!(fs::read_to_string(&dest).unwrap(), text);
        // Falha de escrita (pasta sem permissão) não toca o arquivo anterior nem deixa temporário.
        let locked = tmp.path().join("travada");
        fs::create_dir(&locked).unwrap();
        let kept = locked.join("refs.bib");
        fs::write(&kept, "anterior").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let denied = library.export_bibtex(&[book], &kept);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        if denied.is_err() {
            assert_eq!(fs::read_to_string(&kept).unwrap(), "anterior");
            assert_eq!(fs::read_dir(&locked).unwrap().count(), 1);
        }
        // O modo do arquivo anterior é mantido.
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o600)).unwrap();
        library.export_bibtex(&[book], &dest).unwrap();
        assert_eq!(fs::metadata(&dest).unwrap().mode() & 0o777, 0o600);
    }
}
